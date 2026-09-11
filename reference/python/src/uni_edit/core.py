from __future__ import annotations

import base64
from collections import deque
from collections.abc import Callable
from dataclasses import dataclass
from pathlib import Path
from typing import Literal
import binascii
import difflib
import errno
import hashlib
import json
import os
import stat
import subprocess
import tempfile

from .config import (
    Config,
    ConfigError,
    PathOutsideRootError,
    Rule,
    discover_config,
)
from .text_lines import iter_text_line_spans, split_text_lines
from .unified_diff import UnifiedDiffError, apply_unified_patch, parse_unified_diff


BOM_BYTES = {
    "none": b"",
    "utf-8": b"\xef\xbb\xbf",
    "utf-16-le": b"\xff\xfe",
    "utf-16-be": b"\xfe\xff",
}

SUPPORTED_ENCODINGS = {
    "ascii",
    "utf-8",
    "utf-16-le",
    "utf-16-be",
    "gbk",
}

SUPPORTED_CONFIG_ENCODINGS = SUPPORTED_ENCODINGS | {"auto", "utf-8-sig"}

NEWLINE_CHARS = {
    "lf": "\n",
    "crlf": "\r\n",
    "cr": "\r",
    "none": "\n",
}

DEFAULT_MAX_DIFF_LINES = 120
DEFAULT_AGENT_MAX_READ_BYTES = 64 * 1024
DEFAULT_AGENT_MAX_READ_TOKENS = 8192
DEFAULT_FIND_CONTEXT_LINES = 4
MAX_FIND_CONTEXT_LINES = 50
MAX_FIND_LITERAL_BYTES = 16 * 1024
MAX_FIND_MATCH_LOCATIONS = 8
MAX_READ_INTEGER = (1 << 63) - 1
MAX_CONTINUATION_TOKEN_BYTES = 16 * 1024
MAX_CONTINUATION_PAYLOAD_BYTES = 12 * 1024
CONTINUATION_PREFIX = "uec2"
ReadResultMeter = Callable[[dict[str, object]], tuple[int, int]]
ReadBudgetScope = Literal["content", "compact"]


class UniEditError(RuntimeError):
    def __init__(
        self,
        message: str,
        code: str = "uni_edit_error",
        *,
        details: dict[str, object] | None = None,
    ) -> None:
        super().__init__(message)
        self.code = code
        self.details = details or {}


@dataclass(slots=True)
class EncodingDetection:
    encoding: str
    bom: str
    source: str
    candidates: list[str]
    confidence: str
    requires_rule: bool
    evidence: dict[str, object]


@dataclass(slots=True)
class FileProfile:
    path: str
    sha256: str
    size: int
    encoding: str
    encoding_source: str
    bom: str
    newline: str
    dominant_newline: str
    trailing_newline: str
    mixed_newlines: bool
    newline_counts: dict[str, int]
    text_like: bool
    config_path: str | None
    matched_rule: str
    managed: bool
    encoding_candidates: list[str]
    ambiguous_encoding: bool
    encoding_confidence: str
    encoding_requires_rule: bool
    encoding_evidence: dict[str, object]

    def to_dict(self) -> dict[str, object]:
        return {
            "path": self.path,
            "sha256": self.sha256,
            "size": self.size,
            "encoding": self.encoding,
            "encoding_source": self.encoding_source,
            "bom": self.bom,
            "newline": self.newline,
            "dominant_newline": self.dominant_newline,
            "trailing_newline": self.trailing_newline,
            "mixed_newlines": self.mixed_newlines,
            "newline_counts": self.newline_counts,
            "text_like": self.text_like,
            "config_path": self.config_path,
            "matched_rule": self.matched_rule,
            "managed": self.managed,
            "encoding_candidates": self.encoding_candidates,
            "ambiguous_encoding": self.ambiguous_encoding,
            "encoding_confidence": self.encoding_confidence,
            "encoding_requires_rule": self.encoding_requires_rule,
            "encoding_evidence": self.encoding_evidence,
        }


@dataclass(slots=True)
class LoadedFile:
    path: Path
    raw: bytes
    text: str
    profile: FileProfile
    config: Config
    rule: Rule
    stat_result: os.stat_result | None = None


@dataclass(slots=True)
class BatchApplyPlan:
    index: int
    loaded: LoadedFile
    updated_text: str
    output_bytes: bytes
    candidate: LoadedFile
    match_count: int
    forward_temp: Path | None = None
    rollback_temp: Path | None = None
    committed_stat: os.stat_result | None = None
    replaced: bool = False
    status: str = "pending"
    error: str | None = None
    result_sha256: str | None = None
    verification: dict[str, object] | None = None


@dataclass(frozen=True, slots=True)
class ReadContinuation:
    path: Path
    revision: str
    budget_scope: ReadBudgetScope
    line_start: int
    line_end: int
    config_path: Path | None
    policy: str
    max_bytes: int | None
    max_tokens: int | None


@dataclass(slots=True)
class GitChangedPath:
    relative: str
    head_relative: str | None = None


def inspect_file(file_path: Path, config_path: Path | None = None) -> FileProfile:
    loaded = load_file(file_path, config_path=config_path)
    return loaded.profile


def read_file(
    file_path: Path,
    config_path: Path | None = None,
    *,
    line_start: int | None = None,
    line_end: int | None = None,
    max_bytes: int | None = None,
    max_tokens: int | None = None,
    find_literal: str | None = None,
    context_lines: int | None = None,
    occurrence: int | None = None,
    result_meter: ReadResultMeter | None = None,
) -> dict[str, object]:
    validate_read_selection(
        line_start=line_start,
        line_end=line_end,
        find_literal=find_literal,
        context_lines=context_lines,
        occurrence=occurrence,
    )
    loaded = load_file(file_path, config_path=config_path)
    if find_literal is not None:
        return read_literal_context(
            loaded,
            literal=find_literal,
            context_lines=(
                DEFAULT_FIND_CONTEXT_LINES if context_lines is None else context_lines
            ),
            occurrence=occurrence,
            max_bytes=max_bytes,
            max_tokens=max_tokens,
            result_meter=result_meter,
        )

    continuation_config = (
        config_path.expanduser().resolve() if config_path is not None else None
    )
    return read_loaded_linear(
        loaded,
        line_start=line_start,
        line_end=line_end,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
        continuation_config=continuation_config,
        result_meter=result_meter,
    )


def continue_read(
    token: str,
    *,
    result_meter: ReadResultMeter | None = None,
) -> dict[str, object]:
    continuation = decode_read_continuation(token)
    requested_scope: ReadBudgetScope = (
        "compact" if result_meter is not None else "content"
    )
    if continuation.budget_scope != requested_scope:
        raise UniEditError(
            "continuation budget scope does not match the selected output mode",
            code="continuation_scope_mismatch",
            details={
                "token_scope": continuation.budget_scope,
                "requested_scope": requested_scope,
            },
        )
    path = continuation.path
    if path.resolve() != path:
        raise UniEditError(
            "continuation target no longer resolves to its bound canonical path",
            code="continuation_path_mismatch",
        )
    if not path.is_file():
        raise UniEditError(
            "continuation target is missing or is no longer a regular file",
            code="stale_continuation",
        )

    try:
        config, rule = resolve_config_rule(path, continuation.config_path)
    except UniEditError as error:
        raise UniEditError(
            "continuation configuration or effective policy changed",
            code="continuation_policy_mismatch",
        ) from error
    current_policy = read_policy_fingerprint(
        path,
        config,
        rule,
        explicit_config=continuation.config_path,
    )
    if current_policy != continuation.policy:
        raise UniEditError(
            "continuation configuration or effective policy changed",
            code="continuation_policy_mismatch",
        )

    try:
        raw, stat_result = read_path_snapshot(path, initial=True)
    except UniEditError as error:
        if error.code == "file_not_found":
            raise UniEditError(
                "continuation target is missing or is no longer a regular file",
                code="stale_continuation",
            ) from error
        raise
    if sha256_hex(raw) != continuation.revision:
        raise UniEditError(
            "continuation target bytes changed after the prior read",
            code="stale_continuation",
        )

    loaded = load_raw_file(path, raw, config, rule, stat_result=stat_result)
    return read_loaded_linear(
        loaded,
        line_start=continuation.line_start,
        line_end=continuation.line_end,
        max_bytes=continuation.max_bytes,
        max_tokens=continuation.max_tokens,
        continuation_config=continuation.config_path,
        continuing=True,
        result_meter=result_meter,
    )


def read_loaded_linear(
    loaded: LoadedFile,
    *,
    line_start: int | None,
    line_end: int | None,
    max_bytes: int | None,
    max_tokens: int | None,
    continuation_config: Path | None,
    continuing: bool = False,
    result_meter: ReadResultMeter | None = None,
) -> dict[str, object]:
    text = loaded.text
    data = loaded.profile.to_dict()
    selected_text = text
    line_entries: list[dict[str, object]] | None = None
    first_selected_line = 1
    if line_start is not None or line_end is not None:
        if line_start is None or line_end is None:
            raise UniEditError("line range requires both start and end", code="invalid_arguments")
        selected_text, line_entries = slice_line_range_entries(text, line_start, line_end)
        first_selected_line = line_start
        data["line_start"] = line_start
        data["line_end"] = line_end

    if max_bytes is None and max_tokens is None:
        data["text"] = selected_text
        if line_entries is not None:
            data["lines"] = line_entries
        return data

    validate_read_limits(max_bytes=max_bytes, max_tokens=max_tokens)
    if result_meter is not None:
        return envelope_bounded_linear_result(
            loaded,
            base_data=data,
            selected_text=selected_text,
            line_entries=line_entries,
            first_selected_line=first_selected_line,
            max_bytes=max_bytes,
            max_tokens=max_tokens,
            continuation_config=continuation_config,
            continuing=continuing,
            result_meter=result_meter,
        )

    bounded_text, returned_lines, read_limit = limit_read_text(
        selected_text,
        first_line=first_selected_line,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )
    data["text"] = bounded_text
    if line_entries is not None:
        data["lines"] = line_entries[:returned_lines]
    if read_limit is not None:
        if continuing and returned_lines == 0:
            raise UniEditError(
                "the next complete line exceeds the continuation read budget",
                code="read_budget_exceeded",
                details={
                    "revision": loaded.profile.sha256,
                    "next_line": read_limit["next_line"],
                    "limits": read_limit["limits"],
                    "required": first_line_metrics(selected_text),
                },
            )
        data["truncated"] = True
        if returned_lines > 0:
            total = read_limit["total"]
            if not isinstance(total, dict):
                raise AssertionError("read limit total must be an object")
            total_lines = total["lines"]
            next_line = read_limit["next_line"]
            if not isinstance(total_lines, int) or not isinstance(next_line, int):
                raise AssertionError("read limit line counts must be integers")
            actual_end = first_selected_line + total_lines - 1
            if next_line <= actual_end:
                read_limit["continuation"] = encode_read_continuation(
                    ReadContinuation(
                        path=loaded.path,
                        revision=loaded.profile.sha256,
                        budget_scope="content",
                        line_start=next_line,
                        line_end=actual_end,
                        config_path=continuation_config,
                        policy=read_policy_fingerprint(
                            loaded.path,
                            loaded.config,
                            loaded.rule,
                            explicit_config=continuation_config,
                        ),
                        max_bytes=max_bytes,
                        max_tokens=max_tokens,
                    )
                )
        data["read_limit"] = read_limit
    return data


def envelope_bounded_linear_result(
    loaded: LoadedFile,
    *,
    base_data: dict[str, object],
    selected_text: str,
    line_entries: list[dict[str, object]] | None,
    first_selected_line: int,
    max_bytes: int | None,
    max_tokens: int | None,
    continuation_config: Path | None,
    continuing: bool,
    result_meter: ReadResultMeter,
) -> dict[str, object]:
    selected_lines = split_text_lines(selected_text)
    total_lines = len(selected_lines)
    total_metrics = read_content_metrics(selected_text, total_lines)
    full = build_linear_read_candidate(
        loaded,
        base_data=base_data,
        selected_lines=selected_lines,
        line_entries=line_entries,
        first_selected_line=first_selected_line,
        returned_lines=total_lines,
        total_metrics=total_metrics,
        limited_by=[],
        max_bytes=max_bytes,
        max_tokens=max_tokens,
        continuation_config=continuation_config,
    )
    full_output = result_meter(full)
    if read_result_fits(
        full_output,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    ):
        return full

    limited_by = read_result_limit_names(
        full_output,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )
    if total_lines == 0:
        raise envelope_read_budget_error(
            loaded,
            next_line=first_selected_line,
            required=read_content_metrics("", 0),
            required_output=full_output,
            limited_by=limited_by,
            max_bytes=max_bytes,
            max_tokens=max_tokens,
        )

    _bounded_text, content_upper, _content_limit = limit_read_text(
        selected_text,
        first_line=first_selected_line,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )
    upper = min(content_upper, total_lines - 1)
    best: dict[str, object] | None = None
    low = 1
    high = upper
    while low <= high:
        candidate_lines = (low + high) // 2
        candidate = build_linear_read_candidate(
            loaded,
            base_data=base_data,
            selected_lines=selected_lines,
            line_entries=line_entries,
            first_selected_line=first_selected_line,
            returned_lines=candidate_lines,
            total_metrics=total_metrics,
            limited_by=limited_by,
            max_bytes=max_bytes,
            max_tokens=max_tokens,
            continuation_config=continuation_config,
        )
        if read_result_fits(
            result_meter(candidate),
            max_bytes=max_bytes,
            max_tokens=max_tokens,
        ):
            best = candidate
            low = candidate_lines + 1
        else:
            high = candidate_lines - 1
    if best is not None:
        return best

    zero = build_linear_read_candidate(
        loaded,
        base_data=base_data,
        selected_lines=selected_lines,
        line_entries=line_entries,
        first_selected_line=first_selected_line,
        returned_lines=0,
        total_metrics=total_metrics,
        limited_by=limited_by,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
        continuation_config=continuation_config,
    )
    zero_output = result_meter(zero)
    if not continuing and read_result_fits(
        zero_output,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    ):
        return zero

    smallest = build_linear_read_candidate(
        loaded,
        base_data=base_data,
        selected_lines=selected_lines,
        line_entries=line_entries,
        first_selected_line=first_selected_line,
        returned_lines=1,
        total_metrics=total_metrics,
        limited_by=limited_by,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
        continuation_config=continuation_config,
    )
    smallest_output = result_meter(smallest)
    raise envelope_read_budget_error(
        loaded,
        next_line=first_selected_line,
        required=read_content_metrics(selected_lines[0], 1),
        required_output=smallest_output if continuing else zero_output,
        limited_by=read_result_limit_names(
            smallest_output if continuing else zero_output,
            max_bytes=max_bytes,
            max_tokens=max_tokens,
        ),
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )


def build_linear_read_candidate(
    loaded: LoadedFile,
    *,
    base_data: dict[str, object],
    selected_lines: list[str],
    line_entries: list[dict[str, object]] | None,
    first_selected_line: int,
    returned_lines: int,
    total_metrics: dict[str, int],
    limited_by: list[str],
    max_bytes: int | None,
    max_tokens: int | None,
    continuation_config: Path | None,
) -> dict[str, object]:
    data = dict(base_data)
    returned_text = "".join(selected_lines[:returned_lines])
    data["text"] = returned_text
    if line_entries is not None:
        data["lines"] = line_entries[:returned_lines]
    total_lines = len(selected_lines)
    if returned_lines >= total_lines:
        return data

    next_line = first_selected_line + returned_lines
    data["truncated"] = True
    read_limit: dict[str, object] = {
        "limits": {"max_bytes": max_bytes, "max_tokens": max_tokens},
        "limited_by": limited_by,
        "returned": read_content_metrics(returned_text, returned_lines),
        "total": total_metrics,
        "next_line": next_line,
    }
    if returned_lines > 0:
        actual_end = first_selected_line + total_lines - 1
        read_limit["continuation"] = encode_read_continuation(
            ReadContinuation(
                path=loaded.path,
                revision=loaded.profile.sha256,
                budget_scope="compact",
                line_start=next_line,
                line_end=actual_end,
                config_path=continuation_config,
                policy=read_policy_fingerprint(
                    loaded.path,
                    loaded.config,
                    loaded.rule,
                    explicit_config=continuation_config,
                ),
                max_bytes=max_bytes,
                max_tokens=max_tokens,
            )
        )
    data["read_limit"] = read_limit
    return data


def read_result_fits(
    metrics: tuple[int, int],
    *,
    max_bytes: int | None,
    max_tokens: int | None,
) -> bool:
    return not read_result_limit_names(
        metrics,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )


