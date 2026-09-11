from __future__ import annotations

import argparse
from collections.abc import Callable
import json
import os
from pathlib import Path
import sys
from typing import NoReturn, TextIO, cast

from . import __version__
from .core import (
    DEFAULT_AGENT_MAX_READ_BYTES,
    DEFAULT_AGENT_MAX_READ_TOKENS,
    DEFAULT_FIND_CONTEXT_LINES,
    MAX_FIND_CONTEXT_LINES,
    UniEditError,
    apply_spec,
    apply_spec_text,
    continue_read,
    create_file,
    estimate_read_tokens,
    format_numbered_lines,
    inspect_file,
    parse_line_range,
    patch_file,
    path_policy,
    profile_field_value,
    read_file,
    replace_in_file,
    semantic_diff,
    verify_changed,
    verify_file,
)
from .diagnostics import (
    check_config,
    doctor,
    explain_file,
    init_scan,
    profile_risk_flags,
)
from .unified_diff import MAX_PATCH_BYTES


class UniEditArgumentParser(argparse.ArgumentParser):
    def error(self, message: str) -> NoReturn:
        raise UniEditError(message, code="invalid_arguments")


def configure_standard_streams() -> None:
    if os.name != "nt":
        return
    for stream in (sys.stdin, sys.stdout, sys.stderr):
        reconfigure = getattr(stream, "reconfigure", None)
        if reconfigure is not None:
            reconfigure(encoding="utf-8", errors="strict", newline="")


