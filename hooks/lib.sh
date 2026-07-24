#!/usr/bin/env bash

_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_REPO_ROOT="$(cd "${_LIB_DIR}/.." && pwd)"

DENY_WORKFLOW_MESSAGE='Managed file: native Edit/Write is disabled. next_action: for an absent path use uni-edit create FILE --content-file - --agent; otherwise use uni-edit read FILE --agent, then replace/patch/apply --agent with revision as expect_hash.'

BASH_DENY_MESSAGE='Managed file: direct shell writes are disabled. next_action: use uni-edit create FILE --content-file - --agent for an absent path; otherwise read FILE --agent, then replace/patch/apply --agent with revision as expect_hash.'

uni_edit_cmd() {
  if [ -n "${CLAUDE_PLUGIN_ROOT:-}" ] && [ -x "${CLAUDE_PLUGIN_ROOT%/}/uni-edit" ]; then
    printf '%s\n' "${CLAUDE_PLUGIN_ROOT%/}/uni-edit"
    return 0
  fi

  if [ -x "${_REPO_ROOT}/uni-edit" ]; then
    printf '%s\n' "${_REPO_ROOT}/uni-edit"
    return 0
  fi

  if command -v uni-edit >/dev/null 2>&1; then
    printf 'uni-edit\n'
    return 0
  fi

  return 1
}

_hook_python() {
  UNI_EDIT_DENY_WORKFLOW_MESSAGE="${DENY_WORKFLOW_MESSAGE}" \
    UNI_EDIT_BASH_DENY_MESSAGE="${BASH_DENY_MESSAGE}" \
    python3 - "$@" <<'PY'
import hashlib
import json
import os
import re
import shlex
import sys
from pathlib import Path


def uni_edit_cmd_paths():
    roots = []
    plugin_root = os.environ.get("CLAUDE_PLUGIN_ROOT", "").strip().rstrip("/")
    repo_root = os.environ.get("UNI_EDIT_REPO_ROOT", "").strip().rstrip("/")
    if plugin_root:
        roots.append(Path(plugin_root) / "uni-edit")
    if repo_root:
        roots.append(Path(repo_root) / "uni-edit")
    return roots


def resolve_uni_edit_cmd():
    for candidate in uni_edit_cmd_paths():
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate)
    return "uni-edit"


_CORE_API = None
_CORE_API_LOADED = False


def load_core_api():
    global _CORE_API, _CORE_API_LOADED
    if _CORE_API_LOADED:
        return _CORE_API
    _CORE_API_LOADED = True
    for root_name in ("CLAUDE_PLUGIN_ROOT", "UNI_EDIT_REPO_ROOT"):
        root = os.environ.get(root_name, "").strip()
        if not root:
            continue
        source_root = Path(root) / "src"
        if source_root.is_dir() and str(source_root) not in sys.path:
            sys.path.insert(0, str(source_root))
    try:
        from uni_edit.core import (
            UniEditError,
            path_policy,
            verify_changed,
            verify_file,
        )
    except ImportError:
        return None
    _CORE_API = {
        "UniEditError": UniEditError,
        "path_policy": path_policy,
        "verify_changed": verify_changed,
        "verify_file": verify_file,
    }
    return _CORE_API


def load_path_policy(file_path: str, cli: str) -> dict | None:
    core = load_core_api()
    if core:
        try:
            return core["path_policy"](Path(file_path))
        except Exception as error:
            return {
                "state": "policy_error",
                "error": getattr(error, "code", "policy_error"),
                "reason": str(error),
            }

    import subprocess

    if not file_path:
        return None
    try:
        completed = subprocess.run(
            [cli, "policy", file_path, "--json"],
            check=False,
            capture_output=True,
            text=True,
        )
    except OSError:
        return None
    try:
        return json.loads(completed.stdout)
    except json.JSONDecodeError:
        return None