def read_result_limit_names(
    metrics: tuple[int, int],
    *,
    max_bytes: int | None,
    max_tokens: int | None,
) -> list[str]:
    byte_count, token_count = metrics
    limited_by: list[str] = []
    if max_bytes is not None and byte_count > max_bytes:
        limited_by.append("max_bytes")
    if max_tokens is not None and token_count > max_tokens:
        limited_by.append("max_tokens")
    return limited_by


def envelope_read_budget_error(
    loaded: LoadedFile,
    *,
    next_line: int,
    required: dict[str, int],
    required_output: tuple[int, int],
    limited_by: list[str],
    max_bytes: int | None,
    max_tokens: int | None,
) -> UniEditError:
    return UniEditError(
        "no complete line plus compact metadata fits within the read budget",
        code="read_budget_exceeded",
        details={
            "revision": loaded.profile.sha256,
            "next_line": next_line,
            "limits": {"max_bytes": max_bytes, "max_tokens": max_tokens},
            "required": required,
            "required_output": {
                "bytes": required_output[0],
                "estimated_tokens": required_output[1],
            },
            "limited_by": limited_by,
        },
    )


def first_line_metrics(text: str) -> dict[str, int]:
    lines = split_text_lines(text)
    first_line = lines[0] if lines else ""
    return read_content_metrics(first_line, 1 if lines else 0)


def read_policy_fingerprint(
    path: Path,
    config: Config,
    rule: Rule,
    *,
    explicit_config: Path | None,
) -> str:
    resolved_root = config.root_dir.resolve()
    if explicit_config is not None:
        mode = "explicit"
    elif config.config_path is not None:
        mode = "discovered"
    else:
        mode = "none"
    relative_path: str | None = None
    if config.config_path is not None:
        relative_path = path.relative_to(resolved_root).as_posix()
    evidence: dict[str, object] = {
        "evidence_version": 1,
        "target": str(path),
        "config_mode": mode,
        "config_path": (
            str(config.config_path.resolve()) if config.config_path is not None else None
        ),
        "root": str(resolved_root),
        "relative_path": relative_path,
        "rule": {
            "glob": rule.glob,
            "encoding": rule.encoding,
            "newline": rule.newline,
            "managed": rule.managed,
        },
    }
    return sha256_hex(canonical_json_bytes(evidence))


def encode_read_continuation(continuation: ReadContinuation) -> str:
    payload: dict[str, object] = {
        "budget_scope": continuation.budget_scope,
        "config": (
            str(continuation.config_path)
            if continuation.config_path is not None
            else None
        ),
        "limits": {
            "max_bytes": continuation.max_bytes,
            "max_tokens": continuation.max_tokens,
        },
        "path": str(continuation.path),
        "policy": continuation.policy,
        "range": [continuation.line_start, continuation.line_end],
        "revision": continuation.revision,
    }
    payload_bytes = canonical_json_bytes(payload)
    if len(payload_bytes) > MAX_CONTINUATION_PAYLOAD_BYTES:
        raise UniEditError(
            "generated continuation payload exceeds the supported size",
            code="continuation_too_large",
        )
    checksum = hashlib.sha256(payload_bytes).digest()
    token = (
        f"{CONTINUATION_PREFIX}.{base64url_encode(payload_bytes)}."
        f"{base64url_encode(checksum)}"
    )
    if len(token.encode("ascii")) > MAX_CONTINUATION_TOKEN_BYTES:
        raise UniEditError(
            "generated continuation token exceeds the supported size",
            code="continuation_too_large",
        )
    return token


def decode_read_continuation(token: str) -> ReadContinuation:
    if len(token) > MAX_CONTINUATION_TOKEN_BYTES:
        raise UniEditError(
            "continuation token exceeds the supported size",
            code="continuation_too_large",
        )
    try:
        token_bytes = token.encode("ascii")
    except UnicodeEncodeError as error:
        raise invalid_continuation() from error
    if len(token_bytes) > MAX_CONTINUATION_TOKEN_BYTES:
        raise UniEditError(
            "continuation token exceeds the supported size",
            code="continuation_too_large",
        )
    parts = token.split(".")
    if len(parts) != 3:
        raise invalid_continuation()
    prefix, payload_text, checksum_text = parts
    if prefix != CONTINUATION_PREFIX:
        if prefix.startswith("uec"):
            raise UniEditError(
                "continuation token version is not supported",
                code="unsupported_continuation_version",
            )
        raise invalid_continuation()
    payload_bytes = base64url_decode(payload_text)
    if len(payload_bytes) > MAX_CONTINUATION_PAYLOAD_BYTES:
        raise UniEditError(
            "continuation payload exceeds the supported size",
            code="continuation_too_large",
        )
    checksum = base64url_decode(checksum_text)
    if len(checksum) != hashlib.sha256().digest_size:
        raise invalid_continuation()
    if hashlib.sha256(payload_bytes).digest() != checksum:
        raise invalid_continuation()

    try:
        payload_value = payload_bytes.decode("utf-8")
        parsed: object = json.loads(
            payload_value,
            object_pairs_hook=strict_json_object,
            parse_constant=reject_json_constant,
        )
        canonical_payload = canonical_json_bytes(parsed)
    except (UnicodeDecodeError, json.JSONDecodeError, ValueError, RecursionError) as error:
        raise invalid_continuation() from error
    if canonical_payload != payload_bytes:
        raise invalid_continuation()
    if not isinstance(parsed, dict):
        raise invalid_continuation()
    if set(parsed) != {
        "budget_scope",
        "config",
        "limits",
        "path",
        "policy",
        "range",
        "revision",
    }:
        raise invalid_continuation()

    budget_scope = parsed["budget_scope"]
    path_text = parsed["path"]
    config_text = parsed["config"]
    revision = parsed["revision"]
    policy = parsed["policy"]
    line_range = parsed["range"]
    limits = parsed["limits"]
    if budget_scope == "content":
        validated_scope: ReadBudgetScope = "content"
    elif budget_scope == "compact":
        validated_scope = "compact"
    else:
        raise invalid_continuation()
    if not isinstance(path_text, str) or not valid_token_path_text(path_text):
        raise invalid_continuation()
    if config_text is not None and (
        not isinstance(config_text, str) or not valid_token_path_text(config_text)
    ):
        raise invalid_continuation()
    if not isinstance(revision, str) or not valid_digest(revision):
        raise invalid_continuation()
    if not isinstance(policy, str) or not valid_digest(policy):
        raise invalid_continuation()
    if not isinstance(line_range, list) or len(line_range) != 2:
        raise invalid_continuation()
    line_start = validated_token_integer(line_range[0])
    line_end = validated_token_integer(line_range[1])
    if line_end < line_start:
        raise invalid_continuation()
    if not isinstance(limits, dict) or set(limits) != {"max_bytes", "max_tokens"}:
        raise invalid_continuation()
    max_bytes = validated_optional_token_integer(limits["max_bytes"])
    max_tokens = validated_optional_token_integer(limits["max_tokens"])
    if max_bytes is None and max_tokens is None:
        raise invalid_continuation()
    return ReadContinuation(
        path=Path(path_text),
        revision=revision,
        budget_scope=validated_scope,
        line_start=line_start,
        line_end=line_end,
        config_path=Path(config_text) if config_text is not None else None,
        policy=policy,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )


def canonical_json_bytes(value: object) -> bytes:
    return json.dumps(
        value,
        ensure_ascii=False,
        sort_keys=True,
        separators=(",", ":"),
        allow_nan=False,
    ).encode("utf-8")


def base64url_encode(raw: bytes) -> str:
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode("ascii")


def base64url_decode(value: str) -> bytes:
    if not value or "=" in value:
        raise invalid_continuation()
    try:
        raw = base64.b64decode(
            value + ("=" * (-len(value) % 4)),
            altchars=b"-_",
            validate=True,
        )
    except (ValueError, binascii.Error) as error:
        raise invalid_continuation() from error
    if base64url_encode(raw) != value:
        raise invalid_continuation()
    return raw


def strict_json_object(pairs: list[tuple[str, object]]) -> dict[str, object]:
    result: dict[str, object] = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate continuation JSON key")
        result[key] = value
    return result


def reject_json_constant(_value: str) -> object:
    raise ValueError("non-finite continuation JSON number")


def valid_token_path_text(value: str) -> bool:
    if not value or "\x00" in value:
        return False
    try:
        value.encode("utf-8")
    except UnicodeEncodeError:
        return False
    if os.name != "nt" and value.startswith("//"):
        return False
    path = Path(value)
    return (
        path.is_absolute()
        and str(path) == value
        and "." not in path.parts
        and ".." not in path.parts
    )


def valid_digest(value: str) -> bool:
    return len(value) == 64 and all(
        character in "0123456789abcdef" for character in value
    )


def validated_token_integer(value: object) -> int:
    if isinstance(value, bool) or not isinstance(value, int):
        raise invalid_continuation()
    if value < 1 or value > MAX_READ_INTEGER:
        raise invalid_continuation()
    return value


def validated_optional_token_integer(value: object) -> int | None:
    if value is None:
        return None
    return validated_token_integer(value)


def invalid_continuation() -> UniEditError:
    return UniEditError(
        "continuation token is malformed or non-canonical",
        code="invalid_continuation",
    )


def create_file(
    file_path: Path,
    text: str,
    config_path: Path | None = None,
    *,
    encoding: str | None = None,
    newline: str | None = None,
    auto_verify: bool = False,
) -> dict[str, object]:
    expanded_path = file_path.expanduser()
    if not expanded_path.is_absolute():
        expanded_path = Path.cwd() / expanded_path
    path = expanded_path.parent.resolve() / expanded_path.name
    config, rule = resolve_config_rule(path, config_path)
    if os.path.lexists(path):
        raise UniEditError(f"refusing to overwrite existing path: {path}", code="path_exists")
    if not path.parent.is_dir():
        raise UniEditError(
            f"parent directory does not exist: {path.parent}",
            code="parent_not_found",
        )
    if text.startswith("\ufeff"):
        raise UniEditError(
            "create content must not start with a BOM; output BOM is controlled by encoding policy",
            code="input_bom_not_allowed",
        )

    selected_encoding = resolve_create_encoding(rule.encoding, encoding)
    selected_newline = resolve_create_newline(rule.newline, newline)
    output_text = normalize_newlines(text, selected_newline) if selected_newline else text
    output_encoding, output_bom = create_encoding_parts(selected_encoding)
    output_bytes = encode_text(output_text, output_encoding, output_bom)
    candidate = load_raw_file(path, output_bytes, config, rule)
    ensure_semantic_text_safe(candidate)
    issues = verification_issues(candidate)
    if candidate.text != output_text:
        issues.insert(0, "candidate encode/decode changed text")
    if issues:
        raise UniEditError(
            "candidate verification failed: " + "; ".join(issues),
            code="candidate_verification_failed",
        )

    created_stat = write_exclusive(path, output_bytes)
    cleanup_stat = created_stat
    try:
        refreshed = load_file(path, config_path=config.config_path)
        if (
            refreshed.raw != output_bytes
            or refreshed.stat_result is None
            or not created_file_identity_matches(refreshed.stat_result, created_stat)
        ):
            raise UniEditError(
                f"file changed while completing create: {path}",
                code="concurrent_modification",
            )
        if os.name == "nt":
            cleanup_stat = refreshed.stat_result
        result: dict[str, object] = {
            "created": True,
            "changed": True,
            "before_sha256": None,
            "after_sha256": refreshed.profile.sha256,
            "match_count": 0,
            "matched_text": "",
            "requested_encoding": selected_encoding,
            "profile": refreshed.profile.to_dict(),
        }
        if auto_verify:
            enrich_write_result(result, path, config.config_path)
            verified = result["verified"]
            if not isinstance(verified, dict) or verified.get("ok") is not True:
                raise UniEditError(
                    f"post-create verification failed for {path}",
                    code="post_write_verification_failed",
                )
        return result
    except Exception as error:
        removed = remove_created_file_if_unchanged(path, output_bytes, cleanup_stat)
        if not removed and os.path.lexists(path):
            raise UniEditError(
                f"create failed and the target was retained or changed: {path}; "
                f"inspect it before recovery ({error})",
                code="create_recovery_required",
            ) from error
        raise


def path_policy(file_path: Path, config_path: Path | None = None) -> dict[str, object]:
    path = file_path.expanduser().resolve()
    try:
        config = discover_config(path, explicit_path=config_path)
    except ConfigError as error:
        return {
            "state": "policy_error",
            "managed": None,
            "path": str(path),
            "exists": path.is_file(),
            "config_path": str(config_path.resolve()) if config_path else None,
            "root_dir": str(config_path.resolve().parent) if config_path else None,
            "relative_path": None,
            "matched_rule": None,
            "error": "invalid_config",
            "reason": str(error),
        }

    if not config.config_path:
        return {
            "state": "unmanaged",
            "managed": False,
            "path": str(path),
            "exists": path.is_file(),
            "config_path": None,
            "root_dir": None,
            "relative_path": None,
            "matched_rule": None,
            "error": None,
            "reason": "no .uni-edit.toml found",
        }

    try:
        rule = config.resolve_for(path)
        relative_path = path.relative_to(config.root_dir.resolve()).as_posix()
    except PathOutsideRootError as error:
        return {
            "state": "policy_error",
            "managed": None,
            "path": str(path),
            "exists": path.is_file(),
            "config_path": str(config.config_path),
            "root_dir": str(config.root_dir.resolve()),
            "relative_path": None,
            "matched_rule": None,
            "error": "path_outside_root",
            "reason": str(error),
        }

    return {
        "state": "managed" if rule.managed else "unmanaged",
        "managed": rule.managed,
        "path": str(path),
        "exists": path.is_file(),
        "config_path": str(config.config_path),
        "root_dir": str(config.root_dir.resolve()),
        "relative_path": relative_path,
        "matched_rule": rule.glob,
        "error": None,
        "reason": "matched path policy",
    }


def replace_in_file(
    file_path: Path,
    old_text: str,
    new_text: str,
    occurrence: int | None = None,
    expect_hash: str | None = None,
    config_path: Path | None = None,
    *,
    require_hash: bool = False,
    auto_verify: bool = False,
) -> dict[str, object]:
    loaded = load_file(file_path, config_path=config_path)
    check_expected_hash(loaded, expect_hash, file_path, require_hash=require_hash)
    ensure_write_safe(loaded)

    target_newline = resolve_write_newline(loaded.rule.newline, loaded.profile.dominant_newline)
    updated_text, match_count, used_old = apply_replace(
        loaded.text,
        old_text,
        new_text,
        target_newline=target_newline,
        occurrence=occurrence,
    )
    updated_text = apply_newline_write_policy(loaded.rule.newline, updated_text)
    result = finalize_write(loaded, updated_text, match_count=match_count, used_old=used_old)
    if auto_verify:
        enrich_write_result(result, loaded.path, config_path)
    return result


def patch_file(
    file_path: Path,
    patch_text: str,
    expect_hash: str | None,
    config_path: Path | None = None,
    *,
    auto_verify: bool = False,
    dry_run: bool = False,
    max_diff_lines: int = DEFAULT_MAX_DIFF_LINES,
) -> dict[str, object]:
    loaded = load_file(file_path, config_path=config_path)
    check_expected_hash(loaded, expect_hash, file_path, require_hash=True)
    ensure_write_safe(loaded)
    try:
        patch = parse_unified_diff(patch_text)
        target_newline = resolve_write_newline(
            loaded.rule.newline,
            loaded.profile.dominant_newline,
        )
        application = apply_unified_patch(
            loaded.text,
            patch,
            addition_newline=target_newline,
        )
    except UnifiedDiffError as error:
        raise UniEditError(str(error), code=error.code) from error

    if application.text == loaded.text:
        raise UniEditError(
            "patch produces no content change",
            code="patch_no_change",
        )

    updated_text = apply_newline_write_policy(loaded.rule.newline, application.text)
    hunk_count = application.hunk_count
    if dry_run:
        result = preview_candidate(
            loaded,
            updated_text,
            match_count=hunk_count,
            max_diff_lines=max_diff_lines,
        )
    else:
        result = finalize_write(
            loaded,
            updated_text,
            match_count=hunk_count,
            used_old="",
        )
        if auto_verify:
            enrich_write_result(result, loaded.path, config_path)
    result.pop("match_count", None)
    result.pop("matched_text", None)
    result["hunk_count"] = hunk_count
    result["added_lines"] = application.added_lines
    result["removed_lines"] = application.removed_lines
    result["context_lines"] = application.context_lines
    result["patch_headers"] = {
        "old": patch.old_label,
        "new": patch.new_label,
    }
    return result