def main(argv: list[str] | None = None) -> int:
    configure_standard_streams()
    parser = build_parser()
    raw_args = list(argv) if argv is not None else sys.argv[1:]
    args = None

    try:
        args = parser.parse_args(raw_args)
        if args.command == "policy":
            result = path_policy(Path(args.file), config_path=_path_or_none(args.config))
            emit(
                result,
                args.json,
                render_path_policy,
                as_agent=args.agent,
                agent_payload=agent_policy_result(result),
            )
            return 1 if result["state"] == "policy_error" else 0

        if args.command == "inspect":
            profile = inspect_file(Path(args.file), config_path=_path_or_none(args.config))
            if args.field:
                value = profile_field_value(profile, args.field)
                if args.json or args.agent:
                    print_json({args.field: value}, compact=args.agent)
                else:
                    print(value)
                return 0
            profile_data = profile.to_dict()
            emit(
                profile_data,
                args.json,
                render_profile,
                as_agent=args.agent,
                agent_payload=agent_profile_result(profile_data),
            )
            return 0

        if args.command == "read":
            if args.continuation is not None:
                if any(
                    value is not None
                    for value in (
                        args.file,
                        args.config,
                        args.lines,
                        args.find,
                        args.context,
                        args.occurrence,
                        args.max_bytes,
                        args.max_tokens,
                    )
                ):
                    raise UniEditError(
                        "--continue cannot be combined with FILE, selection, config, or limit arguments",
                        code="invalid_arguments",
                    )
                if not (args.agent or args.json):
                    raise UniEditError(
                        "--continue requires --agent or --json",
                        code="invalid_arguments",
                    )
                result = continue_read(
                    args.continuation,
                    result_meter=agent_read_result_metrics if args.agent else None,
                )
                if args.agent:
                    print_json(agent_read_result(result), compact=True)
                else:
                    print_json(result)
                return 0
            if args.file is None:
                raise UniEditError(
                    "read requires FILE or --continue TOKEN",
                    code="invalid_arguments",
                )
            line_start = line_end = None
            if args.lines:
                line_start, line_end = parse_line_range(args.lines)
            if args.find is None and (
                args.context is not None or args.occurrence is not None
            ):
                raise UniEditError(
                    "--context and --occurrence require --find",
                    code="invalid_arguments",
                )
            if not (args.agent or args.json) and (
                args.max_bytes is not None or args.max_tokens is not None
            ):
                raise UniEditError(
                    "--max-bytes and --max-tokens require --agent or --json",
                    code="invalid_arguments",
                )
            max_bytes = args.max_bytes
            max_tokens = args.max_tokens
            if args.agent:
                if max_bytes is None:
                    max_bytes = DEFAULT_AGENT_MAX_READ_BYTES
                if max_tokens is None:
                    max_tokens = DEFAULT_AGENT_MAX_READ_TOKENS
            result = read_file(
                Path(args.file),
                config_path=_path_or_none(args.config),
                line_start=line_start,
                line_end=line_end,
                max_bytes=max_bytes,
                max_tokens=max_tokens,
                find_literal=args.find,
                context_lines=args.context,
                occurrence=args.occurrence,
                result_meter=agent_read_result_metrics if args.agent else None,
            )
            if args.agent:
                print_json(agent_read_result(result), compact=True)
            elif args.json:
                print_json(result)
            elif "lines" in result:
                line_entries = cast(list[dict[str, object]], result["lines"])
                sys.stdout.write(format_numbered_lines(line_entries))
            else:
                sys.stdout.write(cast(str, result["text"]))
            return 0

        if args.command == "create":
            result = create_file(
                Path(args.file),
                load_create_content(args.content, args.content_file),
                config_path=_path_or_none(args.config),
                encoding=args.encoding,
                newline=args.newline,
                auto_verify=True,
            )
            emit(
                result,
                args.json,
                render_create_result,
                as_agent=args.agent,
                agent_payload=agent_create_result(result),
            )
            return write_result_exit_code(result)

        if args.command == "replace":
            result = replace_in_file(
                Path(args.file),
                old_text=load_text_arg(args.old, args.old_file),
                new_text=load_text_arg(args.new, args.new_file),
                occurrence=args.occurrence,
                expect_hash=args.expect_hash,
                config_path=_path_or_none(args.config),
                require_hash=args.require_hash,
                auto_verify=True,
            )
            emit(
                result,
                args.json,
                render_write_result,
                as_agent=args.agent,
                agent_payload=agent_write_result(result),
            )
            return write_result_exit_code(result)

        if args.command == "patch":
            if args.expect_hash is None:
                raise UniEditError(
                    "patch requires --expect-hash from the establishing read",
                    code="hash_required",
                )
            result = patch_file(
                Path(args.file),
                load_patch_content(args.patch_source),
                expect_hash=args.expect_hash,
                config_path=_path_or_none(args.config),
                auto_verify=not args.dry_run,
                dry_run=args.dry_run,
                max_diff_lines=args.max_diff_lines,
            )
            emit(
                result,
                args.json,
                render_preview_result if args.dry_run else render_write_result,
                as_agent=args.agent,
                agent_payload=agent_patch_result(result, preview=args.dry_run),
            )
            return 0 if args.dry_run else write_result_exit_code(result)

        if args.command in {"apply", "preview"}:
            dry_run = args.command == "preview" or args.dry_run
            if args.spec == "-":
                result = apply_spec_text(
                    sys.stdin.read(),
                    config_path=_path_or_none(args.config),
                    require_hash=args.require_hash,
                    auto_verify=not dry_run,
                    dry_run=dry_run,
                    max_diff_lines=args.max_diff_lines,
                )
            else:
                result = apply_spec(
                    Path(args.spec),
                    config_path=_path_or_none(args.config),
                    require_hash=args.require_hash,
                    auto_verify=not dry_run,
                    dry_run=dry_run,
                    max_diff_lines=args.max_diff_lines,
                )
            is_batch = result.get("batch") is True
            renderer = (
                render_batch_apply_result
                if is_batch
                else (render_preview_result if dry_run else render_write_result)
            )
            agent_payload = (
                agent_batch_apply_result(result, preview=dry_run)
                if is_batch
                else (
                    agent_preview_result(result)
                    if dry_run
                    else agent_write_result(result)
                )
            )
            emit(
                result,
                args.json,
                renderer,
                as_agent=args.agent,
                agent_payload=agent_payload,
            )
            return write_result_exit_code(result) if is_batch or not dry_run else 0

        if args.command == "init":
            if not args.scan:
                raise UniEditError("init currently requires --scan", code="invalid_arguments")
            result = init_scan(
                Path(args.path),
                output_path=Path(args.output) if args.output else None,
                max_files=args.max_files,
                max_bytes=args.max_bytes,
            )
            emit(
                result,
                args.json,
                render_init_result,
                as_agent=args.agent,
                agent_payload=agent_init_result(result),
            )
            return 0

        if args.command == "config" and args.config_command == "check":
            result = check_config(
                Path(args.path),
                config_path=_path_or_none(args.config),
            )
            if result["ok"] is False:
                result["next_action"] = "Fix the listed config issues, then run config check again."
            emit(
                result,
                args.json,
                render_config_check,
                as_agent=args.agent,
                agent_payload=agent_config_result(result),
            )
            return 0 if result["ok"] else 1

        if args.command == "explain":
            result = explain_file(
                Path(args.file),
                config_path=_path_or_none(args.config),
            )
            emit(
                result,
                args.json,
                render_explain_result,
                as_agent=args.agent,
                agent_payload=agent_explain_result(result),
            )
            return 0

        if args.command == "doctor":
            result = doctor(
                Path(args.path),
                config_path=_path_or_none(args.config),
                adapter=args.adapter,
            )
            if result["ok"] is False:
                result["next_action"] = "Resolve failed checks, then run doctor again."
            emit(
                result,
                args.json,
                render_doctor_result,
                as_agent=args.agent,
                agent_payload=agent_doctor_result(result),
            )
            return 0 if result["ok"] else 1

        if args.command == "diff":
            result = semantic_diff(
                Path(args.file),
                config_path=_path_or_none(args.config),
                max_diff_lines=args.max_diff_lines,
            )
            emit(
                result,
                args.json,
                render_diff_result,
                as_agent=args.agent,
                agent_payload=agent_diff_result(result),
            )
            return 0

        if args.command == "verify":
            if args.changed:
                start_path = Path(args.file) if args.file else Path.cwd()
                result = verify_changed(
                    start_path,
                    config_path=_path_or_none(args.config),
                    all_files=args.all_files,
                )
            else:
                if args.all_files:
                    raise UniEditError(
                        "--all-files requires --changed",
                        code="invalid_arguments",
                    )
                if not args.file:
                    raise UniEditError("verify requires FILE unless --changed is used", code="invalid_arguments")
                result = verify_file(Path(args.file), config_path=_path_or_none(args.config))
            emit(
                result,
                args.json,
                render_verify_result,
                as_agent=args.agent,
                agent_payload=agent_verify_result(result),
            )
            return 0 if result["ok"] else 1
    except UniEditError as error:
        return emit_cli_error(error, args=args, raw_args=raw_args)
    except OSError as error:
        wrapped = UniEditError(f"filesystem operation failed: {error}", code="filesystem_error")
        return emit_cli_error(wrapped, args=args, raw_args=raw_args)

    return emit_cli_error(
        UniEditError("unknown command", code="invalid_arguments"),
        args=args,
        raw_args=raw_args,
    )