def find_config_path(file_path: str) -> Path | None:
    candidate = Path(file_path).expanduser()
    if not candidate.is_absolute():
        candidate = Path.cwd() / candidate
    try:
        resolved = candidate.resolve()
    except OSError:
        resolved = candidate.absolute()
    current = resolved if resolved.is_dir() else resolved.parent
    for directory in (current, *current.parents):
        config_path = directory / ".uni-edit.toml"
        if config_path.is_file():
            return config_path
    return None


def path_policy_state(file_path: str) -> str:
    policy = load_path_policy(file_path, resolve_uni_edit_cmd())
    if policy and policy.get("state") in {"managed", "unmanaged", "policy_error"}:
        return str(policy["state"])
    return "policy_error" if find_config_path(file_path) else "unmanaged"


def is_managed_file(file_path: str) -> bool:
    return path_policy_state(file_path) != "unmanaged"


def parse_hook_input(raw: str) -> dict:
    if not raw.strip():
        return {}
    return json.loads(raw)


def emit_pre_tool_deny(reason: str) -> None:
    payload = {
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }
    }
    print(json.dumps(payload, ensure_ascii=True))


def emit_post_tool_context(context: str) -> None:
    payload = {
        "hookSpecificOutput": {
            "hookEventName": "PostToolUse",
            "additionalContext": context,
        }
    }
    print(json.dumps(payload, ensure_ascii=True))


UNI_EDIT_SUBCOMMANDS = {
    "policy",
    "inspect",
    "read",
    "create",
    "patch",
    "replace",
    "apply",
    "preview",
    "diff",
    "init",
    "config",
    "explain",
    "doctor",
    "verify",
}

WRITE_UTILITIES = {
    "cp",
    "mv",
    "install",
    "truncate",
    "touch",
    "rm",
    "unlink",
    "ln",
    "chmod",
    "chown",
    "chgrp",
    "tee",
    "sponge",
    "rsync",
}


def shell_tokens(command: str) -> list[str]:
    try:
        lexer = shlex.shlex(
            command,
            posix=True,
            punctuation_chars="|&;<>",
        )
        lexer.whitespace_split = True
        lexer.commenters = ""
        return list(lexer)
    except ValueError:
        return []


def heredoc_specs(line: str) -> list[tuple[str, bool, bool]]:
    try:
        lexer = shlex.shlex(
            line,
            posix=False,
            punctuation_chars="|&;<>",
        )
        lexer.whitespace_split = True
        lexer.commenters = ""
        tokens = list(lexer)
    except ValueError:
        return []

    specs: list[tuple[str, bool, bool]] = []
    for index, token in enumerate(tokens[:-1]):
        if token != "<<":
            continue
        delimiter = tokens[index + 1]
        strip_tabs = delimiter.startswith("-")
        if strip_tabs:
            delimiter = delimiter[1:]
        quoted = (
            len(delimiter) >= 2
            and delimiter[0] in {"'", '"'}
            and delimiter[-1] == delimiter[0]
        )
        if quoted:
            delimiter = delimiter[1:-1]
        if delimiter:
            specs.append((delimiter, strip_tabs, quoted))
    return specs


def strip_heredoc_bodies(command: str) -> str:
    lines = command.splitlines()
    retained: list[str] = []
    index = 0
    while index < len(lines):
        line = lines[index]
        retained.append(line)
        specs = heredoc_specs(line)
        index += 1
        for delimiter, strip_tabs, quoted in specs:
            if not quoted:
                return command
            found = False
            while index < len(lines):
                candidate = lines[index].lstrip("\t") if strip_tabs else lines[index]
                index += 1
                if candidate == delimiter:
                    found = True
                    break
            if not found:
                return command
    return "\n".join(retained)