def apply_spec(
    spec_path: Path,
    config_path: Path | None = None,
    *,
    require_hash: bool = False,
    auto_verify: bool = False,
    dry_run: bool = False,
    max_diff_lines: int = DEFAULT_MAX_DIFF_LINES,
) -> dict[str, object]:
    spec_file = spec_path.resolve()
    try:
        with spec_file.open("r", encoding="utf-8") as handle:
            spec_text = handle.read()
    except OSError as error:
        raise UniEditError(f"cannot read apply spec {spec_file}: {error}", code="invalid_spec") from error
    return apply_spec_text(
        spec_text,
        config_path=config_path,
        require_hash=require_hash,
        auto_verify=auto_verify,
        base_dir=spec_file.parent,
        dry_run=dry_run,
        max_diff_lines=max_diff_lines,
    )


def apply_spec_text(
    spec_text: str,
    config_path: Path | None = None,
    *,
    require_hash: bool = False,
    auto_verify: bool = False,
    base_dir: Path | None = None,
    dry_run: bool = False,
    max_diff_lines: int = DEFAULT_MAX_DIFF_LINES,
) -> dict[str, object]:
    try:
        spec = json.loads(spec_text)
    except json.JSONDecodeError as error:
        raise UniEditError(f"invalid JSON in apply spec: {error}", code="invalid_spec") from error

    if not isinstance(spec, dict):
        raise UniEditError("apply spec must be a JSON object", code="invalid_spec")

    version = spec.get("version", 1)
    if isinstance(version, bool) or not isinstance(version, int) or version not in {1, 2}:
        raise UniEditError("apply spec 'version' must be 1 or 2", code="invalid_spec")
    if version == 2:
        return apply_batch_spec_object(
            spec,
            config_path=config_path,
            base_dir=base_dir,
            auto_verify=auto_verify,
            dry_run=dry_run,
            max_diff_lines=max_diff_lines,
        )

    file_field, edits = validate_apply_spec_schema(spec)

    file_path = Path(file_field)
    if not file_path.is_absolute():
        file_path = ((base_dir or Path.cwd()) / file_path).resolve()

    loaded = load_file(file_path, config_path=config_path)
    check_expected_hash(loaded, spec.get("expect_hash"), file_path, require_hash=require_hash)
    ensure_write_safe(loaded)
    text, total_matches, last_used_old = prepare_structured_apply_text(loaded, edits)

    if dry_run:
        return preview_candidate(
            loaded,
            text,
            match_count=total_matches,
            max_diff_lines=max_diff_lines,
        )

    result = finalize_write(loaded, text, match_count=total_matches, used_old=last_used_old)
    if auto_verify:
        enrich_write_result(result, file_path, config_path)
    return result


def prepare_structured_apply_text(
    loaded: LoadedFile,
    edits: list[dict[str, object]],
) -> tuple[str, int, str]:
    target_newline = resolve_write_newline(loaded.rule.newline, loaded.profile.dominant_newline)
    write_bom = resolve_write_bom(loaded.rule.encoding, loaded.profile.bom)
    text = loaded.text
    total_matches = 0
    last_used_old = ""
    for index, edit in enumerate(edits, start=1):
        text, match_count, used_old = apply_structured_edit(
            text,
            edit,
            index=index,
            target_newline=target_newline,
            encoding=loaded.profile.encoding,
            bom=write_bom,
        )
        total_matches += match_count
        last_used_old = used_old
    return apply_newline_write_policy(loaded.rule.newline, text), total_matches, last_used_old


def validate_apply_spec_schema(
    spec: dict[str, object],
) -> tuple[str, list[dict[str, object]]]:
    allowed_spec_keys = frozenset({"version", "file", "expect_hash", "edits"})
    _reject_unknown_spec_keys(spec, allowed_spec_keys, "apply spec")

    version = spec.get("version", 1)
    if isinstance(version, bool) or not isinstance(version, int) or version != 1:
        raise UniEditError("apply spec 'version' must be 1", code="invalid_spec")

    file_field = spec.get("file")
    if not isinstance(file_field, str) or not file_field.strip():
        raise UniEditError("apply spec requires a non-empty 'file' field", code="invalid_spec")

    if "expect_hash" in spec:
        expect_hash = spec["expect_hash"]
        if not isinstance(expect_hash, str) or not expect_hash.strip():
            raise UniEditError(
                "apply spec 'expect_hash' must be a non-empty string",
                code="invalid_spec",
            )

    edits_value = spec.get("edits")
    if not isinstance(edits_value, list) or not edits_value:
        raise UniEditError("apply spec requires a non-empty 'edits' array", code="invalid_spec")

    edits: list[dict[str, object]] = []
    for index, edit_value in enumerate(edits_value, start=1):
        if not isinstance(edit_value, dict):
            raise UniEditError(f"edit #{index} must be an object", code="invalid_spec")
        _validate_edit_schema(edit_value, index)
        edits.append(edit_value)

    return file_field, edits


def validate_batch_apply_spec_schema(
    spec: dict[str, object],
) -> list[dict[str, object]]:
    _reject_unknown_spec_keys(spec, frozenset({"version", "files"}), "batch apply spec")
    if spec.get("version") != 2:
        raise UniEditError("batch apply spec 'version' must be 2", code="invalid_spec")

    files_value = spec.get("files")
    if not isinstance(files_value, list) or not files_value:
        raise UniEditError(
            "batch apply spec requires a non-empty 'files' array",
            code="invalid_spec",
        )

    files: list[dict[str, object]] = []
    allowed_file_keys = frozenset({"file", "expect_hash", "edits"})
    for file_index, file_value in enumerate(files_value, start=1):
        if not isinstance(file_value, dict):
            raise UniEditError(
                f"batch file #{file_index} must be an object",
                code="invalid_spec",
            )
        _reject_unknown_spec_keys(file_value, allowed_file_keys, f"batch file #{file_index}")

        file_field = file_value.get("file")
        if not isinstance(file_field, str) or not file_field.strip():
            raise UniEditError(
                f"batch file #{file_index} requires a non-empty 'file' field",
                code="invalid_spec",
            )

        expect_hash = file_value.get("expect_hash")
        if not isinstance(expect_hash, str) or not valid_digest(expect_hash):
            raise UniEditError(
                f"batch file #{file_index} requires a lowercase SHA-256 'expect_hash'",
                code="invalid_spec",
            )

        edits_value = file_value.get("edits")
        if not isinstance(edits_value, list) or not edits_value:
            raise UniEditError(
                f"batch file #{file_index} requires a non-empty 'edits' array",
                code="invalid_spec",
            )

        edits: list[dict[str, object]] = []
        for edit_index, edit_value in enumerate(edits_value, start=1):
            if not isinstance(edit_value, dict):
                raise UniEditError(
                    f"batch file #{file_index} edit #{edit_index} must be an object",
                    code="invalid_spec",
                )
            try:
                _validate_edit_schema(edit_value, edit_index)
            except UniEditError as error:
                raise UniEditError(
                    f"batch file #{file_index}: {error}",
                    code=error.code,
                    details=error.details,
                ) from error
            edits.append(edit_value)

        files.append(
            {
                "file": file_field,
                "expect_hash": expect_hash,
                "edits": edits,
            }
        )
    return files


def apply_batch_spec_object(
    spec: dict[str, object],
    *,
    config_path: Path | None,
    base_dir: Path | None,
    auto_verify: bool,
    dry_run: bool,
    max_diff_lines: int,
) -> dict[str, object]:
    file_specs = validate_batch_apply_spec_schema(spec)
    resolved_base = (base_dir or Path.cwd()).resolve()
    canonical_targets: set[Path] = set()
    inode_targets: dict[tuple[int, int], Path] = {}
    plans: list[BatchApplyPlan] = []
    batch_root: Path | None = None
    batch_config: Path | None = None

    for index, file_spec in enumerate(file_specs, start=1):
        file_field = file_spec["file"]
        expect_hash = file_spec["expect_hash"]
        edits_value = file_spec["edits"]
        if (
            not isinstance(file_field, str)
            or not isinstance(expect_hash, str)
            or not isinstance(edits_value, list)
        ):
            raise UniEditError(f"invalid batch file #{index}", code="invalid_spec")

        file_path = Path(file_field)
        if not file_path.is_absolute():
            file_path = (resolved_base / file_path).resolve()
        else:
            file_path = file_path.expanduser().resolve()
        if file_path in canonical_targets:
            raise UniEditError(
                f"duplicate canonical batch target: {file_path}",
                code="duplicate_batch_target",
            )
        canonical_targets.add(file_path)

        loaded = load_file(file_path, config_path=config_path)
        configured_path = loaded.config.config_path
        if configured_path is None:
            raise UniEditError(
                f"batch apply requires a discovered or explicit config for {file_path}",
                code="batch_config_required",
            )
        resolved_config = configured_path.resolve()
        resolved_root = loaded.config.root_dir.resolve()
        if loaded.path == resolved_config:
            raise UniEditError(
                f"batch apply cannot target its config file: {loaded.path}",
                code="batch_config_target",
            )
        if batch_config is None:
            batch_config = resolved_config
            batch_root = resolved_root
        elif batch_config != resolved_config or batch_root != resolved_root:
            raise UniEditError(
                f"batch targets must share one config root: {loaded.path}",
                code="batch_cross_root",
            )

        file_stat = loaded.stat_result
        if file_stat is None:
            raise UniEditError(
                f"missing file snapshot for {loaded.path}",
                code="concurrent_modification",
            )
        inode_key = (file_stat.st_dev, file_stat.st_ino)
        alias = inode_targets.get(inode_key)
        if alias is not None:
            raise UniEditError(
                f"duplicate inode batch targets: {alias} and {loaded.path}",
                code="duplicate_batch_target",
            )
        inode_targets[inode_key] = loaded.path

        check_expected_hash(loaded, expect_hash, file_path, require_hash=True)
        ensure_write_safe(loaded)
        edits = [edit for edit in edits_value if isinstance(edit, dict)]
        if len(edits) != len(edits_value):
            raise UniEditError(f"invalid edits for batch file #{index}", code="invalid_spec")
        updated_text, match_count, _used_old = prepare_structured_apply_text(loaded, edits)
        output_bytes, candidate = prepare_candidate(loaded, updated_text)
        plans.append(
            BatchApplyPlan(
                index=index,
                loaded=loaded,
                updated_text=updated_text,
                output_bytes=output_bytes,
                candidate=candidate,
                match_count=match_count,
                status="preflighted",
                result_sha256=loaded.profile.sha256,
            )
        )

    if batch_root is None or batch_config is None:
        raise UniEditError("batch apply has no targets", code="invalid_spec")
    if dry_run:
        return batch_apply_result(
            plans,
            root=batch_root,
            config_path=batch_config,
            ok=True,
            status="preflighted",
            max_diff_lines=max_diff_lines,
            preview=True,
        )
    return commit_batch_apply(
        plans,
        root=batch_root,
        config_path=batch_config,
        auto_verify=auto_verify,
    )


def commit_batch_apply(
    plans: list[BatchApplyPlan],
    *,
    root: Path,
    config_path: Path,
    auto_verify: bool,
) -> dict[str, object]:
    changed_plans = [plan for plan in plans if plan.output_bytes != plan.loaded.raw]
    try:
        for plan in changed_plans:
            plan.forward_temp = stage_batch_temp(
                plan.loaded.path,
                plan.output_bytes,
                plan.loaded.stat_result,
                purpose="candidate",
            )
            plan.rollback_temp = stage_batch_temp(
                plan.loaded.path,
                plan.loaded.raw,
                plan.loaded.stat_result,
                purpose="rollback",
            )
    except Exception as error:
        cleanup_batch_temps(plans)
        if isinstance(error, UniEditError):
            raise
        raise UniEditError(
            f"cannot stage batch apply: {error}",
            code="batch_stage_failed",
        ) from error

    active_plan: BatchApplyPlan | None = None
    try:
        for plan in plans:
            active_plan = plan
            assert_path_unchanged(
                plan.loaded.path,
                plan.loaded.raw,
                plan.loaded.stat_result,
            )

        for plan in plans:
            active_plan = plan
            if plan.output_bytes == plan.loaded.raw:
                plan.status = "unchanged"
                continue
            if plan.forward_temp is None:
                raise UniEditError(
                    f"missing staged candidate for {plan.loaded.path}",
                    code="batch_stage_failed",
                )
            plan.status = "committing"
            assert_path_unchanged(
                plan.loaded.path,
                plan.loaded.raw,
                plan.loaded.stat_result,
            )
            replace_staged_batch_file(
                plan.forward_temp,
                plan.loaded.path,
                purpose="commit",
            )
            plan.forward_temp = None
            plan.replaced = True
            refreshed = load_file(plan.loaded.path, config_path=config_path)
            plan.committed_stat = refreshed.stat_result
            plan.result_sha256 = refreshed.profile.sha256
            if refreshed.raw != plan.output_bytes:
                raise UniEditError(
                    f"file changed while completing batch write: {plan.loaded.path}",
                    code="concurrent_modification",
                )
            plan.status = "committed"

        for plan in plans:
            active_plan = plan
            if plan.replaced:
                assert_path_unchanged(
                    plan.loaded.path,
                    plan.output_bytes,
                    plan.committed_stat,
                )
            else:
                assert_path_unchanged(
                    plan.loaded.path,
                    plan.loaded.raw,
                    plan.loaded.stat_result,
                )

        if auto_verify:
            for plan in changed_plans:
                active_plan = plan
                verification = verify_file(plan.loaded.path, config_path=config_path)
                plan.verification = {
                    "ok": verification["ok"],
                    "issues": verification["issues"],
                }
                assert_path_unchanged(
                    plan.loaded.path,
                    plan.output_bytes,
                    plan.committed_stat,
                )
                if verification["ok"] is not True:
                    raise UniEditError(
                        f"post-write verification failed for {plan.loaded.path}",
                        code="batch_verification_failed",
                    )

        for plan in plans:
            active_plan = plan
            if plan.replaced:
                assert_path_unchanged(
                    plan.loaded.path,
                    plan.output_bytes,
                    plan.committed_stat,
                )
            else:
                assert_path_unchanged(
                    plan.loaded.path,
                    plan.loaded.raw,
                    plan.loaded.stat_result,
                )
    except Exception as error:
        if active_plan is not None and active_plan.error is None:
            active_plan.error = str(error)
        return rollback_batch_apply(
            plans,
            root=root,
            config_path=config_path,
            failure=error,
        )

    cleanup_batch_temps(plans)
    return batch_apply_result(
        plans,
        root=root,
        config_path=config_path,
        ok=True,
        status="committed",
    )


def rollback_batch_apply(
    plans: list[BatchApplyPlan],
    *,
    root: Path,
    config_path: Path,
    failure: Exception,
) -> dict[str, object]:
    rollback_incomplete = False
    for plan in reversed(plans):
        if not plan.replaced:
            if plan.output_bytes != plan.loaded.raw and plan.status != "unchanged":
                plan.status = "not_committed"
            refresh_batch_result_hash(plan)
            if (
                plan.output_bytes == plan.loaded.raw
                and plan.result_sha256 != plan.loaded.profile.sha256
            ):
                plan.status = "external_change"
            continue
        if plan.rollback_temp is None or plan.committed_stat is None:
            plan.status = "rollback_refused"
            plan.error = plan.error or "candidate state could not be proven before rollback"
            refresh_batch_result_hash(plan)
            rollback_incomplete = True
            continue
        try:
            assert_path_unchanged(
                plan.loaded.path,
                plan.output_bytes,
                plan.committed_stat,
            )
            replace_staged_batch_file(
                plan.rollback_temp,
                plan.loaded.path,
                purpose="rollback",
            )
            plan.rollback_temp = None
            plan.replaced = False
            restored = load_file(plan.loaded.path, config_path=config_path)
            if restored.raw != plan.loaded.raw:
                raise UniEditError(
                    f"rollback verification failed for {plan.loaded.path}",
                    code="batch_rollback_failed",
                )
            plan.result_sha256 = restored.profile.sha256
            plan.status = "rolled_back"
        except Exception as rollback_error:
            plan.status = "rollback_refused"
            plan.error = str(rollback_error)
            refresh_batch_result_hash(plan)
            rollback_incomplete = True

    cleanup_batch_temps(plans)
    failure_code = failure.code if isinstance(failure, UniEditError) else "batch_commit_failed"
    return batch_apply_result(
        plans,
        root=root,
        config_path=config_path,
        ok=False,
        status="partial_commit" if rollback_incomplete else "rolled_back",
        error_code=failure_code,
        message=str(failure),
    )


def refresh_batch_result_hash(plan: BatchApplyPlan) -> None:
    try:
        current_raw, _current_stat = read_path_snapshot(plan.loaded.path)
    except UniEditError:
        plan.result_sha256 = None
    else:
        plan.result_sha256 = sha256_hex(current_raw)