def build_parser() -> argparse.ArgumentParser:
    parser = UniEditArgumentParser(prog="uni-edit")
    parser.add_argument("--version", action="version", version=f"%(prog)s {__version__}")
    subparsers = parser.add_subparsers(dest="command", required=True)

    policy_parser = subparsers.add_parser(
        "policy",
        help="Resolve managed status from path and config without reading file bytes",
    )
    policy_parser.add_argument("file")
    policy_parser.add_argument("--config")
    add_output_arguments(policy_parser)

    inspect_parser = subparsers.add_parser("inspect", help="Inspect file encoding and newline profile")
    inspect_parser.add_argument("file")
    inspect_parser.add_argument("--config")
    inspect_parser.add_argument("--field", help="Emit a single profile field (e.g. sha256)")
    add_output_arguments(inspect_parser)

    read_parser = subparsers.add_parser("read", help="Read a file as UTF-8 text")
    read_parser.add_argument("file", nargs="?")
    read_parser.add_argument("--config")
    read_selection = read_parser.add_mutually_exclusive_group()
    read_selection.add_argument("--lines", help="1-based line range, e.g. 10-20 or 10")
    read_selection.add_argument(
        "--find",
        metavar="LITERAL",
        help=(
            "Find exact case-sensitive literal text and return its complete line context; "
            "use --find=-literal when the value starts with '-'"
        ),
    )
    read_selection.add_argument(
        "--continue",
        dest="continuation",
        metavar="TOKEN",
        help="Continue a prior truncated linear read without repeating its state",
    )
    read_parser.add_argument(
        "--context",
        type=int,
        metavar="N",
        help=(
            "Complete lines before and after a --find match "
            f"(default: {DEFAULT_FIND_CONTEXT_LINES}; max: {MAX_FIND_CONTEXT_LINES})"
        ),
    )
    read_parser.add_argument(
        "--occurrence",
        type=int,
        metavar="N",
        help="Select the 1-based non-overlapping --find match when the literal repeats",
    )
    read_parser.add_argument(
        "--max-bytes",
        type=int,
        help=(
            "Maximum read bytes (agent: final compact stdout; JSON: decoded content; "
            f"agent default: {DEFAULT_AGENT_MAX_READ_BYTES}; structured output only)"
        ),
    )
    read_parser.add_argument(
        "--max-tokens",
        type=int,
        help=(
            "Maximum deterministic estimated read tokens (agent: final compact stdout; "
            f"JSON: decoded content; agent default: {DEFAULT_AGENT_MAX_READ_TOKENS}; "
            "structured output only)"
        ),
    )
    add_output_arguments(read_parser)

    create_parser = subparsers.add_parser(
        "create",
        help="Create and verify a text file without overwriting an existing path",
    )
    create_parser.add_argument("file")
    create_input = create_parser.add_mutually_exclusive_group(required=True)
    create_input.add_argument("--content")
    create_input.add_argument(
        "--content-file",
        help="Read UTF-8 content from FILE, or use - for stdin",
    )
    create_parser.add_argument(
        "--encoding",
        help=(
            "Candidate encoding when policy is auto (default: utf-8); "
            "ambiguous output still requires an explicit config rule"
        ),
    )
    create_parser.add_argument(
        "--newline",
        choices=("lf", "crlf", "cr"),
        help="Normalize creation content when policy preserves input newlines",
    )
    create_parser.add_argument("--config")
    add_output_arguments(create_parser)

    replace_parser = subparsers.add_parser("replace", help="Replace one text fragment safely")
    replace_parser.add_argument("file")
    replace_parser.add_argument("--old")
    replace_parser.add_argument("--old-file")
    replace_parser.add_argument("--new")
    replace_parser.add_argument("--new-file")
    replace_parser.add_argument("--occurrence", type=int)
    replace_parser.add_argument("--expect-hash")
    replace_parser.add_argument(
        "--no-require-hash",
        action="store_false",
        dest="require_hash",
        help="Allow hashless writes only for unmanaged paths (default: required)",
    )
    replace_parser.set_defaults(require_hash=True)
    replace_parser.add_argument("--config")
    add_output_arguments(replace_parser)

    patch_parser = subparsers.add_parser(
        "patch",
        help="Apply a strict revision-bound single-file unified diff",
        description=(
            "Apply one exact unified diff to FILE. FILE is authoritative; "
            "headers are optional diagnostics, and no offset, fuzz, or "
            "whitespace matching is performed."
        ),
    )
    patch_parser.add_argument("file")
    patch_parser.add_argument(
        "patch_source",
        help="Read a UTF-8 unified diff from FILE, or use - for stdin",
    )
    patch_parser.add_argument(
        "--expect-hash",
        help="Required revision returned by the read that established this patch",
    )
    patch_parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Validate and preview the patched candidate without writing",
    )
    patch_parser.add_argument(
        "--max-diff-lines",
        type=int,
        default=120,
        help="Maximum preview diff lines to emit (default: 120)",
    )
    patch_parser.add_argument("--config")
    add_output_arguments(patch_parser)

    apply_parser = subparsers.add_parser("apply", help="Apply a JSON edit spec")
    add_apply_arguments(apply_parser, allow_dry_run=True)

    preview_parser = subparsers.add_parser(
        "preview",
        help="Validate and preview a JSON edit spec without writing",
    )
    add_apply_arguments(preview_parser, allow_dry_run=False)

    init_parser = subparsers.add_parser(
        "init",
        help="Scan a repository and write a narrow configuration proposal",
    )
    init_parser.add_argument("path", nargs="?", default=".")
    init_parser.add_argument("--scan", action="store_true")
    init_parser.add_argument("--output")
    init_parser.add_argument("--max-files", type=int, default=10_000)
    init_parser.add_argument("--max-bytes", type=int, default=2 * 1024 * 1024)
    add_output_arguments(init_parser)

    config_parser = subparsers.add_parser("config", help="Validate configuration")
    config_subparsers = config_parser.add_subparsers(
        dest="config_command",
        required=True,
    )
    config_check_parser = config_subparsers.add_parser(
        "check",
        help="Validate config schema and first-match rule reachability",
    )
    config_check_parser.add_argument("path", nargs="?", default=".")
    config_check_parser.add_argument("--config")
    add_output_arguments(config_check_parser)

    explain_parser = subparsers.add_parser(
        "explain",
        help="Explain effective policy and byte-profile risks for a file",
    )
    explain_parser.add_argument("file")
    explain_parser.add_argument("--config")
    add_output_arguments(explain_parser)

    doctor_parser = subparsers.add_parser(
        "doctor",
        help="Check CLI, config, Git, adapter, and policy health",
    )
    doctor_parser.add_argument("path", nargs="?", default=".")
    doctor_parser.add_argument("--config")
    doctor_parser.add_argument(
        "--adapter",
        default="auto",
        choices=("auto", "standalone", "claude", "cursor", "opencode", "gemini", "codex"),
    )
    add_output_arguments(doctor_parser)

    diff_parser = subparsers.add_parser(
        "diff",
        help="Show a decoded UTF-8 semantic diff against the Git baseline",
    )
    diff_parser.add_argument("file")
    diff_parser.add_argument("--config")
    diff_parser.add_argument(
        "--max-diff-lines",
        type=int,
        default=120,
        help="Maximum unified-diff lines to emit (default: 120)",
    )
    add_output_arguments(diff_parser)

    verify_parser = subparsers.add_parser("verify", help="Verify file profile against configured expectations")
    verify_parser.add_argument("file", nargs="?")
    verify_parser.add_argument("--changed", action="store_true", help="Verify changed Git files")
    verify_parser.add_argument(
        "--all-files",
        action="store_true",
        help="With --changed, include unmanaged files (default: managed files only)",
    )
    verify_parser.add_argument("--config")
    add_output_arguments(verify_parser)

    return parser