def split_compound_segments(command: str) -> list[str]:
    command = strip_heredoc_bodies(command)
    segments: list[str] = []
    current: list[str] = []
    i = 0
    n = len(command)
    while i < n:
        ch = command[i]
        if ch == "\\" and i + 1 < n:
            current.append(command[i : i + 2])
            i += 2
        elif ch == "'":
            current.append(ch)
            i += 1
            while i < n and command[i] != "'":
                current.append(command[i])
                i += 1
            if i < n:
                current.append(command[i])
                i += 1
        elif ch == '"':
            current.append(ch)
            i += 1
            while i < n and command[i] != '"':
                if command[i] == "\\" and i + 1 < n:
                    current.append(command[i : i + 2])
                    i += 2
                else:
                    current.append(command[i])
                    i += 1
            if i < n:
                current.append(command[i])
                i += 1
        elif ch == "#" and (i == 0 or command[i - 1].isspace()):
            while i < n and command[i] != "\n":
                i += 1
        elif ch in ";&|(){}\n":
            segment = "".join(current).strip()
            if segment:
                segments.append(segment)
            current = []
            i += 1
            if i < n and command[i] == ch and ch in ";&|":
                i += 1
        else:
            current.append(ch)
            i += 1
    segment = "".join(current).strip()
    if segment:
        segments.append(segment)
    return segments


def contains_command_substitution(command: str) -> bool:
    quote = ""
    i = 0
    while i < len(command):
        ch = command[i]
        if ch == "\\" and quote != "'" and i + 1 < len(command):
            i += 2
            continue
        if ch == "'" and quote != '"':
            quote = "" if quote == "'" else "'"
            i += 1
            continue
        if ch == '"' and quote != "'":
            quote = "" if quote == '"' else '"'
            i += 1
            continue
        if quote != "'":
            if ch == "`":
                return True
            if command[i : i + 2] in {"$(", "<(", ">("}:
                return True
        i += 1
    return False


def contains_unquoted_output_redirect(command: str) -> bool:
    quote = ""
    i = 0
    while i < len(command):
        ch = command[i]
        if ch == "\\" and quote != "'" and i + 1 < len(command):
            i += 2
            continue
        if ch == "'" and quote != '"':
            quote = "" if quote == "'" else "'"
            i += 1
            continue
        if ch == '"' and quote != "'":
            quote = "" if quote == '"' else '"'
            i += 1
            continue
        if ch == ">" and not quote:
            return True
        i += 1
    return False


def command_substitution_bodies(command: str) -> list[str]:
    bodies: list[str] = []
    quote = ""
    i = 0
    while i < len(command):
        ch = command[i]
        if ch == "\\" and quote != "'" and i + 1 < len(command):
            i += 2
            continue
        if ch == "'" and quote != '"':
            quote = "" if quote == "'" else "'"
            i += 1
            continue
        if ch == '"' and quote != "'":
            quote = "" if quote == '"' else '"'
            i += 1
            continue
        if quote == "'":
            i += 1
            continue
        if ch == "`":
            end = i + 1
            while end < len(command):
                if command[end] == "\\" and end + 1 < len(command):
                    end += 2
                    continue
                if command[end] == "`":
                    bodies.append(command[i + 1 : end])
                    i = end + 1
                    break
                end += 1
            else:
                i += 1
            continue
        prefix = command[i : i + 2]
        if prefix not in {"$(", "<(", ">("} or command[i : i + 3] == "$((":
            i += 1
            continue
        depth = 1
        nested_quote = ""
        end = i + 2
        while end < len(command):
            nested = command[end]
            if nested == "\\" and nested_quote != "'" and end + 1 < len(command):
                end += 2
                continue
            if nested == "'" and nested_quote != '"':
                nested_quote = "" if nested_quote == "'" else "'"
                end += 1
                continue
            if nested == '"' and nested_quote != "'":
                nested_quote = "" if nested_quote == '"' else '"'
                end += 1
                continue
            if not nested_quote:
                if nested == "(":
                    depth += 1
                elif nested == ")":
                    depth -= 1
                    if depth == 0:
                        bodies.append(command[i + 2 : end])
                        i = end + 1
                        break
            end += 1
        else:
            i += 2
    return bodies


def is_output_redirect_token(token: str) -> bool:
    return (
        ">" in token
        and not token.startswith("<<")
        and all(character in "0123456789&>|" for character in token)
    )