def batch_apply_result(
    plans: list[BatchApplyPlan],
    *,
    root: Path,
    config_path: Path,
    ok: bool,
    status: str,
    preview: bool = False,
    max_diff_lines: int = DEFAULT_MAX_DIFF_LINES,
    error_code: str | None = None,
    message: str | None = None,
) -> dict[str, object]:
    files = [
        batch_apply_file_result(
            plan,
            root=root,
            preview=preview,
            max_diff_lines=max_diff_lines,
        )
        for plan in plans
    ]
    result: dict[str, object] = {
        "ok": ok,
        "batch": True,
        "status": status,
        "preview": preview,
        "atomic_visibility": "per_file_only",
        "root": display_path(root),
        "config_path": display_path(config_path),
        "count": len(plans),
        "changed_count": sum(plan.output_bytes != plan.loaded.raw for plan in plans),
        "files": files,
    }
    verifications = [plan.verification for plan in plans if plan.verification is not None]
    if verifications:
        verification_issues: list[str] = []
        for item in verifications:
            issues = item.get("issues")
            if isinstance(issues, list):
                verification_issues.extend(
                    issue for issue in issues if isinstance(issue, str)
                )
        result["verified"] = {
            "ok": all(item.get("ok") is True for item in verifications),
            "issues": verification_issues,
        }
    recovery_required = [
        display_path(plan.loaded.path)
        for plan in plans
        if plan.status == "rollback_refused"
    ]
    if recovery_required:
        result["recovery_required"] = recovery_required
    if error_code is not None:
        result["error"] = error_code
    if message is not None:
        result["message"] = message
    return result


def batch_apply_file_result(
    plan: BatchApplyPlan,
    *,
    root: Path,
    preview: bool,
    max_diff_lines: int,
) -> dict[str, object]:
    try:
        relative_path = plan.loaded.path.relative_to(root)
    except ValueError:
        relative_path = plan.loaded.path
    result: dict[str, object] = {
        "index": plan.index,
        "path": display_path(plan.loaded.path),
        "relative_path": display_path(relative_path),
        "status": plan.status,
        "changed": plan.output_bytes != plan.loaded.raw,
        "before_sha256": plan.loaded.profile.sha256,
        "candidate_sha256": plan.candidate.profile.sha256,
        "after_sha256": plan.result_sha256,
        "match_count": plan.match_count,
        "profile": plan.candidate.profile.to_dict(),
    }
    if plan.error is not None:
        result["error"] = plan.error
    if plan.verification is not None:
        result["verified"] = plan.verification
    if preview:
        result["profile_changes"] = profile_change_details(
            plan.loaded.profile,
            plan.candidate.profile,
        )
        result.update(
            decoded_diff(
                plan.loaded.text,
                plan.candidate.text,
                from_label=f"a/{display_path(relative_path)}",
                to_label=f"b/{display_path(relative_path)}",
                max_lines=max_diff_lines,
            )
        )
    return result


def cleanup_batch_temps(plans: list[BatchApplyPlan]) -> None:
    for plan in plans:
        for attribute in ("forward_temp", "rollback_temp"):
            temp_path = getattr(plan, attribute)
            if not isinstance(temp_path, Path):
                continue
            try:
                temp_path.unlink(missing_ok=True)
            except OSError:
                pass
            setattr(plan, attribute, None)


def _validate_edit_schema(edit: dict[str, object], index: int) -> None:
    edit_type_value = edit.get("type", "replace")
    if not isinstance(edit_type_value, str) or not edit_type_value.strip():
        raise UniEditError(f"edit #{index} type must be a non-empty string", code="invalid_spec")
    edit_type = edit_type_value.strip()

    common = frozenset({"type"})
    occurrence = frozenset({"occurrence"})
    replace_old = ("old", "target", "anchor")
    replace_new = ("new", "replacement", "text")
    insert_anchor = ("anchor", "target", "old")
    insert_text = ("text", "new", "insert")
    span_start = ("start", "start_char", "start_offset")
    span_end = ("end", "end_char", "end_offset")
    byte_start = ("start_byte", "byte_start", "start")
    byte_end = ("end_byte", "byte_end", "end")
    expected_old = ("old", "expected_old")
    expected_old_hex = ("old_hex", "expected_old_hex")

    if edit_type == "replace":
        allowed = common | occurrence | frozenset(replace_old) | frozenset(replace_new)
        _reject_unknown_spec_keys(edit, allowed, f"edit #{index}")
        _validate_alias_group(edit, replace_old, index, required=True)
        _validate_alias_group(edit, replace_new, index, required=True)
        _require_string_any(edit, replace_old, index)
        _require_string_any(edit, replace_new, index)
        _optional_occurrence(edit, index)
        return

    if edit_type in {"insert_before", "insert_after"}:
        allowed = common | occurrence | frozenset(insert_anchor) | frozenset(insert_text)
        _reject_unknown_spec_keys(edit, allowed, f"edit #{index}")
        _validate_alias_group(edit, insert_anchor, index, required=True)
        _validate_alias_group(edit, insert_text, index, required=True)
        _require_string_any(edit, insert_anchor, index)
        _require_string_any(edit, insert_text, index)
        _optional_occurrence(edit, index)
        return

    if edit_type == "replace_span":
        allowed = (
            common
            | frozenset(span_start)
            | frozenset(span_end)
            | frozenset(replace_new)
            | frozenset(expected_old)
        )
        _reject_unknown_spec_keys(edit, allowed, f"edit #{index}")
        _validate_alias_group(edit, span_start, index, required=True)
        _validate_alias_group(edit, span_end, index, required=True)
        _validate_alias_group(edit, replace_new, index, required=True)
        _validate_alias_group(edit, expected_old, index, required=False)
        _require_int_any(edit, span_start, index)
        _require_int_any(edit, span_end, index)
        _require_string_any(edit, replace_new, index)
        _optional_string_any(edit, expected_old, index)
        return

    if edit_type in {"replace_bytes", "replace_byte_span"}:
        allowed = (
            common
            | frozenset(byte_start)
            | frozenset(byte_end)
            | frozenset(replace_new)
            | frozenset(expected_old)
            | frozenset(expected_old_hex)
        )
        _reject_unknown_spec_keys(edit, allowed, f"edit #{index}")
        _validate_alias_group(edit, byte_start, index, required=True)
        _validate_alias_group(edit, byte_end, index, required=True)
        _validate_alias_group(edit, replace_new, index, required=True)
        _validate_alias_group(edit, expected_old, index, required=False)
        _validate_alias_group(edit, expected_old_hex, index, required=False)
        _require_int_any(edit, byte_start, index)
        _require_int_any(edit, byte_end, index)
        _require_string_any(edit, replace_new, index)
        _optional_string_any(edit, expected_old, index)
        _optional_string_any(edit, expected_old_hex, index)
        return

    raise UniEditError(f"unsupported edit type: {edit_type}", code="unsupported_edit")


def _reject_unknown_spec_keys(
    payload: dict[str, object],
    allowed: frozenset[str],
    context: str,
) -> None:
    unknown = sorted(set(payload) - allowed)
    if unknown:
        keys = ", ".join(repr(key) for key in unknown)
        raise UniEditError(f"unknown field(s) in {context}: {keys}", code="invalid_spec")


def _validate_alias_group(
    payload: dict[str, object],
    keys: tuple[str, ...],
    index: int,
    *,
    required: bool,
) -> None:
    present = [key for key in keys if key in payload]
    if len(present) > 1:
        aliases = ", ".join(repr(key) for key in present)
        raise UniEditError(
            f"edit #{index} contains conflicting aliases: {aliases}",
            code="invalid_spec",
        )
    if required and not present:
        expected = " or ".join(repr(key) for key in keys)
        raise UniEditError(
            f"edit #{index} requires exactly one field from {expected}",
            code="invalid_spec",
        )


def verification_issues(loaded: LoadedFile) -> list[str]:
    write_bom = resolve_write_bom(loaded.rule.encoding, loaded.profile.bom)
    expected_bytes = encode_text(loaded.text, loaded.profile.encoding, write_bom)
    issues: list[str] = []

    if expected_bytes != loaded.raw:
        issues.append("decode/encode roundtrip changed bytes")

    if not loaded.profile.text_like or has_unsafe_control_characters(loaded.text):
        issues.append("file contains binary or unsafe control characters")

    if loaded.profile.encoding_requires_rule and loaded.rule.encoding == "auto":
        issues.append(encoding_rule_required_message(loaded.profile))

    issues.extend(encoding_rule_issues(loaded.rule.encoding, loaded.profile))

    newline_mode, expected_newline = parse_newline_policy(
        loaded.rule.newline,
        loaded.profile.dominant_newline,
    )
    if newline_mode != "preserve" and loaded.profile.newline != "none":
        actual = loaded.profile.dominant_newline
        if loaded.profile.newline == "mixed":
            detail = f"got mixed (dominant {actual})"
        elif actual != expected_newline:
            detail = f"got {actual}"
        else:
            detail = ""
        if detail:
            if newline_mode == "migrate":
                issues.append(
                    f"newline migration pending: target {expected_newline}, {detail}"
                )
            else:
                issues.append(f"required newline {expected_newline}, {detail}")

    return issues


def verify_file(
    file_path: Path,
    config_path: Path | None = None,
    *,
    baseline_raw: bytes | None = None,
    baseline_source: str | None = None,
) -> dict[str, object]:
    loaded = load_file(file_path, config_path=config_path)
    issues = verification_issues(loaded)

    baseline: dict[str, object] | None = None
    if baseline_raw is not None:
        source = baseline_source or "Git"
        try:
            baseline_loaded = load_raw_file(
                loaded.path,
                baseline_raw,
                loaded.config,
                loaded.rule,
            )
        except UniEditError as error:
            issues.append(f"Git baseline ({source}) could not be profiled: {error}")
            baseline = {
                "source": source,
                "error": error.code,
                "message": str(error),
            }
        else:
            issues.extend(
                git_baseline_profile_issues(
                    baseline_loaded.profile,
                    loaded.profile,
                    source,
                )
            )
            baseline = {
                "source": source,
                "profile": baseline_loaded.profile.to_dict(),
            }

    result: dict[str, object] = {
        "ok": not issues,
        "issues": issues,
        "profile": loaded.profile.to_dict(),
    }
    if baseline is not None:
        result["baseline"] = baseline
    return result


def verify_changed(
    start_path: Path | None = None,
    config_path: Path | None = None,
    *,
    all_files: bool = False,
) -> dict[str, object]:
    root = find_git_root(start_path or Path.cwd())
    changed_paths = collect_git_changed_files(root)
    files: list[dict[str, object]] = []
    skipped_unmanaged = 0
    baseline_count = 0

    for changed_path in changed_paths:
        relative = changed_path.relative
        path = (root / relative).resolve()
        if not path.is_file():
            continue
        policy = path_policy(path, config_path=config_path)
        if policy["state"] == "unmanaged" and not all_files:
            skipped_unmanaged += 1
            continue

        if policy["state"] == "policy_error":
            result = {
                "ok": False,
                "issues": [str(policy["reason"])],
                "error": policy["error"],
                "profile": {"path": display_path(path)},
            }
        else:
            baseline = read_git_baseline(
                root,
                relative,
                head_relative=changed_path.head_relative,
            )
            if baseline is not None:
                baseline_source, baseline_relative, baseline_raw = baseline
                baseline_count += 1
            else:
                baseline_source, baseline_relative, baseline_raw = None, None, None
            try:
                result = verify_file(
                    path,
                    config_path=config_path,
                    baseline_raw=baseline_raw,
                    baseline_source=baseline_source,
                )
                baseline_evidence = result.get("baseline")
                if isinstance(baseline_evidence, dict) and baseline_relative is not None:
                    baseline_evidence["relative_path"] = display_path(baseline_relative)
            except UniEditError as error:
                result = {
                    "ok": False,
                    "issues": [str(error)],
                    "error": error.code,
                    "profile": {"path": display_path(path)},
                }
        result["path"] = display_path(path)
        result["relative_path"] = display_path(relative)
        files.append(result)

    return {
        "ok": all(bool(item["ok"]) for item in files),
        "root": display_path(root),
        "changed_count": len(changed_paths),
        "count": len(files),
        "skipped_unmanaged": skipped_unmanaged,
        "baseline_count": baseline_count,
        "all_files": all_files,
        "files": files,
    }


def load_file(file_path: Path, config_path: Path | None = None) -> LoadedFile:
    path = file_path.expanduser().resolve()
    config, rule = resolve_config_rule(path, config_path)
    raw, stat_result = read_path_snapshot(path, initial=True)
    return load_raw_file(path, raw, config, rule, stat_result=stat_result)


def load_raw_file(
    path: Path,
    raw: bytes,
    config: Config,
    rule: Rule,
    *,
    stat_result: os.stat_result | None = None,
) -> LoadedFile:
    detection = detect_encoding(raw, rule.encoding)
    if detection.encoding not in SUPPORTED_ENCODINGS:
        raise UniEditError(
            f"unsupported encoding: {detection.encoding}",
            code="unsupported_encoding",
        )

    text = decode_text(raw, detection.encoding, detection.bom)
    newline, dominant_newline, mixed_newlines, newline_counts = analyze_newlines(text)
    profile = FileProfile(
        path=display_path(path),
        sha256=sha256_hex(raw),
        size=len(raw),
        encoding=detection.encoding,
        encoding_source=detection.source,
        bom=detection.bom,
        newline=newline,
        dominant_newline=dominant_newline,
        trailing_newline=detect_trailing_newline(text),
        mixed_newlines=mixed_newlines,
        newline_counts=newline_counts,
        text_like=looks_text_like(text),
        config_path=str(config.config_path) if config.config_path else None,
        matched_rule=rule.glob,
        managed=rule.managed,
        encoding_candidates=detection.candidates,
        ambiguous_encoding=detection.confidence == "ambiguous",
        encoding_confidence=detection.confidence,
        encoding_requires_rule=detection.requires_rule,
        encoding_evidence=detection.evidence,
    )
    return LoadedFile(
        path=path,
        raw=raw,
        text=text,
        profile=profile,
        config=config,
        rule=rule,
        stat_result=stat_result,
    )


def detect_trailing_newline(text: str) -> str:
    if text.endswith("\r\n"):
        return "crlf"
    if text.endswith("\n"):
        return "lf"
    if text.endswith("\r"):
        return "cr"
    return "none"


def git_baseline_profile_issues(
    before: FileProfile,
    after: FileProfile,
    source: str,
) -> list[str]:
    prefix = f"Git baseline ({source})"
    issues: list[str] = []

    for field, label in (
        ("encoding", "encoding"),
        ("bom", "BOM"),
        ("newline", "newline profile"),
        ("trailing_newline", "trailing newline"),
    ):
        before_value = getattr(before, field)
        after_value = getattr(after, field)
        if before_value != after_value:
            issues.append(f"{prefix} {label} changed: {before_value} -> {after_value}")

    if (
        before.newline == after.newline == "mixed"
        and before.dominant_newline != after.dominant_newline
    ):
        issues.append(
            f"{prefix} dominant newline changed: "
            f"{before.dominant_newline} -> {after.dominant_newline}"
        )

    if before.text_like != after.text_like:
        before_kind = "text" if before.text_like else "binary/control"
        after_kind = "text" if after.text_like else "binary/control"
        issues.append(f"{prefix} content classification changed: {before_kind} -> {after_kind}")

    return issues


def resolve_config_rule(
    path: Path,
    config_path: Path | None = None,
) -> tuple[Config, Rule]:
    try:
        config = discover_config(path, explicit_path=config_path)
        rule = config.resolve_for(path)
    except PathOutsideRootError as error:
        raise UniEditError(str(error), code="path_outside_root") from error
    except ConfigError as error:
        raise UniEditError(str(error), code="invalid_config") from error
    return config, rule