def add_apply_arguments(
    parser: argparse.ArgumentParser,
    *,
    allow_dry_run: bool,
) -> None:
    parser.add_argument("spec")
    parser.add_argument(
        "--no-require-hash",
        action="store_false",
        dest="require_hash",
        help="Allow hashless specs only for unmanaged paths (default: required)",
    )
    parser.set_defaults(require_hash=True, dry_run=False)
    if allow_dry_run:
        parser.add_argument(
            "--dry-run",
            action="store_true",
            help="Validate and preview the candidate without writing",
        )
    parser.add_argument(
        "--max-diff-lines",
        type=int,
        default=120,
        help="Maximum preview diff lines to emit (default: 120)",
    )
    parser.add_argument("--config")
    add_output_arguments(parser)


def load_text_arg(
    direct_value: str | None,
    file_value: str | None,
) -> str:
    if direct_value is not None and file_value is not None:
        raise UniEditError("use either the literal value or --*-file, not both", code="invalid_arguments")
    if file_value is not None:
        try:
            return Path(file_value).read_text(encoding="utf-8")
        except (OSError, UnicodeError) as error:
            raise UniEditError(
                f"cannot read UTF-8 text argument {file_value}: {error}",
                code="input_file_error",
            ) from error
    if direct_value is None:
        raise UniEditError("missing required text argument", code="invalid_arguments")
    return direct_value


def load_create_content(direct_value: str | None, file_value: str | None) -> str:
    if direct_value is not None and file_value is not None:
        raise UniEditError(
            "use either --content or --content-file, not both",
            code="invalid_arguments",
        )
    if direct_value is not None:
        return direct_value
    if file_value is None:
        raise UniEditError(
            "create requires --content or --content-file",
            code="invalid_arguments",
        )
    try:
        raw = sys.stdin.buffer.read() if file_value == "-" else Path(file_value).read_bytes()
        return raw.decode("utf-8")
    except (OSError, UnicodeError) as error:
        source = "stdin" if file_value == "-" else file_value
        raise UniEditError(
            f"cannot read UTF-8 create content from {source}: {error}",
            code="content_read_failed",
        ) from error


def load_patch_content(source: str) -> str:
    try:
        if source == "-":
            raw = sys.stdin.buffer.read(MAX_PATCH_BYTES + 1)
        else:
            with Path(source).open("rb") as handle:
                raw = handle.read(MAX_PATCH_BYTES + 1)
        if len(raw) > MAX_PATCH_BYTES:
            raise UniEditError(
                f"patch exceeds {MAX_PATCH_BYTES} UTF-8 bytes",
                code="patch_too_large",
            )
        return raw.decode("utf-8")
    except (OSError, UnicodeError) as error:
        source_label = "stdin" if source == "-" else source
        raise UniEditError(
            f"cannot read UTF-8 patch from {source_label}: {error}",
            code="patch_read_failed",
        ) from error


def add_output_arguments(parser: argparse.ArgumentParser) -> None:
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--json", action="store_true", help="Emit detailed JSON")
    group.add_argument(
        "--agent",
        action="store_true",
        help="Emit compact one-line JSON for agent workflows",
    )


def error_next_action(
    code: str,
    *,
    find_read: bool = False,
    continuation_read: bool = False,
) -> str:
    if code in {"hash_required", "hash_mismatch", "concurrent_modification"}:
        return "Re-read the target with read --agent, then retry with its new revision."
    if find_read and code in {"ambiguous_match", "occurrence_out_of_range"}:
        return "Refine read --find or select a reported --occurrence N, then retry."
    if find_read and code == "target_not_found":
        return "Check the exact case-sensitive literal and retry read --find with a broader anchor."
    if code in {
        "ambiguous_match",
        "occurrence_out_of_range",
        "span_mismatch",
        "span_out_of_range",
        "target_not_found",
    }:
        return "Read a wider focused range with --agent, make the anchor unique, and retry."
    if continuation_read and code == "read_budget_exceeded":
        return (
            "Start a fresh ordinary read for the reported line with deliberately "
            "higher structured-output limits."
        )
    if find_read and code == "read_budget_exceeded":
        return (
            "Re-run read --find with deliberately higher reported --max-bytes or "
            "--max-tokens so the complete matched line span fits."
        )
    if code == "read_budget_exceeded":
        return (
            "Re-run the same ordinary read with deliberately higher --max-bytes or "
            "--max-tokens so the required compact response fits."
        )
    if code in {
        "continuation_too_large",
        "invalid_continuation",
        "unsupported_continuation_version",
        "continuation_path_mismatch",
        "continuation_policy_mismatch",
        "continuation_scope_mismatch",
        "stale_continuation",
    }:
        return (
            "Start a fresh bounded read --agent for the target and continue from "
            "its new revision and token."
        )
    if code in {"invalid_arguments", "invalid_edit", "invalid_spec", "unsupported_edit"}:
        return "Check the command or spec with uni-edit <command> --help, then retry."
    if code == "config_not_found":
        return "Run uni-edit init --scan, review the proposal, then activate .uni-edit.toml."
    if code == "invalid_config":
        return "Run uni-edit config check --json and correct the reported configuration issue."
    if code == "path_outside_root":
        return "Use a path inside the configured repository root or select the intended config."
    if code == "path_exists":
        return "Choose an absent path for create, or read the existing file and use a verified write command."
    if code == "parent_not_found":
        return "Create or select the intended parent directory, then retry create."
    if code == "policy_conflict":
        return "Use the configured encoding/newline, or update the explicit path rule before retrying."
    if code == "content_read_failed":
        return "Provide readable UTF-8 content with --content or --content-file, then retry."
    if code == "patch_read_failed":
        return "Provide a readable UTF-8 PATCH_SOURCE path, or use - for stdin, then retry."
    if code == "input_bom_not_allowed":
        return "Remove the input BOM and select the output BOM through the encoding policy."
    if code == "create_recovery_required":
        return "Inspect the retained target before deciding whether to keep, move, or remove it."
    if code in {"ambiguous_encoding", "uncertain_encoding"}:
        return (
            "Set an explicit encoding rule; for existing files review the prior "
            "read's encoding_evidence, then retry."
        )
    if code in {
        "invalid_patch",
        "unsupported_patch_operation",
        "patch_context_mismatch",
        "patch_coordinate_mismatch",
        "patch_no_change",
        "patch_eof_mismatch",
        "patch_overlap",
        "patch_too_large",
    }:
        return "Regenerate one strict unified diff for this exact revision, then retry without fuzz."
    if code == "proposal_exists":
        return "Review the existing proposal or choose a different --output path."
    if code in {"filesystem_error", "input_file_error", "read_failed", "write_failed"}:
        return "Check the path, permissions, encoding, and available disk space, then retry."
    return "Retry with --json and inspect the reported file profile or verification issue."