def uni_edit_segment_subcommand(
    segment: str,
    *,
    require_safe: bool,
) -> str | None:
    tokens = shell_tokens(segment)
    if not tokens:
        return None
    index = 0
    while index < len(tokens) and re.fullmatch(
        r"[A-Za-z_][A-Za-z0-9_]*=.*",
        tokens[index],
    ):
        index += 1
    if index + 1 >= len(tokens):
        return None
    executable = Path(tokens[index]).name
    if executable not in {"uni-edit", "uni-edit.py"}:
        return None
    subcommand = tokens[index + 1]
    if subcommand not in UNI_EDIT_SUBCOMMANDS:
        return None
    if require_safe:
        if contains_command_substitution(segment):
            return None
        if contains_unquoted_output_redirect(segment):
            return None
    return subcommand


def contains_uni_edit_invocation(command: str) -> bool:
    return any(
        uni_edit_segment_subcommand(segment, require_safe=False) is not None
        for segment in split_compound_segments(command)
    )


def is_uni_edit_command(command: str) -> bool:
    segments = split_compound_segments(command)
    return bool(segments) and all(
        uni_edit_segment_subcommand(segment, require_safe=True) is not None
        for segment in segments
    )


def is_uni_edit_write_command(command: str) -> bool:
    if not is_uni_edit_command(command):
        return False
    for segment in split_compound_segments(command):
        tokens = shell_tokens(segment)
        subcommand = uni_edit_segment_subcommand(segment, require_safe=True)
        option_tokens = tokens[: tokens.index("--")] if "--" in tokens else tokens
        is_help = any(
            token in {"-h", "--help"} for token in option_tokens
        )
        is_dry_run = (
            subcommand in {"apply", "patch"} and "--dry-run" in option_tokens
        )
        if subcommand in {"create", "patch", "replace", "apply"} and not is_help and not is_dry_run:
            return True
    return False


def bash_should_verify_changed(command: str) -> bool:
    if is_uni_edit_command(command):
        return is_uni_edit_write_command(command)
    return is_uni_edit_write_command(command) or has_write_pattern(command)


def allows_compound_uni_edit(command: str) -> bool:
    if not contains_uni_edit_invocation(command):
        return True
    return is_uni_edit_command(command)


def command_parts(segment: str) -> tuple[str, list[str]]:
    tokens = shell_tokens(segment)
    if not tokens:
        return "", []
    index = 0
    while index < len(tokens) and re.fullmatch(
        r"[A-Za-z_][A-Za-z0-9_]*=.*",
        tokens[index],
    ):
        index += 1
    while index < len(tokens) and Path(tokens[index]).name in {
        "command",
        "builtin",
        "exec",
        "nohup",
    }:
        index += 1
    if index >= len(tokens):
        return "", []
    return Path(tokens[index]).name, tokens[index + 1 :]


def redirect_targets(command: str) -> list[str]:
    targets: list[str] = []
    tokens = shell_tokens(strip_heredoc_bodies(command))
    for index, token in enumerate(tokens[:-1]):
        if not is_output_redirect_token(token):
            continue
        target = tokens[index + 1]
        if target.isdigit() or target in {"-", "/dev/null", "/dev/stdout", "/dev/stderr"}:
            continue
        if target and not any(character in target for character in ";&|<>"):
            targets.append(target)
    return targets


def embedded_shell_commands(command: str) -> list[str]:
    embedded = command_substitution_bodies(command)
    for segment in split_compound_segments(command):
        executable, arguments = command_parts(segment)
        if executable in {"sh", "bash", "dash", "ksh", "zsh"}:
            for index, argument in enumerate(arguments[:-1]):
                if argument == "-c" or (
                    argument.startswith("-") and "c" in argument[1:]
                ):
                    embedded.append(arguments[index + 1])
                    break
        elif executable == "eval" and arguments:
            embedded.append(" ".join(arguments))
    return embedded