def detect_encoding(raw: bytes, forced_encoding: str) -> EncodingDetection:
    normalized_forced = normalize_encoding_name(forced_encoding)
    if normalized_forced != "auto":
        encoding, bom = detect_forced_encoding(raw, normalized_forced)
        return EncodingDetection(
            encoding=encoding,
            bom=bom,
            source="config",
            candidates=[encoding],
            confidence="certain",
            requires_rule=False,
            evidence={
                "method": "configured",
                "configured_encoding": normalized_forced,
            },
        )

    bom_encoding = detect_bom(raw)
    if bom_encoding:
        return EncodingDetection(
            encoding=bom_encoding,
            bom=bom_encoding,
            source="bom",
            candidates=[bom_encoding],
            confidence="certain",
            requires_rule=False,
            evidence={
                "method": "bom",
                "signature": BOM_BYTES[bom_encoding].hex(),
            },
        )

    utf16_detection = detect_utf16_without_bom(raw)
    if utf16_detection:
        return utf16_detection

    if is_ascii(raw):
        compatible_encodings = ["ascii", "utf-8", "gbk"]
        return EncodingDetection(
            encoding="ascii",
            bom="none",
            source="ascii",
            candidates=compatible_encodings,
            confidence="compatible",
            requires_rule=False,
            evidence={
                "method": "ascii-compatible",
                "ascii_only": True,
                "compatible_encodings": compatible_encodings,
            },
        )

    candidates: list[str] = []
    if can_decode(raw, "utf-8"):
        candidates.append("utf-8")
    if can_decode(raw, "gbk"):
        candidates.append("gbk")

    selected = "utf-8" if "utf-8" in candidates else "gbk" if "gbk" in candidates else None
    if selected:
        ambiguous = len(candidates) > 1
        return EncodingDetection(
            encoding=selected,
            bom="none",
            source=selected,
            candidates=candidates,
            confidence="ambiguous" if ambiguous else "certain",
            requires_rule=ambiguous,
            evidence={
                "method": "decode-candidates",
                "valid_decoders": candidates,
                "selected": selected,
            },
        )

    raise UniEditError("unable to detect a supported text encoding", code="encoding_detection_failed")


def detect_forced_encoding(raw: bytes, normalized: str) -> tuple[str, str]:
    if normalized == "utf-8-sig":
        bom = "utf-8" if raw.startswith(BOM_BYTES["utf-8"]) else "none"
        return "utf-8", bom
    if normalized not in SUPPORTED_ENCODINGS:
        raise UniEditError(f"unsupported configured encoding: {normalized}", code="unsupported_encoding")

    bom = "none"
    if normalized in {"utf-16-le", "utf-16-be"}:
        prefix = BOM_BYTES[normalized]
        if raw.startswith(prefix):
            bom = normalized
    elif normalized == "utf-8" and raw.startswith(BOM_BYTES["utf-8"]):
        bom = "utf-8"
    return normalized, bom


def normalize_encoding_name(value: str) -> str:
    normalized = value.strip().lower().replace("_", "-")
    aliases = {
        "utf8": "utf-8",
        "utf8-sig": "utf-8-sig",
        "utf-8-bom": "utf-8-sig",
        "utf16-le": "utf-16-le",
        "utf16-be": "utf-16-be",
        "cp936": "gbk",
    }
    normalized = aliases.get(normalized, normalized)
    if normalized not in SUPPORTED_CONFIG_ENCODINGS:
        raise UniEditError(f"unsupported configured encoding: {value}", code="unsupported_encoding")
    return normalized


def detect_bom(raw: bytes) -> str | None:
    if raw.startswith(BOM_BYTES["utf-8"]):
        return "utf-8"
    if raw.startswith(BOM_BYTES["utf-16-le"]):
        return "utf-16-le"
    if raw.startswith(BOM_BYTES["utf-16-be"]):
        return "utf-16-be"
    return None


def detect_utf16_without_bom(raw: bytes) -> EncodingDetection | None:
    if len(raw) < 4 or len(raw) % 2 != 0:
        return None

    even_nuls = sum(1 for index in range(0, len(raw), 2) if raw[index] == 0)
    odd_nuls = sum(1 for index in range(1, len(raw), 2) if raw[index] == 0)
    pairs = len(raw) // 2
    even_ratio = even_nuls / pairs
    odd_ratio = odd_nuls / pairs
    le_valid = can_decode(raw, "utf-16-le")
    be_valid = can_decode(raw, "utf-16-be")

    selected: str | None = None
    if odd_ratio >= 0.3 and even_ratio <= 0.1 and le_valid:
        selected = "utf-16-le"
    elif even_ratio >= 0.3 and odd_ratio <= 0.1 and be_valid:
        selected = "utf-16-be"
    if selected is None:
        return None

    return EncodingDetection(
        encoding=selected,
        bom="none",
        source="utf16-heuristic",
        candidates=[selected],
        confidence="probable",
        requires_rule=True,
        evidence={
            "method": "utf16-nul-pattern",
            "byte_length": len(raw),
            "code_units": pairs,
            "even_nul_count": even_nuls,
            "odd_nul_count": odd_nuls,
            "even_nul_ratio": round(even_ratio, 6),
            "odd_nul_ratio": round(odd_ratio, 6),
            "strong_lane_min": 0.3,
            "weak_lane_max": 0.1,
            "decode_valid": {
                "utf-16-le": le_valid,
                "utf-16-be": be_valid,
            },
            "selected": selected,
        },
    )


def decode_text(raw: bytes, encoding: str, bom: str) -> str:
    prefix = BOM_BYTES[bom]
    body = raw[len(prefix):] if prefix and raw.startswith(prefix) else raw
    try:
        return body.decode(encoding)
    except UnicodeDecodeError as error:
        raise UniEditError(f"cannot decode file as {encoding}: {error}", code="decode_failed") from error


def encode_text(text: str, encoding: str, bom: str) -> bytes:
    return BOM_BYTES[bom] + encode_text_fragment(text, encoding)


def encode_text_fragment(text: str, encoding: str) -> bytes:
    try:
        return text.encode(encoding)
    except UnicodeEncodeError as error:
        raise UniEditError(f"cannot encode text as {encoding}: {error}", code="encode_failed") from error


def analyze_newlines(text: str) -> tuple[str, str, bool, dict[str, int]]:
    crlf_count = text.count("\r\n")
    remainder = text.replace("\r\n", "")
    lf_count = remainder.count("\n")
    cr_count = remainder.count("\r")
    counts = {"crlf": crlf_count, "lf": lf_count, "cr": cr_count}
    active = [style for style, count in counts.items() if count > 0]

    if not active:
        return "none", "none", False, counts
    if len(active) == 1:
        style = active[0]
        return style, style, False, counts

    dominant = max(("crlf", "lf", "cr"), key=lambda item: counts[item])
    return "mixed", dominant, True, counts


def apply_structured_edit(
    haystack: str,
    edit: dict[str, object],
    *,
    index: int,
    target_newline: str,
    encoding: str,
    bom: str,
) -> tuple[str, int, str]:
    edit_type_value = edit.get("type", "replace")
    if not isinstance(edit_type_value, str) or not edit_type_value.strip():
        raise UniEditError(f"edit #{index} type must be a non-empty string", code="invalid_spec")
    edit_type = edit_type_value.strip()
    occurrence = _optional_occurrence(edit, index)

    if edit_type == "replace":
        old_text = _require_string_any(edit, ("old", "target", "anchor"), index)
        new_text = _require_string_any(edit, ("new", "replacement", "text"), index)
        return apply_replace(haystack, old_text, new_text, target_newline, occurrence)

    if edit_type in {"insert_before", "insert_after"}:
        anchor_text = _require_string_any(edit, ("anchor", "target", "old"), index)
        insert_text = _require_string_any(edit, ("text", "new", "insert"), index)
        return apply_insert(
            haystack,
            anchor_text,
            insert_text,
            before=edit_type == "insert_before",
            target_newline=target_newline,
            occurrence=occurrence,
        )

    if edit_type == "replace_span":
        start = _require_int_any(edit, ("start", "start_char", "start_offset"), index)
        end = _require_int_any(edit, ("end", "end_char", "end_offset"), index)
        new_text = _require_string_any(edit, ("new", "replacement", "text"), index)
        expected_old = _optional_string_any(edit, ("old", "expected_old"), index)
        return apply_replace_span(
            haystack,
            start=start,
            end=end,
            new_text=new_text,
            expected_old=expected_old,
            target_newline=target_newline,
        )

    if edit_type in {"replace_bytes", "replace_byte_span"}:
        start = _require_int_any(edit, ("start_byte", "byte_start", "start"), index)
        end = _require_int_any(edit, ("end_byte", "byte_end", "end"), index)
        new_text = _require_string_any(edit, ("new", "replacement", "text"), index)
        expected_old = _optional_string_any(edit, ("old", "expected_old"), index)
        expected_old_hex = _optional_string_any(edit, ("old_hex", "expected_old_hex"), index)
        return apply_replace_bytes(
            haystack,
            start=start,
            end=end,
            new_text=new_text,
            expected_old=expected_old,
            expected_old_hex=expected_old_hex,
            target_newline=target_newline,
            encoding=encoding,
            bom=bom,
        )

    raise UniEditError(f"unsupported edit type: {edit_type}", code="unsupported_edit")


def apply_replace(
    haystack: str,
    old_text: str,
    new_text: str,
    target_newline: str,
    occurrence: int | None,
) -> tuple[str, int, str]:
    matches, active_old = find_matching_text(haystack, old_text, target_newline, "old text")
    occurrence = resolve_occurrence(matches, occurrence)
    position = matches[occurrence - 1]
    normalized_new = normalize_newlines(new_text, target_newline)
    updated = haystack[:position] + normalized_new + haystack[position + len(active_old):]
    return updated, len(matches), active_old


def apply_insert(
    haystack: str,
    anchor_text: str,
    insert_text: str,
    *,
    before: bool,
    target_newline: str,
    occurrence: int | None,
) -> tuple[str, int, str]:
    matches, active_anchor = find_matching_text(haystack, anchor_text, target_newline, "anchor text")
    occurrence = resolve_occurrence(matches, occurrence)
    anchor_position = matches[occurrence - 1]
    position = anchor_position if before else anchor_position + len(active_anchor)
    normalized_insert = normalize_newlines(insert_text, target_newline)
    updated = haystack[:position] + normalized_insert + haystack[position:]
    return updated, len(matches), active_anchor


def apply_replace_span(
    haystack: str,
    *,
    start: int,
    end: int,
    new_text: str,
    expected_old: str | None,
    target_newline: str,
) -> tuple[str, int, str]:
    validate_span(start, end, len(haystack), "character")
    actual_old = haystack[start:end]
    if expected_old is not None:
        normalized_expected = normalize_newlines(expected_old, target_newline)
        if actual_old not in {expected_old, normalized_expected}:
            raise UniEditError("replace_span expected old text did not match", code="span_mismatch")
    normalized_new = normalize_newlines(new_text, target_newline)
    updated = haystack[:start] + normalized_new + haystack[end:]
    return updated, 1, actual_old


def apply_replace_bytes(
    haystack: str,
    *,
    start: int,
    end: int,
    new_text: str,
    expected_old: str | None,
    expected_old_hex: str | None,
    target_newline: str,
    encoding: str,
    bom: str,
) -> tuple[str, int, str]:
    current_raw = encode_text(haystack, encoding, bom)
    validate_span(start, end, len(current_raw), "byte")
    actual_old = current_raw[start:end]

    if expected_old is not None:
        expected_text_bytes = encode_text_fragment(normalize_newlines(expected_old, target_newline), encoding)
        if actual_old != expected_text_bytes:
            raise UniEditError("replace_bytes expected old text did not match", code="span_mismatch")
    if expected_old_hex is not None:
        try:
            expected_bytes = bytes.fromhex(expected_old_hex)
        except ValueError as error:
            raise UniEditError("replace_bytes expected hex is invalid", code="invalid_spec") from error
        if actual_old != expected_bytes:
            raise UniEditError("replace_bytes expected old bytes did not match", code="span_mismatch")

    replacement_bytes = encode_text_fragment(normalize_newlines(new_text, target_newline), encoding)
    updated_raw = current_raw[:start] + replacement_bytes + current_raw[end:]
    updated_text = decode_text(updated_raw, encoding, bom)
    return updated_text, 1, actual_old.hex()


def find_matching_text(
    haystack: str,
    text: str,
    target_newline: str,
    label: str,
) -> tuple[list[int], str]:
    if not text:
        raise UniEditError(f"{label} must not be empty", code="invalid_edit")

    exact_matches = find_occurrences(haystack, text)
    if exact_matches:
        return exact_matches, text

    normalized_text = normalize_newlines(text, target_newline)
    matches = find_occurrences(haystack, normalized_text)
    if matches:
        return matches, normalized_text

    raise UniEditError("target text not found", code="target_not_found")


def resolve_occurrence(matches: list[int], occurrence: int | None) -> int:
    if occurrence is None:
        if len(matches) != 1:
            raise UniEditError(
                f"target text matched {len(matches)} times; specify occurrence",
                code="ambiguous_match",
            )
        return 1

    if occurrence < 1 or occurrence > len(matches):
        raise UniEditError(
            f"occurrence {occurrence} out of range; only {len(matches)} matches found",
            code="occurrence_out_of_range",
        )
    return occurrence


def find_occurrences(haystack: str, needle: str) -> list[int]:
    positions: list[int] = []
    start = 0
    while True:
        index = haystack.find(needle, start)
        if index == -1:
            return positions
        positions.append(index)
        start = index + len(needle)


def normalize_newlines(text: str, newline_style: str) -> str:
    canonical = text.replace("\r\n", "\n").replace("\r", "\n")
    target = NEWLINE_CHARS[newline_style]
    if target == "\n":
        return canonical
    return canonical.replace("\n", target)


def resolve_write_newline(rule_newline: str, dominant_newline: str) -> str:
    _, newline_style = parse_newline_policy(rule_newline, dominant_newline)
    return newline_style


def parse_newline_policy(rule_newline: str, dominant_newline: str) -> tuple[str, str]:
    if rule_newline == "preserve":
        if dominant_newline == "none":
            return "preserve", "lf"
        return "preserve", validate_newline(dominant_newline)

    normalized = rule_newline.strip().lower().replace("_", "-")
    aliases = {
        "lf": "require-lf",
        "crlf": "require-crlf",
        "cr": "require-cr",
        "windows": "require-crlf",
        "unix": "require-lf",
        "mac": "require-cr",
        "fix-lf": "migrate-lf",
        "fix-crlf": "migrate-crlf",
        "fix-cr": "migrate-cr",
    }
    normalized = aliases.get(normalized, normalized)
    for mode in ("require", "migrate"):
        prefix = f"{mode}-"
        if normalized.startswith(prefix):
            return mode, validate_newline(normalized[len(prefix) :])
    raise UniEditError(
        f"unsupported newline policy: {rule_newline}",
        code="invalid_config",
    )


def apply_newline_write_policy(rule_newline: str, text: str) -> str:
    mode, newline_style = parse_newline_policy(rule_newline, "none")
    if mode == "migrate":
        return normalize_newlines(text, newline_style)
    return text


def resolve_write_bom(rule_encoding: str, current_bom: str) -> str:
    normalized = normalize_encoding_name(rule_encoding)
    if normalized == "utf-8-sig":
        return "utf-8"
    return current_bom


def resolve_create_encoding(rule_encoding: str, requested_encoding: str | None) -> str:
    effective_rule = normalize_encoding_name(rule_encoding)
    requested = (
        normalize_encoding_name(requested_encoding)
        if requested_encoding is not None
        else None
    )
    if requested == "auto":
        raise UniEditError("create --encoding cannot be auto", code="invalid_arguments")
    if effective_rule != "auto":
        if requested is not None and requested != effective_rule:
            raise UniEditError(
                f"create encoding {requested} conflicts with configured {effective_rule}",
                code="policy_conflict",
            )
        return effective_rule
    return requested or "utf-8"


def resolve_create_newline(rule_newline: str, requested_newline: str | None) -> str | None:
    requested = (
        validate_newline(requested_newline)
        if requested_newline is not None
        else None
    )
    if rule_newline == "preserve":
        return requested
    _, configured = parse_newline_policy(rule_newline, "none")
    if requested is not None and requested != configured:
        raise UniEditError(
            f"create newline {requested} conflicts with configured {configured}",
            code="policy_conflict",
        )
    return configured


def create_encoding_parts(encoding: str) -> tuple[str, str]:
    if encoding == "utf-8-sig":
        return "utf-8", "utf-8"
    return encoding, "none"


def validate_newline(newline_style: str) -> str:
    if newline_style not in {"lf", "crlf", "cr"}:
        raise UniEditError(f"unsupported newline style: {newline_style}", code="invalid_config")
    return newline_style


def validate_span(start: int, end: int, limit: int, label: str) -> None:
    if start < 0 or end < start or end > limit:
        raise UniEditError(
            f"invalid {label} span {start}:{end}; valid range is 0:{limit}",
            code="span_out_of_range",
        )


def encoding_rule_issues(rule_encoding: str, profile: FileProfile) -> list[str]:
    expected = normalize_encoding_name(rule_encoding)
    if expected == "auto":
        return []
    if expected == "utf-8-sig":
        issues: list[str] = []
        if profile.encoding not in {"ascii", "utf-8"}:
            issues.append(f"expected encoding utf-8-sig, got {profile.encoding}")
        if profile.bom != "utf-8":
            issues.append(f"expected BOM utf-8, got {profile.bom}")
        return issues
    if expected == "utf-8" and profile.encoding in {"ascii", "utf-8"}:
        return []
    if expected == "gbk" and profile.encoding in {"ascii", "gbk"}:
        return []
    if profile.encoding != expected:
        return [f"expected encoding {expected}, got {profile.encoding}"]
    return []