def emit_cli_error(
    error: UniEditError,
    *,
    args: argparse.Namespace | None,
    raw_args: list[str],
) -> int:
    payload = {
        "ok": False,
        "error": error.code,
        "message": str(error),
        "next_action": error_next_action(
            error.code,
            find_read=(
                getattr(args, "command", None) == "read"
                and getattr(args, "find", None) is not None
            ),
            continuation_read=(
                getattr(args, "command", None) == "read"
                and getattr(args, "continuation", None) is not None
            ),
        ),
    }
    for key, value in error.details.items():
        if key not in payload:
            payload[key] = value
    if getattr(args, "agent", False) or "--agent" in raw_args:
        print_json(payload, compact=True, file=sys.stderr)
    elif getattr(args, "json", False) or "--json" in raw_args:
        print_json(payload, file=sys.stderr)
    else:
        print(f"{error.code}: {error}", file=sys.stderr)
    return 1


def print_json(
    payload: dict[str, object],
    *,
    compact: bool = False,
    file: TextIO | None = None,
) -> None:
    if compact:
        rendered = render_compact_json_line(payload)
        destination = sys.stdout if file is None else file
        if destination is sys.stdout:
            sys.stdout.buffer.write(rendered)
            sys.stdout.buffer.flush()
        elif destination is sys.stderr:
            sys.stderr.buffer.write(rendered)
            sys.stderr.buffer.flush()
        else:
            destination.write(rendered.decode("utf-8"))
            destination.flush()
        return
    rendered_text = json.dumps(payload, ensure_ascii=False, indent=2)
    print(rendered_text, file=file)


def render_compact_json_line(payload: dict[str, object]) -> bytes:
    rendered = json.dumps(
        payload,
        ensure_ascii=False,
        separators=(",", ":"),
        allow_nan=False,
    )
    return rendered.encode("utf-8") + b"\n"


def compact_json_line_metrics(payload: dict[str, object]) -> tuple[int, int]:
    rendered = render_compact_json_line(payload)
    text = rendered.decode("utf-8")
    return len(rendered), estimate_read_tokens(text)


def agent_read_result_metrics(payload: dict[str, object]) -> tuple[int, int]:
    return compact_json_line_metrics(agent_read_result(payload))


def emit(
    payload: dict[str, object],
    as_json: bool,
    renderer: Callable[[dict[str, object]], str],
    *,
    as_agent: bool = False,
    agent_payload: dict[str, object] | None = None,
) -> None:
    if as_agent:
        print_json(agent_payload if agent_payload is not None else payload, compact=True)
        return
    if as_json:
        print_json(payload)
        return
    print(renderer(payload))


def agent_profile_result(payload: dict[str, object]) -> dict[str, object]:
    result = {
        "revision": payload["sha256"],
        "size": payload["size"],
        "risks": profile_risk_flags(payload),
    }
    encoding = agent_encoding_evidence(payload)
    if encoding is not None:
        result["encoding"] = encoding
    return result


def agent_policy_result(payload: dict[str, object]) -> dict[str, object]:
    result = {
        "state": payload["state"],
        "root": payload.get("root_dir"),
        "relative_path": payload.get("relative_path"),
        "rule": payload.get("matched_rule"),
    }
    if payload.get("error"):
        result["error"] = payload["error"]
        result["reason"] = payload.get("reason")
    return result


def agent_read_result(payload: dict[str, object]) -> dict[str, object]:
    result = {
        "revision": payload["sha256"],
        "risks": profile_risk_flags(payload),
    }
    if "selected" in payload:
        result["matches"] = payload["matches"]
        result["selected"] = payload["selected"]
        result["context"] = payload["context"]
    if "lines" in payload:
        result["lines"] = payload["lines"]
    else:
        result["text"] = payload["text"]
    encoding = agent_encoding_evidence(payload)
    if encoding is not None:
        result["encoding"] = encoding
    if payload.get("truncated") is True:
        read_limit = cast(dict[str, object], payload["read_limit"])
        result["truncated"] = True
        result["returned"] = read_limit["returned"]
        result["total"] = read_limit["total"]
        result["limited_by"] = read_limit["limited_by"]
        result["limits"] = read_limit["limits"]
        if "selected" in payload:
            result["window"] = read_limit["window"]
            result["next_action"] = (
                "The complete match is present; raise the reported read limit "
                "only if the omitted optional context is required."
            )
            return result
        result["next_line"] = read_limit["next_line"]
        continuation = read_limit.get("continuation")
        if continuation is not None:
            result["continuation"] = continuation
        returned = cast(dict[str, object], read_limit["returned"])
        total = cast(dict[str, object], read_limit["total"])
        limited_by = cast(list[str], read_limit["limited_by"])
        next_line = int(cast(int, read_limit["next_line"]))
        returned_lines = int(cast(int, returned["lines"]))
        total_lines = int(cast(int, total["lines"]))
        if returned_lines == 0:
            limit_flags = " and ".join(
                f"--{limit_name.replace('_', '-')}" for limit_name in limited_by
            )
            result["next_action"] = (
                f"No complete line plus compact metadata fits at line {next_line}; re-run "
                f"--lines {next_line}-{next_line} --agent with a deliberately "
                f"higher {limit_flags}."
            )
        elif continuation is not None:
            result["next_action"] = (
                "Continue with read --continue CONTINUATION --agent."
            )
        else:
            last_line = next_line + total_lines - returned_lines - 1
            result["next_action"] = (
                f"Continue with read --lines {next_line}-{last_line} --agent; "
                "use read --find when the exact target literal is known."
            )
    return result


