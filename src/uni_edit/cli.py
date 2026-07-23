from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys

from .core import (
    UniEditError,
    apply_spec,
    apply_spec_text,
    format_numbered_lines,
    inspect_file,
    parse_line_range,
    path_policy,
    profile_field_value,
    read_file,
    replace_in_file,
    verify_changed,
    verify_file,
)


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)

    try:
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
            line_start = line_end = None
            if args.lines:
                line_start, line_end = parse_line_range(args.lines)
            result = read_file(
                Path(args.file),
                config_path=_path_or_none(args.config),
                line_start=line_start,
                line_end=line_end,
            )
            if args.agent:
                print_json(agent_read_result(result), compact=True)
            elif args.json:
                print_json(result)
            elif line_start is not None and line_end is not None:
                sys.stdout.write(format_numbered_lines(result["lines"]))  # type: ignore[arg-type]
            else:
                sys.stdout.write(result["text"])
            return 0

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

        if args.command == "apply":
            if args.spec == "-":
                result = apply_spec_text(
                    sys.stdin.read(),
                    config_path=_path_or_none(args.config),
                    require_hash=args.require_hash,
                    auto_verify=True,
                )
            else:
                result = apply_spec(
                    Path(args.spec),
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
        payload = {
            "ok": False,
            "error": error.code,
            "message": str(error),
            "next_action": error_next_action(error.code),
        }
        if getattr(args, "agent", False):
            print_json(payload, compact=True, file=sys.stderr)
        elif getattr(args, "json", False):
            print_json(payload, file=sys.stderr)
        else:
            print(f"{error.code}: {error}", file=sys.stderr)
        return 1

    parser.error("unknown command")
    return 2


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="uni-edit")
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
    read_parser.add_argument("file")
    read_parser.add_argument("--config")
    read_parser.add_argument("--lines", help="1-based line range, e.g. 10-20 or 10")
    add_output_arguments(read_parser)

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

    apply_parser = subparsers.add_parser("apply", help="Apply a JSON edit spec")
    apply_parser.add_argument("spec")
    apply_parser.add_argument(
        "--no-require-hash",
        action="store_false",
        dest="require_hash",
        help="Allow hashless specs only for unmanaged paths (default: required)",
    )
    apply_parser.set_defaults(require_hash=True)
    apply_parser.add_argument("--config")
    add_output_arguments(apply_parser)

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


def load_text_arg(direct_value: str | None, file_value: str | None) -> str:
    if direct_value is not None and file_value is not None:
        raise UniEditError("use either the literal value or --*-file, not both", code="invalid_arguments")
    if file_value is not None:
        return Path(file_value).read_text(encoding="utf-8")
    if direct_value is None:
        raise UniEditError("missing required text argument", code="invalid_arguments")
    return direct_value


def add_output_arguments(parser: argparse.ArgumentParser) -> None:
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--json", action="store_true", help="Emit detailed JSON")
    group.add_argument(
        "--agent",
        action="store_true",
        help="Emit compact one-line JSON for agent workflows",
    )


def error_next_action(code: str) -> str:
    if code in {"hash_required", "hash_mismatch", "concurrent_modification"}:
        return "Re-read the target with read --agent, then retry with its new revision."
    if code in {
        "ambiguous_match",
        "occurrence_out_of_range",
        "span_mismatch",
        "span_out_of_range",
        "target_not_found",
    }:
        return "Read a wider focused range with --agent, make the anchor unique, and retry."
    if code in {"invalid_arguments", "invalid_edit", "invalid_spec", "unsupported_edit"}:
        return "Check the command or spec with uni-edit <command> --help, then retry."
    if code in {"invalid_config", "path_outside_root"}:
        return "Run uni-edit policy FILE --json and correct the repository config or path scope."
    return "Retry with --json and inspect the reported file profile or verification issue."