def plain_operands(arguments: list[str]) -> list[str]:
    operands: list[str] = []
    skip_redirect_target = False
    options_done = False
    for argument in arguments:
        if skip_redirect_target:
            skip_redirect_target = False
            continue
        if is_output_redirect_token(argument) or argument.startswith("<"):
            skip_redirect_target = True
            continue
        if argument == "--":
            options_done = True
            continue
        if not options_done and argument.startswith("-"):
            continue
        operands.append(argument)
    return operands


def utility_write_targets(executable: str, arguments: list[str]) -> list[str]:
    operands = plain_operands(arguments)
    if executable == "cp":
        for index, argument in enumerate(arguments[:-1]):
            if argument in {"-t", "--target-directory"}:
                return [arguments[index + 1]]
        for argument in arguments:
            if argument.startswith("--target-directory="):
                return [argument.split("=", 1)[1]]
        return operands[-1:] if operands else []
    if executable in {"install", "rsync"}:
        return operands[-1:] if operands else []
    if executable == "mv":
        return operands
    if executable in {
        "truncate",
        "touch",
        "rm",
        "unlink",
        "ln",
        "chmod",
        "chown",
        "chgrp",
        "tee",
        "sponge",
    }:
        return operands
    if executable == "dd":
        return [
            argument.split("=", 1)[1]
            for argument in arguments
            if argument.startswith("of=") and argument != "of=/dev/null"
        ]
    if executable == "sed" and any(
        argument == "-i" or argument.startswith("-i")
        for argument in arguments
    ):
        return operands[1:] if len(operands) > 1 else operands
    if executable == "perl" and any(
        "i" in argument[1:]
        for argument in arguments
        if argument.startswith("-")
    ):
        return [
            argument
            for argument in operands
            if not argument.startswith(("s/", "s\\"))
        ]
    if executable in {"curl", "wget"}:
        targets: list[str] = []
        output_flags = {"-o", "--output", "-O"}
        for index, argument in enumerate(arguments[:-1]):
            if argument in output_flags:
                targets.append(arguments[index + 1])
        for argument in arguments:
            if argument.startswith("--output="):
                targets.append(argument.split("=", 1)[1])
        return targets
    return []


def has_write_pattern(command: str, *, _depth: int = 0) -> bool:
    if _depth > 3:
        return False
    code_patterns = [
        re.compile(r"\bopen\(\s*['\"][^'\"]+['\"]\s*,\s*['\"][^'\"]*[wax+]"),
        re.compile(r"\.write(?:_text|_bytes)?\s*\("),
        re.compile(r"\b(?:write|append)File(?:Sync)?\s*\("),
        re.compile(r"\bcreateWriteStream\s*\("),
        re.compile(r"\bFile\.(?:write|open)\s*\("),
    ]
    if any(pattern.search(command) for pattern in code_patterns):
        return True
    if redirect_targets(command):
        return True
    for segment in split_compound_segments(command):
        executable, arguments = command_parts(segment)
        if executable in WRITE_UTILITIES:
            return True
        if utility_write_targets(executable, arguments):
            return True
    return any(
        has_write_pattern(embedded, _depth=_depth + 1)
        for embedded in embedded_shell_commands(command)
    )


def extract_candidate_paths(command: str, *, _depth: int = 0) -> list[str]:
    paths: list[str] = []

    def add(raw: str) -> None:
        cleaned = raw.strip().strip("\"'`")
        if (
            not cleaned
            or cleaned.startswith("-")
            or cleaned.isdigit()
            or cleaned in {"/dev/null", "/dev/stdout", "/dev/stderr"}
        ):
            return
        paths.append(cleaned)

    for target in redirect_targets(command):
        add(target)

    for segment in split_compound_segments(command):
        executable, arguments = command_parts(segment)
        for target in utility_write_targets(executable, arguments):
            add(target)

    script_path_patterns = [
        re.compile(
            r"\bopen\(\s*['\"]([^'\"]+)['\"]\s*,\s*['\"][^'\"]*[wax+]"
        ),
        re.compile(
            r"\bPath\(\s*['\"]([^'\"]+)['\"]\s*\)\s*\.\s*"
            r"write(?:_text|_bytes)\s*\("
        ),
        re.compile(
            r"\b(?:write|append)File(?:Sync)?\(\s*['\"]([^'\"]+)['\"]"
        ),
        re.compile(r"\bcreateWriteStream\(\s*['\"]([^'\"]+)['\"]"),
        re.compile(r"\bFile\.(?:write|open)\(\s*['\"]([^'\"]+)['\"]"),
    ]
    for pattern in script_path_patterns:
        for match in pattern.finditer(command):
            add(match.group(1))

    if _depth < 3:
        for embedded in embedded_shell_commands(command):
            for target in extract_candidate_paths(embedded, _depth=_depth + 1):
                add(target)

    deduped: list[str] = []
    seen: set[str] = set()
    for path in paths:
        if path not in seen:
            seen.add(path)
            deduped.append(path)
    return deduped