def agent_encoding_evidence(payload: dict[str, object]) -> dict[str, object] | None:
    if payload.get("encoding_requires_rule") is not True:
        return None
    return {
        "selected": payload.get("encoding"),
        "source": payload.get("encoding_source"),
        "confidence": payload.get("encoding_confidence"),
        "candidates": payload.get("encoding_candidates"),
        "evidence": payload.get("encoding_evidence"),
        "requires_rule": True,
    }


def agent_write_result(payload: dict[str, object]) -> dict[str, object]:
    verified = payload.get("verified")
    ok = isinstance(verified, dict) and verified.get("ok") is True
    count_key = "hunk_count" if "hunk_count" in payload else "match_count"
    result = {
        "ok": ok,
        "changed": payload["changed"],
        "revision": payload["after_sha256"],
        "matches": payload[count_key],
    }
    if isinstance(verified, dict) and verified.get("issues"):
        result["issues"] = verified["issues"]
    return result


def agent_create_result(payload: dict[str, object]) -> dict[str, object]:
    verified = payload.get("verified")
    ok = isinstance(verified, dict) and verified.get("ok") is True
    profile = cast(dict[str, object], payload["profile"])
    return {
        "ok": ok,
        "created": payload["created"],
        "revision": payload["after_sha256"],
        "encoding": profile["encoding"],
        "bom": profile["bom"],
        "newline": profile["newline"],
    }


def agent_patch_result(
    payload: dict[str, object],
    *,
    preview: bool,
) -> dict[str, object]:
    result = agent_preview_result(payload) if preview else agent_write_result(payload)
    result["hunks"] = result.pop("matches")
    return result


def agent_preview_result(payload: dict[str, object]) -> dict[str, object]:
    count_key = "hunk_count" if "hunk_count" in payload else "match_count"
    return {
        "ok": payload["ok"],
        "preview": True,
        "changed": payload["changed"],
        "revision": payload["before_sha256"],
        "candidate_revision": payload["after_sha256"],
        "matches": payload[count_key],
        "semantic_changed": payload["semantic_changed"],
        "profile_changes": payload["profile_changes"],
        "diff": payload["diff"],
        "diff_lines": payload["diff_line_count"],
        "truncated": payload["truncated"],
    }


def agent_batch_apply_result(
    payload: dict[str, object],
    *,
    preview: bool,
) -> dict[str, object]:
    files = cast(list[dict[str, object]], payload["files"])
    compact_files: list[dict[str, object]] = []
    for item in files:
        compact: dict[str, object] = {
            "path": item.get("relative_path", item["path"]),
            "status": item["status"],
            "changed": item["changed"],
            "revision": item.get("after_sha256"),
            "candidate_revision": item["candidate_sha256"],
            "matches": item["match_count"],
        }
        if preview:
            compact["diff"] = item.get("diff", "")
            compact["diff_lines"] = item.get("diff_line_count", 0)
            compact["truncated"] = item.get("truncated", False)
        if item.get("error"):
            compact["error"] = item["error"]
        compact_files.append(compact)

    result: dict[str, object] = {
        "ok": payload["ok"],
        "batch": True,
        "status": payload["status"],
        "preview": preview,
        "atomic_visibility": payload["atomic_visibility"],
        "count": payload["count"],
        "changed": payload["changed_count"],
        "files": compact_files,
    }
    for key in ("error", "message", "recovery_required"):
        if key in payload:
            result[key] = payload[key]
    return result


def agent_diff_result(payload: dict[str, object]) -> dict[str, object]:
    return {
        "ok": payload["ok"],
        "changed": payload["changed"],
        "semantic_changed": payload["semantic_changed"],
        "baseline": payload["baseline_source"],
        "baseline_revision": payload["baseline_revision"],
        "revision": payload["revision"],
        "profile_changes": payload["profile_changes"],
        "diff": payload["diff"],
        "diff_lines": payload["diff_line_count"],
        "truncated": payload["truncated"],
    }


def agent_verify_result(payload: dict[str, object]) -> dict[str, object]:
    if "files" not in payload:
        profile = payload.get("profile")
        revision = profile.get("sha256") if isinstance(profile, dict) else None
        return {
            "ok": payload["ok"],
            "revision": revision,
            "issues": payload.get("issues", []),
        }

    failures: list[dict[str, object]] = []
    files = payload.get("files")
    if not isinstance(files, list):
        files = []
    for item in files:
        if not isinstance(item, dict):
            continue
        if item.get("ok") is True:
            continue
        failure = {
            "path": item.get("relative_path", item.get("path")),
            "issues": item.get("issues", []),
        }
        if item.get("error"):
            failure["error"] = item["error"]
        failures.append(failure)
    return {
        "ok": payload["ok"],
        "summary": {
            "changed": payload["changed_count"],
            "checked": payload["count"],
            "skipped": payload["skipped_unmanaged"],
            "baselines": payload["baseline_count"],
        },
        "failures": failures,
    }