def encoding_rule_required_message(
    profile: FileProfile,
    *,
    before_writing: bool = False,
) -> str:
    suffix = " before writing" if before_writing else ""
    if profile.ambiguous_encoding:
        candidates = ", ".join(profile.encoding_candidates)
        return f"ambiguous encoding candidates ({candidates}); add a config rule{suffix}"
    return (
        f"uncertain encoding detection ({profile.encoding} via {profile.encoding_source}, "
        f"confidence {profile.encoding_confidence}); add a config rule{suffix}"
    )


def ensure_semantic_text_safe(loaded: LoadedFile) -> None:
    if not loaded.profile.text_like or has_unsafe_control_characters(loaded.text):
        raise UniEditError(
            "refusing decoded text operation on binary or unsafe control content",
            code="unsafe_content",
        )
    if loaded.profile.encoding_requires_rule and loaded.rule.encoding == "auto":
        code = "ambiguous_encoding" if loaded.profile.ambiguous_encoding else "uncertain_encoding"
        raise UniEditError(
            encoding_rule_required_message(loaded.profile, before_writing=True),
            code=code,
        )


def ensure_write_safe(loaded: LoadedFile) -> None:
    ensure_semantic_text_safe(loaded)
    ensure_supported_metadata(loaded.path, loaded.stat_result)


def parse_line_range(spec: str) -> tuple[int, int]:
    value = spec.strip()
    if not value:
        raise UniEditError("line range cannot be empty", code="invalid_arguments")
    if "-" in value:
        start_text, end_text = value.split("-", 1)
        try:
            line_start = int(start_text.strip())
            line_end = int(end_text.strip())
        except ValueError as error:
            raise UniEditError(f"invalid line range: {spec}", code="invalid_arguments") from error
    else:
        try:
            line_start = int(value)
        except ValueError as error:
            raise UniEditError(f"invalid line range: {spec}", code="invalid_arguments") from error
        line_end = line_start
    if line_start < 1 or line_end < line_start:
        raise UniEditError(f"invalid line range: {spec}", code="invalid_arguments")
    return line_start, line_end


def slice_line_range(text: str, line_start: int, line_end: int) -> str:
    lines = split_text_lines(text)
    if line_start > len(lines):
        return ""
    end = min(line_end, len(lines))
    return "".join(lines[line_start - 1 : end])


def slice_line_range_entries(
    text: str, line_start: int, line_end: int
) -> tuple[str, list[dict[str, object]]]:
    lines = split_text_lines(text)
    if line_start > len(lines):
        return "", []
    end = min(line_end, len(lines))
    sliced = lines[line_start - 1 : end]
    entries: list[dict[str, object]] = []
    for line_no, line in enumerate(sliced, start=line_start):
        entries.append({"number": line_no, "text": line})
    return "".join(sliced), entries


def validate_read_selection(
    *,
    line_start: int | None,
    line_end: int | None,
    find_literal: str | None,
    context_lines: int | None,
    occurrence: int | None,
) -> None:
    has_line_range = line_start is not None or line_end is not None
    if find_literal is None:
        if context_lines is not None or occurrence is not None:
            raise UniEditError(
                "--context and --occurrence require --find",
                code="invalid_arguments",
            )
        return
    if has_line_range:
        raise UniEditError("--find cannot be combined with --lines", code="invalid_arguments")
    if not find_literal:
        raise UniEditError("--find must not be empty", code="invalid_arguments")
    if "\x00" in find_literal:
        raise UniEditError("--find must not contain NUL", code="invalid_arguments")
    try:
        literal_bytes = find_literal.encode("utf-8")
    except UnicodeEncodeError as error:
        raise UniEditError(
            "--find must be valid Unicode without surrogate code points",
            code="invalid_arguments",
        ) from error
    if len(literal_bytes) > MAX_FIND_LITERAL_BYTES:
        raise UniEditError(
            f"--find exceeds the {MAX_FIND_LITERAL_BYTES}-byte limit",
            code="invalid_arguments",
        )
    if context_lines is not None and (
        context_lines < 0 or context_lines > MAX_FIND_CONTEXT_LINES
    ):
        raise UniEditError(
            f"--context must be between 0 and {MAX_FIND_CONTEXT_LINES}",
            code="invalid_arguments",
        )
    if occurrence is not None and occurrence < 1:
        raise UniEditError("--occurrence must be positive", code="invalid_arguments")


def read_literal_context(
    loaded: LoadedFile,
    *,
    literal: str,
    context_lines: int,
    occurrence: int | None,
    max_bytes: int | None,
    max_tokens: int | None,
    result_meter: ReadResultMeter | None,
) -> dict[str, object]:
    validate_read_limits(max_bytes=max_bytes, max_tokens=max_tokens)
    text = loaded.text
    match_count = text.count(literal)
    error_details: dict[str, object] = {
        "revision": loaded.profile.sha256,
        "matches": match_count,
    }
    if match_count == 0:
        raise UniEditError(
            "literal was not found in the decoded file",
            code="target_not_found",
            details=error_details,
        )

    preview_positions = literal_match_positions(
        text,
        literal,
        limit=min(match_count, MAX_FIND_MATCH_LOCATIONS),
    )
    locations = compact_match_locations(text, preview_positions)
    if occurrence is None and match_count != 1:
        error_details["locations"] = locations
        if match_count > len(locations):
            error_details["locations_truncated"] = True
        raise UniEditError(
            f"literal matched {match_count} times; specify --occurrence",
            code="ambiguous_match",
            details=error_details,
        )

    selected_occurrence = 1 if occurrence is None else occurrence
    if selected_occurrence > match_count:
        error_details["locations"] = locations
        if match_count > len(locations):
            error_details["locations_truncated"] = True
        raise UniEditError(
            f"occurrence {selected_occurrence} out of range; "
            f"only {match_count} matches found",
            code="occurrence_out_of_range",
            details=error_details,
        )

    selected_position = nth_literal_match_position(
        text,
        literal,
        occurrence=selected_occurrence,
    )
    (
        spans,
        requested_start_line,
        selected,
        mandatory_start,
        mandatory_end,
    ) = literal_context_spans(
        text,
        position=selected_position,
        literal_length=len(literal),
        context_lines=context_lines,
        occurrence=selected_occurrence,
    )
    line_metrics = [
        utf8_span_counts(text, start=start, end=end)
        for start, end in spans
    ]
    requested_start = 0
    requested_end = len(spans) - 1
    if result_meter is not None:
        return envelope_bounded_literal_result(
            loaded,
            text=text,
            spans=spans,
            line_metrics=line_metrics,
            requested_start_line=requested_start_line,
            selected=selected,
            context_lines=context_lines,
            match_count=match_count,
            mandatory_start=mandatory_start,
            mandatory_end=mandatory_end,
            max_bytes=max_bytes,
            max_tokens=max_tokens,
            result_meter=result_meter,
        )

    returned_start, returned_end = fit_literal_context_window(
        line_metrics,
        mandatory_start=mandatory_start,
        mandatory_end=mandatory_end,
        requested_start=requested_start,
        requested_end=requested_end,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
        revision=loaded.profile.sha256,
        match_count=match_count,
        selected=selected,
    )
    limited_by = read_limit_names_from_counts(
        byte_count=sum(byte_count for byte_count, _ in line_metrics),
        char_count=sum(char_count for _, char_count in line_metrics),
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )
    return build_literal_context_result(
        loaded,
        text=text,
        spans=spans,
        line_metrics=line_metrics,
        requested_start_line=requested_start_line,
        selected=selected,
        context_lines=context_lines,
        match_count=match_count,
        returned_start=returned_start,
        returned_end=returned_end,
        limited_by=limited_by,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )


def envelope_bounded_literal_result(
    loaded: LoadedFile,
    *,
    text: str,
    spans: list[tuple[int, int]],
    line_metrics: list[tuple[int, int]],
    requested_start_line: int,
    selected: dict[str, int],
    context_lines: int,
    match_count: int,
    mandatory_start: int,
    mandatory_end: int,
    max_bytes: int | None,
    max_tokens: int | None,
    result_meter: ReadResultMeter,
) -> dict[str, object]:
    requested_start = 0
    requested_end = len(spans) - 1
    full = build_literal_context_result(
        loaded,
        text=text,
        spans=spans,
        line_metrics=line_metrics,
        requested_start_line=requested_start_line,
        selected=selected,
        context_lines=context_lines,
        match_count=match_count,
        returned_start=requested_start,
        returned_end=requested_end,
        limited_by=[],
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )
    full_output = result_meter(full)
    if read_result_fits(
        full_output,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    ):
        return full
    limited_by = read_result_limit_names(
        full_output,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )

    returned_start = mandatory_start
    returned_end = mandatory_end
    mandatory = build_literal_context_result(
        loaded,
        text=text,
        spans=spans,
        line_metrics=line_metrics,
        requested_start_line=requested_start_line,
        selected=selected,
        context_lines=context_lines,
        match_count=match_count,
        returned_start=returned_start,
        returned_end=returned_end,
        limited_by=limited_by,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )
    mandatory_output = result_meter(mandatory)
    if not read_result_fits(
        mandatory_output,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    ):
        mandatory_metrics = line_metrics[mandatory_start : mandatory_end + 1]
        raise UniEditError(
            "the complete matched line span plus compact metadata exceeds the read budget",
            code="read_budget_exceeded",
            details={
                "revision": loaded.profile.sha256,
                "matches": match_count,
                "selected": selected,
                "required": read_content_metrics_from_counts(
                    byte_count=sum(item[0] for item in mandatory_metrics),
                    char_count=sum(item[1] for item in mandatory_metrics),
                    line_count=len(mandatory_metrics),
                ),
                "required_output": {
                    "bytes": mandatory_output[0],
                    "estimated_tokens": mandatory_output[1],
                },
                "limits": {"max_bytes": max_bytes, "max_tokens": max_tokens},
                "limited_by": read_result_limit_names(
                    mandatory_output,
                    max_bytes=max_bytes,
                    max_tokens=max_tokens,
                ),
            },
        )

    before_open = True
    after_open = True
    max_distance = max(
        mandatory_start - requested_start,
        requested_end - mandatory_end,
    )
    for distance in range(1, max_distance + 1):
        before_index = mandatory_start - distance
        if before_open and before_index >= requested_start:
            candidate = build_literal_context_result(
                loaded,
                text=text,
                spans=spans,
                line_metrics=line_metrics,
                requested_start_line=requested_start_line,
                selected=selected,
                context_lines=context_lines,
                match_count=match_count,
                returned_start=before_index,
                returned_end=returned_end,
                limited_by=limited_by,
                max_bytes=max_bytes,
                max_tokens=max_tokens,
            )
            if read_result_fits(
                result_meter(candidate),
                max_bytes=max_bytes,
                max_tokens=max_tokens,
            ):
                returned_start = before_index
            else:
                before_open = False

        after_index = mandatory_end + distance
        if after_open and after_index <= requested_end:
            candidate = build_literal_context_result(
                loaded,
                text=text,
                spans=spans,
                line_metrics=line_metrics,
                requested_start_line=requested_start_line,
                selected=selected,
                context_lines=context_lines,
                match_count=match_count,
                returned_start=returned_start,
                returned_end=after_index,
                limited_by=limited_by,
                max_bytes=max_bytes,
                max_tokens=max_tokens,
            )
            if read_result_fits(
                result_meter(candidate),
                max_bytes=max_bytes,
                max_tokens=max_tokens,
            ):
                returned_end = after_index
            else:
                after_open = False

    return build_literal_context_result(
        loaded,
        text=text,
        spans=spans,
        line_metrics=line_metrics,
        requested_start_line=requested_start_line,
        selected=selected,
        context_lines=context_lines,
        match_count=match_count,
        returned_start=returned_start,
        returned_end=returned_end,
        limited_by=limited_by,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )


def build_literal_context_result(
    loaded: LoadedFile,
    *,
    text: str,
    spans: list[tuple[int, int]],
    line_metrics: list[tuple[int, int]],
    requested_start_line: int,
    selected: dict[str, int],
    context_lines: int,
    match_count: int,
    returned_start: int,
    returned_end: int,
    limited_by: list[str],
    max_bytes: int | None,
    max_tokens: int | None,
) -> dict[str, object]:
    requested_start = 0
    requested_end = len(spans) - 1
    returned_spans = spans[returned_start : returned_end + 1]
    returned_lines = [text[start:end] for start, end in returned_spans]
    returned_text = "".join(returned_lines)
    returned_start_line = requested_start_line + returned_start
    returned_end_line = requested_start_line + returned_end
    data = loaded.profile.to_dict()
    data["text"] = returned_text
    data["lines"] = [
        {"number": line_number, "text": line}
        for line_number, line in enumerate(returned_lines, start=returned_start_line)
    ]
    data["matches"] = match_count
    data["selected"] = selected
    mandatory_start = selected["line"] - requested_start_line
    mandatory_end = selected["end_line"] - requested_start_line
    data["context"] = {
        "requested": context_lines,
        "before": mandatory_start - returned_start,
        "after": returned_end - mandatory_end,
    }
    if returned_start != requested_start or returned_end != requested_end:
        requested_bytes = sum(byte_count for byte_count, _ in line_metrics)
        requested_chars = sum(char_count for _, char_count in line_metrics)
        returned_metrics = line_metrics[returned_start : returned_end + 1]
        returned_bytes = sum(byte_count for byte_count, _ in returned_metrics)
        returned_chars = sum(char_count for _, char_count in returned_metrics)
        data["truncated"] = True
        data["read_limit"] = {
            "limits": {"max_bytes": max_bytes, "max_tokens": max_tokens},
            "limited_by": limited_by,
            "returned": read_content_metrics_from_counts(
                byte_count=returned_bytes,
                char_count=returned_chars,
                line_count=len(returned_spans),
            ),
            "total": read_content_metrics_from_counts(
                byte_count=requested_bytes,
                char_count=requested_chars,
                line_count=len(spans),
            ),
            "window": {
                "requested": {
                    "start": requested_start_line,
                    "end": requested_start_line + requested_end,
                },
                "returned": {
                    "start": returned_start_line,
                    "end": returned_end_line,
                },
            },
        }
    return data


def literal_context_spans(
    text: str,
    *,
    position: int,
    literal_length: int,
    context_lines: int,
    occurrence: int,
) -> tuple[list[tuple[int, int]], int, dict[str, int], int, int]:
    """Collect only the matched logical line spans and bounded context."""
    end_position = position + literal_length - 1
    before: deque[tuple[int, int, int]] = deque(maxlen=context_lines)
    window_spans: list[tuple[int, int]] = []
    requested_start_line = 0
    selected: dict[str, int] | None = None
    mandatory_end_line = 0
    after_count = 0

    for line_number, (line_start, line_end) in enumerate(
        iter_text_line_spans(text),
        start=1,
    ):
        if selected is None:
            if not (line_start <= position < line_end):
                before.append((line_number, line_start, line_end))
                continue
            previous = list(before)
            requested_start_line = previous[0][0] if previous else line_number
            window_spans.extend((start, end) for _, start, end in previous)
            selected = {
                "occurrence": occurrence,
                "line": line_number,
                "column": position - line_start + 1,
            }

        window_spans.append((line_start, line_end))
        if mandatory_end_line == 0 and end_position < line_end:
            mandatory_end_line = line_number
            selected["end_line"] = line_number
            selected["end_column"] = end_position - line_start + 1
            if context_lines == 0:
                break
        elif mandatory_end_line:
            after_count += 1
            if after_count == context_lines:
                break

    if selected is None or mandatory_end_line == 0:
        raise AssertionError("validated literal span could not be located")

    mandatory_start = selected["line"] - requested_start_line
    mandatory_end = mandatory_end_line - requested_start_line
    return window_spans, requested_start_line, selected, mandatory_start, mandatory_end


def literal_match_positions(text: str, literal: str, *, limit: int) -> list[int]:
    positions: list[int] = []
    start = 0
    while len(positions) < limit:
        position = text.find(literal, start)
        if position < 0:
            break
        positions.append(position)
        start = position + len(literal)
    return positions