def resolve_candidate_path(raw_path: str, *, require_existing: bool) -> str | None:
    candidate = Path(raw_path).expanduser()
    if not candidate.is_absolute():
        candidate = Path.cwd() / candidate
    try:
        resolved = candidate.resolve()
    except OSError:
        return None
    if require_existing and not resolved.is_file():
        return None
    return str(resolved)


def command_targets_managed_file(command: str) -> bool:
    seen: set[str] = set()
    for raw_path in extract_candidate_paths(command):
        if raw_path in seen:
            continue
        seen.add(raw_path)
        resolved = resolve_candidate_path(raw_path, require_existing=False)
        if resolved and is_managed_file(resolved):
            return True
    return False


def verify_file(cli: str, file_path: str) -> dict | None:
    core = load_core_api()
    if core:
        try:
            return core["verify_file"](Path(file_path))
        except Exception as error:
            return {
                "ok": False,
                "error": getattr(error, "code", "verify_failed"),
                "message": str(error),
                "path": file_path,
            }

    import subprocess

    try:
        completed = subprocess.run(
            [cli, "verify", file_path, "--json"],
            check=False,
            capture_output=True,
            text=True,
        )
    except OSError:
        return None
    output = completed.stdout.strip() or completed.stderr.strip()
    if not output:
        return None
    try:
        result = json.loads(output)
    except json.JSONDecodeError:
        return None
    result.setdefault("path", file_path)
    return result


def verify_changed(cli: str) -> dict | None:
    core = load_core_api()
    if core:
        try:
            return core["verify_changed"](Path.cwd())
        except Exception as error:
            return {
                "ok": False,
                "error": getattr(error, "code", "verify_failed"),
                "message": str(error),
                "files": [],
            }

    import subprocess

    try:
        completed = subprocess.run(
            [cli, "verify", "--changed", "--json"],
            check=False,
            capture_output=True,
            text=True,
        )
    except OSError:
        return None
    if not completed.stdout.strip():
        return None
    try:
        return json.loads(completed.stdout)
    except json.JSONDecodeError:
        return None


def format_verify_issues(result: dict) -> str:
    path = result.get("path") or result.get("profile", {}).get("path") or "unknown"
    issues = result.get("issues") or []
    if not issues and result.get("message"):
        issues = [result["message"]]
    if not issues:
        return ""
    joined = "; ".join(str(item) for item in issues)
    return f"{path}: {joined}"




def session_dedup_key() -> str:
    for name in ("CLAUDE_CODE_SESSION_ID", "CLAUDE_SESSION_ID", "CLAUDE_PROJECT_DIR"):
        value = os.environ.get(name, "").strip()
        if value:
            return value
    return str(Path.cwd())


def dedup_state_path() -> Path:
    digest = hashlib.sha256(session_dedup_key().encode("utf-8")).hexdigest()[:16]
    tmp = os.environ.get("TMPDIR", "/tmp")
    return Path(tmp) / f"uni-edit-verify-dedup-{digest}.txt"