def agent_init_result(payload: dict[str, object]) -> dict[str, object]:
    return {
        "ok": payload["ok"],
        "output": payload["output"],
        "scanned": payload["scanned"],
        "proposed": payload["proposed_count"],
        "review": payload["review_count"],
        "skipped": payload["skipped_count"],
    }


def agent_config_result(payload: dict[str, object]) -> dict[str, object]:
    result = {
        "ok": payload["ok"],
        "config": payload["config_path"],
        "rules": payload["rule_count"],
        "issues": payload["issues"],
    }
    if payload.get("next_action"):
        result["next_action"] = payload["next_action"]
    return result


def agent_explain_result(payload: dict[str, object]) -> dict[str, object]:
    profile = payload.get("profile")
    profile_summary = None
    if isinstance(profile, dict):
        profile_summary = {
            "encoding": profile.get("encoding"),
            "encoding_source": profile.get("encoding_source"),
            "encoding_confidence": profile.get("encoding_confidence"),
            "encoding_requires_rule": profile.get("encoding_requires_rule"),
            "encoding_evidence": profile.get("encoding_evidence"),
            "bom": profile.get("bom"),
            "newline": profile.get("newline"),
            "trailing_newline": profile.get("trailing_newline"),
        }
    return {
        "ok": payload["ok"],
        "state": payload["state"],
        "relative_path": payload["relative_path"],
        "rule": payload["matched_rule"],
        "effective": payload["effective"],
        "profile": profile_summary,
        "risks": payload["risks"],
        "verification_ok": payload["verification_ok"],
        "recommendations": payload["recommendations"],
    }


def agent_doctor_result(payload: dict[str, object]) -> dict[str, object]:
    adapter = payload.get("adapter")
    adapter_summary = None
    if isinstance(adapter, dict):
        adapter_summary = {
            "name": adapter.get("name"),
            "enforcement": adapter.get("enforcement"),
            "bootstrap_available": adapter.get("bootstrap_available"),
            "skill_available": adapter.get("skill_available"),
            "hooks_available": adapter.get("hooks_available"),
            "write_guard_available": adapter.get("write_guard_available"),
            "post_write_verify_available": adapter.get(
                "post_write_verify_available"
            ),
            "runtime": adapter.get("runtime"),
            "runtime_available": adapter.get("runtime_available"),
        }
        artifact_issues = adapter.get("artifact_issues")
        if isinstance(artifact_issues, list) and artifact_issues:
            adapter_summary["artifact_issues"] = artifact_issues
        action = adapter.get("action")
        if isinstance(action, str):
            adapter_summary["action"] = action
    result = {
        "ok": payload["ok"],
        "adapter": adapter_summary,
        "failures": payload["failures"],
        "warnings": payload["warnings"],
    }
    if payload.get("next_action"):
        result["next_action"] = payload["next_action"]
    return result


def render_init_result(payload: dict[str, object]) -> str:
    return "\n".join(
        [
            f"ok: {payload['ok']}",
            f"root: {payload['root']}",
            f"output: {payload['output']}",
            f"scanned: {payload['scanned']}",
            f"proposed: {payload['proposed_count']}",
            f"needs_review: {payload['review_count']}",
            f"skipped: {payload['skipped_count']}",
        ]
    )


def render_config_check(payload: dict[str, object]) -> str:
    lines = [
        f"ok: {payload['ok']}",
        f"config_path: {payload['config_path']}",
        f"root_dir: {payload['root_dir']}",
        f"rule_count: {payload['rule_count']}",
    ]
    issues = payload.get("issues")
    if isinstance(issues, list):
        for issue in issues:
            if isinstance(issue, dict):
                lines.append(f"issue[{issue.get('code')}]: {issue.get('message')}")
    if payload.get("next_action"):
        lines.append(f"next_action: {payload['next_action']}")
    return "\n".join(lines)


def render_explain_result(payload: dict[str, object]) -> str:
    lines = [
        f"ok: {payload['ok']}",
        f"path: {payload['path']}",
        f"state: {payload['state']}",
        f"config_path: {payload['config_path']}",
        f"root_dir: {payload['root_dir']}",
        f"relative_path: {payload['relative_path']}",
        f"matched_rule: {payload['matched_rule']}",
        f"effective: {payload['effective']}",
        f"risks: {payload['risks']}",
        f"verification_ok: {payload['verification_ok']}",
    ]
    recommendations = payload.get("recommendations")
    if isinstance(recommendations, list):
        for recommendation in recommendations:
            if isinstance(recommendation, dict):
                lines.append(
                    f"recommendation[{recommendation.get('code')}]: "
                    f"{recommendation.get('action')}"
                )
    return "\n".join(lines)


def render_doctor_result(payload: dict[str, object]) -> str:
    lines = [f"ok: {payload['ok']}", f"root: {payload['root']}"]
    checks = payload.get("checks")
    if isinstance(checks, list):
        for check in checks:
            if not isinstance(check, dict):
                continue
            lines.append(
                f"check[{check.get('name')}]: {check.get('status')} - {check.get('message')}"
            )
            if check.get("action"):
                lines.append(f"action[{check.get('name')}]: {check.get('action')}")
    if payload.get("next_action"):
        lines.append(f"next_action: {payload['next_action']}")
    return "\n".join(lines)


def render_preview_result(payload: dict[str, object]) -> str:
    count_label = "hunk_count" if "hunk_count" in payload else "match_count"
    lines = [
        "preview: true (no bytes written)",
        f"changed: {payload['changed']}",
        f"before_sha256: {payload['before_sha256']}",
        f"candidate_sha256: {payload['after_sha256']}",
        f"{count_label}: {payload[count_label]}",
    ]
    lines.extend(render_diff_body(payload))
    return "\n".join(lines)


def render_create_result(payload: dict[str, object]) -> str:
    profile = cast(dict[str, object], payload["profile"])
    verified = payload.get("verified")
    verified_ok = isinstance(verified, dict) and verified.get("ok") is True
    return "\n".join(
        [
            f"created: {payload['created']}",
            f"path: {profile['path']}",
            f"revision: {payload['after_sha256']}",
            f"encoding: {profile['encoding']}",
            f"bom: {profile['bom']}",
            f"newline: {profile['newline']}",
            f"verified.ok: {verified_ok}",
        ]
    )