def compact_match_locations(
    text: str,
    positions: list[int],
) -> list[dict[str, int]]:
    locations: list[dict[str, int]] = []
    scan_index = 0
    line_number = 1
    line_start = 0
    for occurrence, position in enumerate(positions, start=1):
        while scan_index < position:
            char = text[scan_index]
            if char not in {"\r", "\n"}:
                scan_index += 1
                continue
            if (
                char == "\r"
                and scan_index + 1 < len(text)
                and text[scan_index + 1] == "\n"
            ):
                next_line_start = scan_index + 2
            else:
                next_line_start = scan_index + 1
            if next_line_start > position:
                scan_index = position
                break
            line_number += 1
            line_start = next_line_start
            scan_index = next_line_start
        locations.append(
            {
                "occurrence": occurrence,
                "line": line_number,
                "column": position - line_start + 1,
            }
        )
    return locations


def nth_literal_match_position(text: str, literal: str, *, occurrence: int) -> int:
    start = 0
    position = -1
    for _ in range(occurrence):
        position = text.find(literal, start)
        if position < 0:
            raise AssertionError("validated literal occurrence disappeared")
        start = position + len(literal)
    return position


def utf8_span_counts(text: str, *, start: int, end: int) -> tuple[int, int]:
    """Count one text span with bounded temporary UTF-8 allocations."""
    byte_count = 0
    for chunk_start in range(start, end, 64 * 1024):
        chunk_end = min(chunk_start + 64 * 1024, end)
        byte_count += len(text[chunk_start:chunk_end].encode("utf-8"))
    return byte_count, end - start


def fit_literal_context_window(
    line_metrics: list[tuple[int, int]],
    *,
    mandatory_start: int,
    mandatory_end: int,
    requested_start: int,
    requested_end: int,
    max_bytes: int | None,
    max_tokens: int | None,
    revision: str,
    match_count: int,
    selected: dict[str, int],
) -> tuple[int, int]:
    mandatory_metrics = line_metrics[mandatory_start : mandatory_end + 1]
    mandatory_bytes = sum(byte_count for byte_count, _ in mandatory_metrics)
    mandatory_chars = sum(char_count for _, char_count in mandatory_metrics)
    mandatory_limits = read_limit_names_from_counts(
        byte_count=mandatory_bytes,
        char_count=mandatory_chars,
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )
    if mandatory_limits:
        raise UniEditError(
            "the complete matched line span exceeds the read budget",
            code="read_budget_exceeded",
            details={
                "revision": revision,
                "matches": match_count,
                "selected": selected,
                "required": read_content_metrics_from_counts(
                    byte_count=mandatory_bytes,
                    char_count=mandatory_chars,
                    line_count=len(mandatory_metrics),
                ),
                "limits": {"max_bytes": max_bytes, "max_tokens": max_tokens},
                "limited_by": mandatory_limits,
            },
        )

    returned_start = mandatory_start
    returned_end = mandatory_end
    returned_bytes = mandatory_bytes
    returned_chars = mandatory_chars
    before_open = True
    after_open = True
    max_distance = max(
        mandatory_start - requested_start,
        requested_end - mandatory_end,
    )
    for distance in range(1, max_distance + 1):
        before_index = mandatory_start - distance
        if before_open and before_index >= requested_start:
            before_bytes, before_chars = line_metrics[before_index]
            candidate_bytes = returned_bytes + before_bytes
            candidate_chars = returned_chars + before_chars
            if read_limit_names_from_counts(
                byte_count=candidate_bytes,
                char_count=candidate_chars,
                max_bytes=max_bytes,
                max_tokens=max_tokens,
            ):
                before_open = False
            else:
                returned_start = before_index
                returned_bytes = candidate_bytes
                returned_chars = candidate_chars

        after_index = mandatory_end + distance
        if after_open and after_index <= requested_end:
            after_bytes, after_chars = line_metrics[after_index]
            candidate_bytes = returned_bytes + after_bytes
            candidate_chars = returned_chars + after_chars
            if read_limit_names_from_counts(
                byte_count=candidate_bytes,
                char_count=candidate_chars,
                max_bytes=max_bytes,
                max_tokens=max_tokens,
            ):
                after_open = False
            else:
                returned_end = after_index
                returned_bytes = candidate_bytes
                returned_chars = candidate_chars
    return returned_start, returned_end


def estimate_read_tokens(text: str) -> int:
    utf8_bytes = len(text.encode("utf-8"))
    return estimate_read_tokens_from_counts(
        byte_count=utf8_bytes,
        char_count=len(text),
    )