def print_json(
    payload: dict[str, object],
    *,
    compact: bool = False,
    file=None,
) -> None:
    if compact:
        rendered = json.dumps(payload, ensure_ascii=False, separators=(",", ":"))
    else:
        rendered = json.dumps(payload, ensure_ascii=False, indent=2)
    print(rendered, file=file)


def emit(
    payload: dict[str, object],
    as_json: bool,
    renderer,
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


def agent_risk_flags(profile: dict[str, object]) -> list[str]:
    risks: list[str] = []
    encoding = str(profile.get("encoding", "unknown"))
    if encoding not in {"ascii", "utf-8"}:
        risks.append(f"encoding:{encoding}")
    bom = str(profile.get("bom", "none"))
    if bom != "none":
        risks.append(f"bom:{bom}")
    newline = str(profile.get("newline", "none"))
    if newline == "mixed":
        risks.append("mixed_newlines")
    else:
        dominant = str(profile.get("dominant_newline", newline))
        if dominant not in {"lf", "none"}:
            risks.append(f"newline:{dominant}")
    size = profile.get("size")
    if profile.get("trailing_newline") == "none" and isinstance(size, int) and size > 0:
        risks.append("no_trailing_newline")
    if profile.get("ambiguous_encoding") is True:
        risks.append("ambiguous_encoding")
    if profile.get("text_like") is False:
        risks.append("binary_like")
    if profile.get("managed") is False:
        risks.append("unmanaged")
    return risks


def agent_profile_result(payload: dict[str, object]) -> dict[str, object]:
    return {
        "revision": payload["sha256"],
        "size": payload["size"],
        "risks": agent_risk_flags(payload),
    }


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
        "risks": agent_risk_flags(payload),
    }
    if "lines" in payload:
        result["lines"] = payload["lines"]
    else:
        result["text"] = payload["text"]
    return result


def agent_write_result(payload: dict[str, object]) -> dict[str, object]:
    verified = payload.get("verified")
    ok = isinstance(verified, dict) and verified.get("ok") is True
    result = {
        "ok": ok,
        "changed": payload["changed"],
        "revision": payload["after_sha256"],
        "matches": payload["match_count"],
    }
    if isinstance(verified, dict) and verified.get("issues"):
        result["issues"] = verified["issues"]
    return result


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


def render_profile(payload: dict[str, object]) -> str:
    counts = payload["newline_counts"]
    return "\n".join(
        [
            f"path: {payload['path']}",
            f"sha256: {payload['sha256']}",
            f"encoding: {payload['encoding']} ({payload['encoding_source']})",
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
    profile = payload["profile"]
    lines = [
        f"changed: {payload['changed']}",
        f"before_sha256: {payload['before_sha256']}",
        f"after_sha256: {payload['after_sha256']}",
        f"match_count: {payload['match_count']}",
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


def render_verify_result(payload: dict[str, object]) -> str:
    lines = [f"ok: {payload['ok']}"]
    if "files" in payload:
        lines.append(f"root: {payload['root']}")
        lines.append(f"changed_count: {payload['changed_count']}")
        lines.append(f"count: {payload['count']}")
        lines.append(f"skipped_unmanaged: {payload['skipped_unmanaged']}")
        lines.append(f"baseline_count: {payload['baseline_count']}")
        lines.append(f"all_files: {payload['all_files']}")
        for item in payload["files"]:
            label = item.get("relative_path", item.get("path", "<unknown>"))
            lines.append(f"file: {label} ok={item['ok']}")
            for issue in item.get("issues", []):
                lines.append(f"issue[{label}]: {issue}")
        return "\n".join(lines)

    for issue in payload["issues"]:
        lines.append(f"issue: {issue}")
    lines.append(f"path: {payload['profile']['path']}")
    return "\n".join(lines)


def _path_or_none(value: str | None) -> Path | None:
    return Path(value).resolve() if value else None


def write_result_exit_code(result: dict[str, object]) -> int:
    verified = result.get("verified")
    if isinstance(verified, dict) and verified.get("ok") is False:
        return 1
    return 0