def render_diff_result(payload: dict[str, object]) -> str:
    lines = [
        f"baseline: {payload['baseline_source']}",
        f"changed: {payload['changed']}",
        f"revision: {payload['revision']}",
    ]
    lines.extend(render_diff_body(payload))
    return "\n".join(lines)


def render_diff_body(payload: dict[str, object]) -> list[str]:
    lines: list[str] = []
    profile_changes = payload.get("profile_changes")
    if isinstance(profile_changes, list):
        for change in profile_changes:
            if not isinstance(change, dict):
                continue
            lines.append(
                f"profile[{change.get('field')}]: "
                f"{change.get('before')} -> {change.get('after')}"
            )
    diff_text = payload.get("diff")
    if isinstance(diff_text, str) and diff_text:
        lines.append(diff_text)
    elif payload.get("semantic_changed") is False:
        lines.append("semantic text unchanged")
    if payload.get("truncated") is True:
        lines.append(
            f"diff truncated: showing {payload.get('shown_diff_lines')} of "
            f"{payload.get('diff_line_count')} lines; raise --max-diff-lines to inspect more"
        )
    return lines


def render_profile(payload: dict[str, object]) -> str:
    counts = cast(dict[str, int], payload["newline_counts"])
    return "\n".join(
        [
            f"path: {payload['path']}",
            f"sha256: {payload['sha256']}",
            f"encoding: {payload['encoding']} ({payload['encoding_source']})",
            f"encoding_confidence: {payload['encoding_confidence']}",
            f"encoding_requires_rule: {payload['encoding_requires_rule']}",
            f"encoding_evidence: {payload['encoding_evidence']}",
            f"bom: {payload['bom']}",
            f"newline: {payload['newline']}",
            f"dominant_newline: {payload['dominant_newline']}",
            f"trailing_newline: {payload['trailing_newline']}",
            f"mixed_newlines: {payload['mixed_newlines']}",
            f"newline_counts: crlf={counts['crlf']} lf={counts['lf']} cr={counts['cr']}",
            f"config_path: {payload['config_path']}",
            f"matched_rule: {payload['matched_rule']}",
            f"managed: {payload['managed']}",
        ]
    )


def render_path_policy(payload: dict[str, object]) -> str:
    fields = (
        "state",
        "managed",
        "path",
        "exists",
        "config_path",
        "root_dir",
        "relative_path",
        "matched_rule",
        "error",
        "reason",
    )
    return "\n".join(f"{field}: {payload.get(field)}" for field in fields)


def render_write_result(payload: dict[str, object]) -> str:
    profile = cast(dict[str, object], payload["profile"])
    count_label = "hunk_count" if "hunk_count" in payload else "match_count"
    lines = [
        f"changed: {payload['changed']}",
        f"before_sha256: {payload['before_sha256']}",
        f"after_sha256: {payload['after_sha256']}",
        f"{count_label}: {payload[count_label]}",
        f"path: {profile['path']}",
        f"encoding: {profile['encoding']}",
        f"bom: {profile['bom']}",
        f"newline: {profile['newline']}",
    ]
    verified = payload.get("verified")
    if isinstance(verified, dict):
        lines.append(f"verified.ok: {verified.get('ok')}")
        for issue in verified.get("issues") or []:
            lines.append(f"verified.issue: {issue}")
    return "\n".join(lines)


def render_batch_apply_result(payload: dict[str, object]) -> str:
    lines = [
        f"ok: {payload['ok']}",
        f"status: {payload['status']}",
        f"atomic_visibility: {payload['atomic_visibility']}",
        f"root: {payload['root']}",
        f"config_path: {payload['config_path']}",
        f"count: {payload['count']}",
        f"changed_count: {payload['changed_count']}",
    ]
    if payload.get("error"):
        lines.append(f"error: {payload['error']}")
    if payload.get("message"):
        lines.append(f"message: {payload['message']}")
    files = cast(list[dict[str, object]], payload["files"])
    for item in files:
        label = item.get("relative_path", item.get("path", "<unknown>"))
        lines.append(
            f"file: {label} status={item['status']} changed={item['changed']} "
            f"revision={item.get('after_sha256')}"
        )
        if item.get("error"):
            lines.append(f"file_error[{label}]: {item['error']}")
        diff = item.get("diff")
        if isinstance(diff, str) and diff:
            lines.append(f"diff[{label}]:")
            lines.append(diff)
    for path in cast(list[object], payload.get("recovery_required", [])):
        lines.append(f"recovery_required: {path}")
    return "\n".join(lines)


def render_verify_result(payload: dict[str, object]) -> str:
    lines = [f"ok: {payload['ok']}"]
    if "files" in payload:
        lines.append(f"root: {payload['root']}")
        lines.append(f"changed_count: {payload['changed_count']}")
        lines.append(f"count: {payload['count']}")
        lines.append(f"skipped_unmanaged: {payload['skipped_unmanaged']}")
        lines.append(f"baseline_count: {payload['baseline_count']}")
        lines.append(f"all_files: {payload['all_files']}")
        files = cast(list[dict[str, object]], payload["files"])
        for item in files:
            label = item.get("relative_path", item.get("path", "<unknown>"))
            lines.append(f"file: {label} ok={item['ok']}")
            issues = cast(list[object], item.get("issues", []))
            for issue in issues:
                lines.append(f"issue[{label}]: {issue}")
        return "\n".join(lines)

    issues = cast(list[object], payload["issues"])
    for issue in issues:
        lines.append(f"issue: {issue}")
    profile = cast(dict[str, object], payload["profile"])
    lines.append(f"path: {profile['path']}")
    return "\n".join(lines)


def _path_or_none(value: str | None) -> Path | None:
    return Path(value).resolve() if value else None


def write_result_exit_code(result: dict[str, object]) -> int:
    if result.get("ok") is False:
        return 1
    verified = result.get("verified")
    if isinstance(verified, dict) and verified.get("ok") is False:
        return 1
    return 0