def estimate_read_tokens_from_counts(*, byte_count: int, char_count: int) -> int:
    # ADR-0035: deterministic blend that stays ~bytes/4 for ASCII-dominant
    # text and ~one token per code point for multi-byte scripts, using only
    # the existing (byte_count, char_count) pair so continuation budgeting
    # and the exact-envelope meter are unchanged.
    return max(1, (3 * byte_count - char_count + 7) // 8) if byte_count else 0


def validate_read_limits(*, max_bytes: int | None, max_tokens: int | None) -> None:
    if max_bytes is not None and (
        max_bytes < 1 or max_bytes > MAX_READ_INTEGER
    ):
        raise UniEditError(
            f"--max-bytes must be a positive integer no greater than {MAX_READ_INTEGER}",
            code="invalid_arguments",
        )
    if max_tokens is not None and (
        max_tokens < 1 or max_tokens > MAX_READ_INTEGER
    ):
        raise UniEditError(
            f"--max-tokens must be a positive integer no greater than {MAX_READ_INTEGER}",
            code="invalid_arguments",
        )


def read_limit_names(
    text: str,
    *,
    max_bytes: int | None,
    max_tokens: int | None,
) -> list[str]:
    return read_limit_names_from_counts(
        byte_count=len(text.encode("utf-8")),
        char_count=len(text),
        max_bytes=max_bytes,
        max_tokens=max_tokens,
    )


def read_limit_names_from_counts(
    *,
    byte_count: int,
    char_count: int,
    max_bytes: int | None,
    max_tokens: int | None,
) -> list[str]:
    limited_by: list[str] = []
    if max_bytes is not None and byte_count > max_bytes:
        limited_by.append("max_bytes")
    estimated_tokens = estimate_read_tokens_from_counts(
        byte_count=byte_count,
        char_count=char_count,
    )
    if max_tokens is not None and estimated_tokens > max_tokens:
        limited_by.append("max_tokens")
    return limited_by


def read_content_metrics(text: str, line_count: int) -> dict[str, int]:
    return read_content_metrics_from_counts(
        byte_count=len(text.encode("utf-8")),
        char_count=len(text),
        line_count=line_count,
    )


def read_content_metrics_from_counts(
    *,
    byte_count: int,
    char_count: int,
    line_count: int,
) -> dict[str, int]:
    return {
        "bytes": byte_count,
        "estimated_tokens": estimate_read_tokens_from_counts(
            byte_count=byte_count,
            char_count=char_count,
        ),
        "lines": line_count,
    }


def limit_read_text(
    text: str,
    *,
    first_line: int,
    max_bytes: int | None,
    max_tokens: int | None,
) -> tuple[str, int, dict[str, object] | None]:
    validate_read_limits(max_bytes=max_bytes, max_tokens=max_tokens)

    lines = split_text_lines(text)
    if max_bytes is None and max_tokens is None:
        return text, len(lines), None

    selected_bytes = len(text.encode("utf-8"))
    selected_tokens = estimate_read_tokens(text)
    limited_by: list[str] = []
    if max_bytes is not None and selected_bytes > max_bytes:
        limited_by.append("max_bytes")
    if max_tokens is not None and selected_tokens > max_tokens:
        limited_by.append("max_tokens")
    if not limited_by:
        return text, len(lines), None

    returned: list[str] = []
    returned_bytes = 0
    returned_chars = 0
    for line in lines:
        line_bytes = len(line.encode("utf-8"))
        candidate_bytes = returned_bytes + line_bytes
        candidate_chars = returned_chars + len(line)
        candidate_tokens = estimate_read_tokens_from_counts(
            byte_count=candidate_bytes,
            char_count=candidate_chars,
        )
        if max_bytes is not None and candidate_bytes > max_bytes:
            break
        if max_tokens is not None and candidate_tokens > max_tokens:
            break
        returned.append(line)
        returned_bytes = candidate_bytes
        returned_chars = candidate_chars

    returned_text = "".join(returned)
    returned_tokens = estimate_read_tokens_from_counts(
        byte_count=returned_bytes,
        char_count=returned_chars,
    )
    returned_line_count = len(returned)
    return (
        returned_text,
        returned_line_count,
        {
            "limits": {
                "max_bytes": max_bytes,
                "max_tokens": max_tokens,
            },
            "limited_by": limited_by,
            "returned": {
                "bytes": returned_bytes,
                "estimated_tokens": returned_tokens,
                "lines": returned_line_count,
            },
            "total": {
                "bytes": selected_bytes,
                "estimated_tokens": selected_tokens,
                "lines": len(lines),
            },
            "next_line": first_line + returned_line_count,
        },
    )


def format_numbered_lines(line_entries: list[dict[str, object]]) -> str:
    parts: list[str] = []
    for entry in line_entries:
        line_no = entry["number"]
        line = str(entry["text"])
        parts.append(f"{line_no}:{line.rstrip(chr(10) + chr(13))}\n")
    return "".join(parts)


def profile_field_value(profile: FileProfile, field: str) -> object:
    data = profile.to_dict()
    if field not in data:
        raise UniEditError(f"unknown inspect field: {field}", code="invalid_arguments")
    return data[field]


def enrich_write_result(
    result: dict[str, object],
    file_path: Path,
    config_path: Path | None = None,
) -> dict[str, object]:
    verification = verify_file(file_path, config_path=config_path)
    result["verified"] = {
        "ok": verification["ok"],
        "issues": verification["issues"],
    }
    return result


def check_expected_hash(
    loaded: LoadedFile,
    expect_hash: object,
    file_path: Path,
    *,
    require_hash: bool = False,
) -> None:
    if expect_hash is None:
        managed_requires_hash = loaded.config.config_path is not None and loaded.rule.managed
        if require_hash or managed_requires_hash:
            policy_note = (
                " by managed path policy; this requirement cannot be disabled"
                if managed_requires_hash
                else ""
            )
            raise UniEditError(
                f"expect_hash is required{policy_note} for {file_path}",
                code="hash_required",
            )
        return
    if not isinstance(expect_hash, str) or not expect_hash:
        raise UniEditError("expect_hash must be a non-empty string", code="invalid_arguments")
    if loaded.profile.sha256 != expect_hash:
        raise UniEditError(
            f"hash mismatch for {file_path}: expected {expect_hash}, got {loaded.profile.sha256}",
            code="hash_mismatch",
        )


def can_decode(raw: bytes, encoding: str) -> bool:
    try:
        raw.decode(encoding)
    except UnicodeDecodeError:
        return False
    return True


def is_ascii(raw: bytes) -> bool:
    try:
        raw.decode("ascii")
    except UnicodeDecodeError:
        return False
    return True


def looks_text_like(text: str) -> bool:
    if not text:
        return True
    allowed_controls = {"\t", "\n", "\r", "\f"}
    bad_count = 0
    for char in text:
        code_point = ord(char)
        if char in allowed_controls:
            continue
        if code_point < 32 or code_point == 127:
            bad_count += 1
    return bad_count == 0 or bad_count / len(text) <= 0.01


def has_unsafe_control_characters(text: str) -> bool:
    allowed_controls = {"\t", "\n", "\r", "\f"}
    return any(
        char not in allowed_controls and (ord(char) < 32 or ord(char) == 127)
        for char in text
    )


def prepare_candidate(loaded: LoadedFile, updated_text: str) -> tuple[bytes, LoadedFile]:
    write_bom = resolve_write_bom(loaded.rule.encoding, loaded.profile.bom)
    output_bytes = encode_text(updated_text, loaded.profile.encoding, write_bom)
    candidate = load_raw_file(
        loaded.path,
        output_bytes,
        loaded.config,
        loaded.rule,
    )
    issues = verification_issues(candidate)
    if candidate.text != updated_text:
        issues.insert(0, "candidate encode/decode changed text")
    if issues:
        raise UniEditError(
            "candidate verification failed: " + "; ".join(issues),
            code="candidate_verification_failed",
        )
    return output_bytes, candidate


def preview_candidate(
    loaded: LoadedFile,
    updated_text: str,
    *,
    match_count: int,
    max_diff_lines: int = DEFAULT_MAX_DIFF_LINES,
) -> dict[str, object]:
    output_bytes, candidate = prepare_candidate(loaded, updated_text)
    diff_result = decoded_diff(
        loaded.text,
        candidate.text,
        from_label=f"a/{display_path(loaded.path)}",
        to_label=f"b/{display_path(loaded.path)}",
        max_lines=max_diff_lines,
    )
    return {
        "ok": True,
        "preview": True,
        "changed": output_bytes != loaded.raw,
        "before_sha256": loaded.profile.sha256,
        "after_sha256": candidate.profile.sha256,
        "match_count": match_count,
        "before_profile": loaded.profile.to_dict(),
        "profile": candidate.profile.to_dict(),
        "profile_changes": profile_change_details(loaded.profile, candidate.profile),
        **diff_result,
    }


def decoded_diff(
    before_text: str,
    after_text: str,
    *,
    from_label: str,
    to_label: str,
    max_lines: int = DEFAULT_MAX_DIFF_LINES,
) -> dict[str, object]:
    if max_lines < 1:
        raise UniEditError("--max-diff-lines must be positive", code="invalid_arguments")

    before_lines = normalize_newlines(before_text, "lf").splitlines()
    after_lines = normalize_newlines(after_text, "lf").splitlines()
    all_lines = list(
        difflib.unified_diff(
            before_lines,
            after_lines,
            fromfile=from_label,
            tofile=to_label,
            lineterm="",
        )
    )
    shown_lines = all_lines[:max_lines]
    return {
        "semantic_changed": before_lines != after_lines,
        "diff": "\n".join(shown_lines),
        "diff_line_count": len(all_lines),
        "shown_diff_lines": len(shown_lines),
        "truncated": len(shown_lines) < len(all_lines),
    }


def profile_change_details(
    before: FileProfile,
    after: FileProfile,
) -> list[dict[str, object]]:
    changes: list[dict[str, object]] = []
    for field in (
        "encoding",
        "bom",
        "newline",
        "dominant_newline",
        "trailing_newline",
        "text_like",
    ):
        before_value = getattr(before, field)
        after_value = getattr(after, field)
        if before_value != after_value:
            changes.append(
                {
                    "field": field,
                    "before": before_value,
                    "after": after_value,
                }
            )
    return changes


def finalize_write(
    loaded: LoadedFile,
    updated_text: str,
    match_count: int,
    used_old: str,
) -> dict[str, object]:
    output_bytes, candidate = prepare_candidate(loaded, updated_text)
    changed = output_bytes != loaded.raw
    before_hash = loaded.profile.sha256

    if changed:
        write_atomic(
            loaded.path,
            output_bytes,
            expected_raw=loaded.raw,
            expected_stat=loaded.stat_result,
        )
    else:
        assert_path_unchanged(loaded.path, loaded.raw, loaded.stat_result)

    refreshed = load_file(loaded.path, config_path=loaded.config.config_path)
    if refreshed.raw != output_bytes:
        raise UniEditError(
            f"file changed while completing write: {loaded.path}",
            code="concurrent_modification",
        )
    return {
        "changed": changed,
        "before_sha256": before_hash,
        "after_sha256": refreshed.profile.sha256,
        "match_count": match_count,
        "matched_text": used_old,
        "profile": candidate.profile.to_dict(),
    }


def stage_batch_temp(
    path: Path,
    data: bytes,
    expected_stat: os.stat_result | None,
    *,
    purpose: str,
) -> Path:
    if expected_stat is None:
        raise UniEditError(
            f"missing file snapshot for {path}",
            code="concurrent_modification",
        )
    ensure_supported_metadata(path, expected_stat)
    try:
        fd, temp_name = tempfile.mkstemp(
            prefix=f".{path.name}.{purpose}.",
            suffix=".tmp",
            dir=path.parent,
        )
    except OSError as error:
        raise UniEditError(
            f"cannot stage {purpose} for {path}: {error}",
            code="batch_stage_failed",
        ) from error

    temp_path = Path(temp_name)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        preserve_metadata(path, temp_path, expected_stat)
    except Exception as error:
        try:
            os.close(fd)
        except OSError:
            pass
        try:
            temp_path.unlink(missing_ok=True)
        except OSError:
            pass
        if isinstance(error, UniEditError):
            raise
        raise UniEditError(
            f"cannot stage {purpose} for {path}: {error}",
            code="batch_stage_failed",
        ) from error
    return temp_path


def replace_staged_batch_file(staged: Path, target: Path, *, purpose: str) -> None:
    try:
        os.replace(staged, target)
    except OSError as error:
        raise UniEditError(
            f"cannot {purpose} batch target {target}: {error}",
            code="batch_commit_failed" if purpose == "commit" else "batch_rollback_failed",
        ) from error


def write_atomic(
    path: Path,
    data: bytes,
    *,
    expected_raw: bytes,
    expected_stat: os.stat_result | None,
) -> None:
    if expected_stat is None:
        raise UniEditError(
            f"missing file snapshot for {path}",
            code="concurrent_modification",
        )
    ensure_supported_metadata(path, expected_stat)

    fd, temp_name = tempfile.mkstemp(prefix=f".{path.name}.", suffix=".tmp", dir=path.parent)
    temp_path = Path(temp_name)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        preserve_metadata(path, temp_path, expected_stat)
        assert_path_unchanged(path, expected_raw, expected_stat)
        os.replace(temp_path, path)
    finally:
        if temp_path.exists():
            temp_path.unlink()


def write_exclusive(path: Path, data: bytes) -> os.stat_result:
    try:
        flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
        fd = os.open(path, flags, 0o666)
    except FileExistsError as error:
        raise UniEditError(f"refusing to overwrite existing path: {path}", code="path_exists") from error
    except FileNotFoundError as error:
        raise UniEditError(
            f"parent directory does not exist: {path.parent}",
            code="parent_not_found",
        ) from error
    except OSError as error:
        raise UniEditError(f"cannot create {path}: {error}", code="write_failed") from error

    created_stat: os.stat_result | None = None
    failure: OSError | None = None
    bytes_written = 0
    try:
        remaining = memoryview(data)
        while remaining:
            written = os.write(fd, remaining)
            if written < 1:
                raise OSError(errno.EIO, "zero-byte write")
            bytes_written += written
            remaining = remaining[written:]
        os.fsync(fd)
        created_stat = os.fstat(fd)
    except OSError as error:
        failure = error
        try:
            created_stat = os.fstat(fd)
        except OSError:
            created_stat = None
    try:
        os.close(fd)
    except OSError as error:
        if failure is None:
            failure = error
    if failure is not None:
        removed = (
            remove_created_file_if_unchanged(
                path,
                data[:bytes_written],
                created_stat,
            )
            if created_stat is not None
            else False
        )
        retained = not removed and os.path.lexists(path)
        suffix = "; created path was retained; inspect before recovery" if retained else ""
        raise UniEditError(
            f"cannot create {path}: {failure}{suffix}",
            code="create_recovery_required" if retained else "write_failed",
        ) from failure
    if created_stat is None:
        raise UniEditError(f"cannot stat created path: {path}", code="write_failed")
    return created_stat


def remove_created_file_if_unchanged(
    path: Path,
    expected_raw: bytes,
    expected_stat: os.stat_result,
) -> bool:
    try:
        entry_stat = path.lstat()
        if (
            not stat.S_ISREG(entry_stat.st_mode)
            or file_version(entry_stat) != file_version(expected_stat)
        ):
            return False
        with path.open("rb") as handle:
            current_raw = handle.read()
            current_stat = os.fstat(handle.fileno())
    except OSError:
        return False
    if current_raw != expected_raw or file_version(current_stat) != file_version(expected_stat):
        return False
    try:
        final_stat = path.lstat()
        if (
            not stat.S_ISREG(final_stat.st_mode)
            or file_version(final_stat) != file_version(expected_stat)
        ):
            return False
        path.unlink()
    except OSError:
        return False
    return True


def read_path_snapshot(path: Path, *, initial: bool = False) -> tuple[bytes, os.stat_result]:
    try:
        with path.open("rb") as handle:
            before = os.fstat(handle.fileno())
            if not stat.S_ISREG(before.st_mode):
                code = "file_not_found" if initial else "concurrent_modification"
                raise UniEditError(f"not a regular file: {path}", code=code)
            raw = handle.read()
            after = os.fstat(handle.fileno())
    except FileNotFoundError as error:
        code = "file_not_found" if initial else "concurrent_modification"
        raise UniEditError(f"file not found: {path}", code=code) from error
    except OSError as error:
        code = "read_failed" if initial else "concurrent_modification"
        raise UniEditError(f"cannot read {path}: {error}", code=code) from error

    if file_version(before) != file_version(after):
        raise UniEditError(
            f"file changed while being read: {path}",
            code="concurrent_modification",
        )

    try:
        linked = path.stat()
    except OSError as error:
        raise UniEditError(
            f"file changed while being read: {path}",
            code="concurrent_modification",
        ) from error
    if file_version(linked) != file_version(after):
        raise UniEditError(
            f"file identity changed while being read: {path}",
            code="concurrent_modification",
        )
    return raw, after


def file_version(stat_result: os.stat_result) -> tuple[int, ...]:
    version = (
        stat_result.st_dev,
        stat_result.st_ino,
        stat_result.st_size,
        stat_result.st_mtime_ns,
    )
    if os.name == "nt":
        return version
    return (*version, stat_result.st_ctime_ns)


def created_file_identity_matches(
    current: os.stat_result,
    created: os.stat_result,
) -> bool:
    if os.name != "nt":
        return file_version(current) == file_version(created)
    return (current.st_dev, current.st_ino) == (created.st_dev, created.st_ino)


def assert_path_unchanged(
    path: Path,
    expected_raw: bytes,
    expected_stat: os.stat_result | None,
) -> None:
    if expected_stat is None:
        raise UniEditError(
            f"missing file snapshot for {path}",
            code="concurrent_modification",
        )
    current_raw, current_stat = read_path_snapshot(path)
    ensure_supported_metadata(path, current_stat)
    if current_raw != expected_raw or file_version(current_stat) != file_version(expected_stat):
        raise UniEditError(
            f"file changed after it was read: {path}",
            code="concurrent_modification",
        )


def ensure_supported_metadata(
    path: Path,
    stat_result: os.stat_result | None,
) -> None:
    if stat_result is None:
        raise UniEditError(
            f"missing file metadata snapshot for {path}",
            code="unsupported_metadata",
        )
    if stat_result.st_nlink != 1:
        raise UniEditError(
            f"refusing atomic replacement of hard-linked file ({stat_result.st_nlink} links): {path}",
            code="unsupported_metadata",
        )
    flags = getattr(stat_result, "st_flags", 0)
    if flags:
        raise UniEditError(
            f"refusing atomic replacement of file with flags 0x{flags:x}: {path}",
            code="unsupported_metadata",
        )


def preserve_metadata(
    source: Path,
    target: Path,
    source_stat: os.stat_result,
) -> None:
    try:
        target_stat = target.stat()
        if (target_stat.st_uid, target_stat.st_gid) != (
            source_stat.st_uid,
            source_stat.st_gid,
        ):
            chown = getattr(os, "chown", None)
            if not callable(chown):
                raise UniEditError(
                    f"cannot preserve owner/group for {source} on this platform",
                    code="metadata_preservation_failed",
                )
            chown(target, source_stat.st_uid, source_stat.st_gid)
        os.chmod(target, stat.S_IMODE(source_stat.st_mode))
        copy_extended_attributes(source, target)
    except OSError as error:
        raise UniEditError(
            f"cannot preserve metadata for {source}: {error}",
            code="metadata_preservation_failed",
        ) from error


def copy_extended_attributes(source: Path, target: Path) -> None:
    list_xattr = getattr(os, "listxattr", None)
    get_xattr = getattr(os, "getxattr", None)
    set_xattr = getattr(os, "setxattr", None)
    if (
        not callable(list_xattr)
        or not callable(get_xattr)
        or not callable(set_xattr)
    ):
        return
    unsupported = {
        value
        for value in (
            getattr(errno, "ENOTSUP", None),
            getattr(errno, "EOPNOTSUPP", None),
            getattr(errno, "ENOSYS", None),
        )
        if value is not None
    }
    try:
        names = list_xattr(source)
    except OSError as error:
        if error.errno in unsupported:
            return
        raise
    for name in names:
        try:
            value = get_xattr(source, name)
            set_xattr(target, name, value)
        except OSError as error:
            if error.errno in unsupported:
                raise UniEditError(
                    f"extended attributes are not supported while copying {name!r}",
                    code="metadata_preservation_failed",
                ) from error
            raise


def find_git_root(start_path: Path) -> Path:
    start = start_path.resolve()
    if start.is_file():
        start = start.parent
    try:
        result = subprocess.run(
            ["git", "-C", str(start), "rev-parse", "--show-toplevel"],
            check=False,
            capture_output=True,
        )
    except FileNotFoundError as error:
        raise UniEditError("git executable not found", code="git_not_found") from error

    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", errors="replace").strip() or str(start)
        raise UniEditError(f"not inside a git repository: {detail}", code="not_git_repository")
    root_bytes = result.stdout[:-1] if result.stdout.endswith(b"\n") else result.stdout
    return Path(os.fsdecode(root_bytes)).resolve()


def collect_git_changed_files(root: Path) -> list[GitChangedPath]:
    by_relative: dict[str, GitChangedPath] = {}
    ordered: list[GitChangedPath] = []

    def add(relative: str, head_relative: str | None = None) -> None:
        if not relative:
            return
        existing = by_relative.get(relative)
        if existing is None:
            existing = GitChangedPath(relative=relative, head_relative=head_relative)
            by_relative[relative] = existing
            ordered.append(existing)
        elif head_relative is not None:
            existing.head_relative = head_relative

    for relative in run_git_paths(
        root,
        ["diff", "--name-only", "-z", "--diff-filter=ACMRTUXB"],
    ):
        add(relative)

    for changed_path in run_git_name_status(
        root,
        [
            "diff",
            "--cached",
            "--name-status",
            "-z",
            "--diff-filter=ACMRTUXB",
            "-M",
        ],
    ):
        add(changed_path.relative, changed_path.head_relative)

    for relative in run_git_paths(
        root,
        ["ls-files", "-z", "--others", "--exclude-standard"],
    ):
        add(relative)

    return ordered


def run_git_paths(root: Path, args: list[str]) -> list[str]:
    try:
        result = subprocess.run(
            ["git", "-C", str(root), *args],
            check=False,
            capture_output=True,
        )
    except FileNotFoundError as error:
        raise UniEditError("git executable not found", code="git_not_found") from error

    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", errors="replace").strip() or "git command failed"
        raise UniEditError(detail, code="git_failed")
    return [os.fsdecode(item) for item in result.stdout.split(b"\0") if item]


def run_git_name_status(root: Path, args: list[str]) -> list[GitChangedPath]:
    try:
        result = subprocess.run(
            ["git", "-C", str(root), *args],
            check=False,
            capture_output=True,
        )
    except FileNotFoundError as error:
        raise UniEditError("git executable not found", code="git_not_found") from error

    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", errors="replace").strip() or "git command failed"
        raise UniEditError(detail, code="git_failed")

    fields = [field for field in result.stdout.split(b"\0") if field]
    changed: list[GitChangedPath] = []
    index = 0
    while index < len(fields):
        status_field = fields[index]
        index += 1
        if b"\t" in status_field:
            status, first_path = status_field.split(b"\t", 1)
        else:
            status = status_field
            if index >= len(fields):
                raise UniEditError("malformed NUL-delimited Git status", code="git_failed")
            first_path = fields[index]
            index += 1

        if status[:1] in {b"R", b"C"}:
            if index >= len(fields):
                raise UniEditError("malformed Git rename/copy status", code="git_failed")
            current_path = fields[index]
            index += 1
            changed.append(
                GitChangedPath(
                    relative=os.fsdecode(current_path),
                    head_relative=os.fsdecode(first_path),
                )
            )
        else:
            changed.append(GitChangedPath(relative=os.fsdecode(first_path)))
    return changed


def read_git_baseline(
    root: Path,
    relative: str,
    *,
    head_relative: str | None = None,
) -> tuple[str, str, bytes] | None:
    head_path = head_relative or relative
    for source, object_path, object_name in (
        ("HEAD", head_path, f"HEAD:{head_path}"),
        ("index", relative, f":{relative}"),
    ):
        try:
            exists = subprocess.run(
                [
                    "git",
                    "-C",
                    str(root),
                    "cat-file",
                    "-e",
                    object_name,
                ],
                check=False,
                capture_output=True,
            )
        except FileNotFoundError as error:
            raise UniEditError("git executable not found", code="git_not_found") from error
        if exists.returncode != 0:
            continue

        result = subprocess.run(
            [
                "git",
                "-C",
                str(root),
                "cat-file",
                "--filters",
                f"--path={relative}",
                object_name,
            ],
            check=False,
            capture_output=True,
        )
        if result.returncode != 0:
            detail = (
                result.stderr.decode("utf-8", errors="replace").strip()
                or f"cannot materialize Git baseline for {display_path(relative)}"
            )
            raise UniEditError(detail, code="git_failed")
        return source, object_path, result.stdout
    return None


def semantic_diff(
    file_path: Path,
    config_path: Path | None = None,
    *,
    max_diff_lines: int = DEFAULT_MAX_DIFF_LINES,
) -> dict[str, object]:
    path = file_path.expanduser().resolve()
    loaded = load_file(path, config_path=config_path)
    ensure_semantic_text_safe(loaded)

    root = find_git_root(path)
    try:
        relative = path.relative_to(root).as_posix()
    except ValueError as error:
        raise UniEditError(
            f"path is outside Git root {root}: {path}",
            code="path_outside_root",
        ) from error

    changed_entry = next(
        (item for item in collect_git_changed_files(root) if item.relative == relative),
        None,
    )
    head_relative = changed_entry.head_relative if changed_entry is not None else None
    baseline = read_git_baseline(
        root,
        relative,
        head_relative=head_relative,
    )

    if baseline is None:
        baseline_source = "untracked"
        baseline_path = None
        baseline_revision = None
        before_text = ""
        before_profile = None
        profile_changes: list[dict[str, object]] = [
            {"field": "existence", "before": "missing", "after": "file"}
        ]
        changed = True
        from_label = "/dev/null"
    else:
        baseline_source, baseline_path, baseline_raw = baseline
        before = load_raw_file(
            path,
            baseline_raw,
            loaded.config,
            loaded.rule,
        )
        ensure_semantic_text_safe(before)
        baseline_revision = before.profile.sha256
        before_text = before.text
        before_profile = before.profile.to_dict()
        profile_changes = profile_change_details(before.profile, loaded.profile)
        changed = baseline_raw != loaded.raw
        from_label = f"a/{display_path(baseline_path)}"

    diff_result = decoded_diff(
        before_text,
        loaded.text,
        from_label=from_label,
        to_label=f"b/{display_path(relative)}",
        max_lines=max_diff_lines,
    )
    return {
        "ok": True,
        "path": display_path(path),
        "relative_path": display_path(relative),
        "changed": changed,
        "baseline_source": baseline_source,
        "baseline_path": display_path(baseline_path) if baseline_path else None,
        "baseline_revision": baseline_revision,
        "revision": loaded.profile.sha256,
        "before_profile": before_profile,
        "profile": loaded.profile.to_dict(),
        "profile_changes": profile_changes,
        **diff_result,
    }


def display_path(value: str | os.PathLike[str]) -> str:
    return os.fsencode(value).decode("utf-8", errors="backslashreplace")


def sha256_hex(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def _require_string(payload: dict[str, object], key: str, index: int) -> str:
    value = payload.get(key)
    if not isinstance(value, str):
        raise UniEditError(f"edit #{index} requires string field '{key}'", code="invalid_spec")
    return value


def _require_string_any(payload: dict[str, object], keys: tuple[str, ...], index: int) -> str:
    for key in keys:
        if key in payload:
            return _require_string(payload, key, index)
    expected = " or ".join(repr(key) for key in keys)
    raise UniEditError(f"edit #{index} requires string field {expected}", code="invalid_spec")


def _optional_string_any(payload: dict[str, object], keys: tuple[str, ...], index: int) -> str | None:
    for key in keys:
        if key in payload:
            return _require_string(payload, key, index)
    return None


def _require_int_any(payload: dict[str, object], keys: tuple[str, ...], index: int) -> int:
    for key in keys:
        if key in payload:
            value = payload[key]
            if isinstance(value, bool) or not isinstance(value, int):
                raise UniEditError(f"edit #{index} field '{key}' must be an integer", code="invalid_spec")
            return value
    expected = " or ".join(repr(key) for key in keys)
    raise UniEditError(f"edit #{index} requires integer field {expected}", code="invalid_spec")


def _optional_occurrence(payload: dict[str, object], index: int) -> int | None:
    occurrence = payload.get("occurrence")
    if occurrence is None:
        return None
    if isinstance(occurrence, bool) or not isinstance(occurrence, int) or occurrence < 1:
        raise UniEditError(
            f"edit #{index} occurrence must be a positive integer",
            code="invalid_spec",
        )
    return occurrence