def filter_new_messages(messages: list[str]) -> list[str]:
    if not messages:
        return []
    state_path = dedup_state_path()
    seen: set[str] = set()
    if state_path.is_file():
        seen = {
            line
            for line in state_path.read_text(encoding="utf-8").splitlines()
            if line
        }
    new_messages: list[str] = []
    for message in messages:
        if message in seen:
            continue
        seen.add(message)
        new_messages.append(message)
    if new_messages:
        with state_path.open("a", encoding="utf-8") as handle:
            for message in new_messages:
                handle.write(message + "\n")
    return new_messages


def scoped_managed_issues(result: dict) -> list[str]:
    messages: list[str] = []
    for item in result.get("files", []):
        if item.get("ok"):
            continue
        path = item.get("path") or ""
        if path and is_managed_file(path):
            message = format_verify_issues(item)
            if message:
                messages.append(message)
    return messages


def empty_hook_result() -> None:
    print("{}")


def current_hook_payload() -> dict | None:
    try:
        payload = parse_hook_input(os.environ.get("HOOK_INPUT", ""))
    except (json.JSONDecodeError, TypeError):
        return None
    return payload if isinstance(payload, dict) else None


def hook_tool_input(payload: dict) -> dict:
    tool_input = payload.get("tool_input")
    return tool_input if isinstance(tool_input, dict) else {}


def pre_tool_guard_decision() -> None:
    payload = current_hook_payload()
    if payload is None:
        emit_pre_tool_deny(
            "uni-edit hook could not parse tool input. "
            "next_action: retry the operation or run uni-edit doctor."
        )
        return
    file_path = hook_tool_input(payload).get("file_path")
    if not isinstance(file_path, str) or not file_path:
        empty_hook_result()
        return
    if is_managed_file(file_path):
        emit_pre_tool_deny(os.environ["UNI_EDIT_DENY_WORKFLOW_MESSAGE"])
        return
    empty_hook_result()


def pre_tool_bash_guard_decision() -> None:
    payload = current_hook_payload()
    if payload is None:
        emit_pre_tool_deny(
            "uni-edit hook could not parse Bash input. "
            "next_action: retry the operation or run uni-edit doctor."
        )
        return
    shell_command = hook_tool_input(payload).get("command")
    if not isinstance(shell_command, str) or not shell_command:
        empty_hook_result()
        return
    if contains_uni_edit_invocation(shell_command):
        if not allows_compound_uni_edit(shell_command):
            emit_pre_tool_deny(
                "Unsafe mixed Bash command. next_action: run one uni-edit command, "
                "or chain only uni-edit subcommands without output redirects or substitutions."
            )
            return
        empty_hook_result()
        return
    if not has_write_pattern(shell_command):
        empty_hook_result()
        return
    if command_targets_managed_file(shell_command):
        emit_pre_tool_deny(os.environ["UNI_EDIT_BASH_DENY_MESSAGE"])
        return
    empty_hook_result()


def post_tool_verify_decision() -> None:
    payload = current_hook_payload()
    if payload is None:
        emit_post_tool_context(
            "uni-edit could not parse PostToolUse input. "
            "next_action: run uni-edit verify --changed --agent."
        )
        return
    tool_name = payload.get("tool_name")
    tool_input = hook_tool_input(payload)
    cli = resolve_uni_edit_cmd()

    if tool_name in {"Edit", "Write"}:
        file_path = tool_input.get("file_path")
        if not isinstance(file_path, str) or not file_path or not is_managed_file(file_path):
            empty_hook_result()
            return
        result = verify_file(cli, file_path)
        if result is None:
            emit_post_tool_context(
                "uni-edit verification was unavailable after the write. "
                "next_action: run uni-edit verify FILE --agent."
            )
            return
        if not result.get("ok"):
            report = format_verify_issues(result)
            emit_post_tool_context(
                f"uni-edit verify failed after {tool_name}: {report}. "
                "next_action: re-read the file with --agent and repair through uni-edit."
            )
            return
        empty_hook_result()
        return

    if tool_name == "Bash":
        shell_command = tool_input.get("command")
        if not isinstance(shell_command, str) or not bash_should_verify_changed(shell_command):
            empty_hook_result()
            return
        result = verify_changed(cli)
        if result is None:
            emit_post_tool_context(
                "uni-edit changed-file verification was unavailable. "
                "next_action: run uni-edit verify --changed --agent."
            )
            return
        messages = scoped_managed_issues(result)
        if result.get("ok") is False and not messages:
            fallback = format_verify_issues(result)
            if fallback:
                messages = [fallback]
        messages = filter_new_messages(messages)
        if messages:
            emit_post_tool_context(
                "uni-edit verify found managed-file issues: "
                + " | ".join(messages)
                + ". next_action: re-read affected files with --agent and repair through uni-edit."
            )
            return
    empty_hook_result()


command = sys.argv[1]
if command == "pre_tool_guard_decision":
    pre_tool_guard_decision()
    raise SystemExit(0)
if command == "pre_tool_bash_guard_decision":
    pre_tool_bash_guard_decision()
    raise SystemExit(0)
if command == "post_tool_verify_decision":
    post_tool_verify_decision()
    raise SystemExit(0)
if command == "is_managed_file":
    raise SystemExit(0 if is_managed_file(sys.argv[2]) else 1)
if command == "emit_pre_tool_deny":
    emit_pre_tool_deny(sys.argv[2])
    raise SystemExit(0)
if command == "emit_post_tool_context":
    emit_post_tool_context(sys.argv[2])
    raise SystemExit(0)
if command == "parse_file_path":
    payload = parse_hook_input(os.environ.get("HOOK_INPUT", ""))
    print(payload.get("tool_input", {}).get("file_path", ""))
    raise SystemExit(0)
if command == "parse_tool_name":
    payload = parse_hook_input(os.environ.get("HOOK_INPUT", ""))
    print(payload.get("tool_name", ""))
    raise SystemExit(0)
if command == "parse_command":
    payload = parse_hook_input(os.environ.get("HOOK_INPUT", ""))
    print(payload.get("tool_input", {}).get("command", ""))
    raise SystemExit(0)
if command == "is_uni_edit_command":
    raise SystemExit(0 if is_uni_edit_command(sys.argv[2]) else 1)
if command == "contains_uni_edit_invocation":
    raise SystemExit(0 if contains_uni_edit_invocation(sys.argv[2]) else 1)
if command == "allows_compound_uni_edit":
    raise SystemExit(0 if allows_compound_uni_edit(sys.argv[2]) else 1)
if command == "bash_should_verify_changed":
    raise SystemExit(0 if bash_should_verify_changed(sys.argv[2]) else 1)
if command == "has_write_pattern":
    raise SystemExit(0 if has_write_pattern(sys.argv[2]) else 1)
if command == "command_targets_managed_file":
    raise SystemExit(0 if command_targets_managed_file(sys.argv[2]) else 1)
if command == "verify_file_report":
    cli = resolve_uni_edit_cmd()
    result = verify_file(cli, sys.argv[2])
    if result and not result.get("ok"):
        print(format_verify_issues(result))
    raise SystemExit(0)
if command == "verify_changed_managed_report":
    cli = resolve_uni_edit_cmd()
    result = verify_changed(cli)
    if not result:
        raise SystemExit(0)
    messages = filter_new_messages(scoped_managed_issues(result))
    if messages:
        print("\n".join(messages))
    raise SystemExit(0)
if command == "filter_new_messages_report":
    messages = json.loads(sys.argv[2])
    filtered = filter_new_messages(messages)
    if filtered:
        print("\n".join(filtered))
    raise SystemExit(0)

raise SystemExit(f"unknown lib command: {command}")
PY
}

is_managed_file() {
  UNI_EDIT_REPO_ROOT="${_REPO_ROOT}" _hook_python is_managed_file "$1"
}

emit_pre_tool_deny() {
  _hook_python emit_pre_tool_deny "$1"
}

emit_post_tool_context() {
  _hook_python emit_post_tool_context "$1"
}
