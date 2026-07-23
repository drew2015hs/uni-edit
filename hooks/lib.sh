#!/usr/bin/env bash

_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
_REPO_ROOT="$(cd "${_LIB_DIR}/.." && pwd)"

DENY_WORKFLOW_MESSAGE=$'Managed file. Do not use Edit/Write. Workflow:\n1. uni-edit inspect FILE --json\n2. uni-edit read FILE --json (save sha256)\n3. uni-edit replace/apply with unique anchor text (include surrounding lines) or occurrence, and expect_hash\n4. uni-edit verify FILE --json'

BASH_DENY_MESSAGE=$'Managed file. Do not use direct shell writes. Use uni-edit replace/apply instead. Workflow:\n1. uni-edit inspect FILE --json\n2. uni-edit read FILE --json (save sha256)\n3. uni-edit replace/apply with unique anchor text (include surrounding lines) or occurrence, and expect_hash\n4. uni-edit verify FILE --json'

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
  python3 - "$@" <<'PY'
import hashlib
import json
import os
import re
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


def load_path_policy(file_path: str, cli: str) -> dict | None:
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


def is_uni_edit_command(command: str) -> bool:
    pattern = re.compile(
        r"(?:^|[\s\"'`/])(?:\./)?(?:/?[\w./-]*/)?uni-edit(?:\.py)?\s+"
        r"(?:inspect|read|replace|apply|verify)\b"
    )
    return bool(pattern.search(command))


def is_uni_edit_write_command(command: str) -> bool:
    if re.search(r"(?:--help\b|-h\b)", command):
        return False
    pattern = re.compile(
        r"(?:^|[\s\"'`/])(?:\./)?(?:/?[\w./-]*/)?uni-edit(?:\.py)?\s+"
        r"(?:replace|apply)\b"
    )
    return bool(pattern.search(command))


def bash_should_verify_changed(command: str) -> bool:
    if is_uni_edit_command(command):
        return is_uni_edit_write_command(command)
    return has_write_pattern(command)


def split_compound_segments(command: str) -> list[str]:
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
        elif ch == "&" and i + 1 < n and command[i + 1] == "&":
            segment = "".join(current).strip()
            if segment:
                segments.append(segment)
            current = []
            i += 2
            while i < n and command[i].isspace():
                i += 1
        else:
            current.append(ch)
            i += 1
    segment = "".join(current).strip()
    if segment:
        segments.append(segment)
    return segments


def allows_compound_uni_edit(command: str) -> bool:
    if not is_uni_edit_command(command):
        return True
    segments = split_compound_segments(command)
    if len(segments) <= 1:
        return True
    return all(is_uni_edit_command(segment) for segment in segments)


def _unquoted_mask(command: str) -> str:
    """Return a copy of command with quoted or escaped characters replaced by spaces.

    Single quotes ('...'), double quotes ("..."), and backslash escapes (\\X)
    are treated as literal regions. The returned string preserves length so
    redirect-detection regexes can run against it.
    """
    result = list(command)
    i = 0
    n = len(command)
    while i < n:
        ch = command[i]
        if ch == "\\" and i + 1 < n:
            result[i] = " "
            result[i + 1] = " "
            i += 2
        elif ch == "'":
            result[i] = " "
            i += 1
            while i < n and command[i] != "'":
                result[i] = " "
                i += 1
            if i < n:
                result[i] = " "
                i += 1
        elif ch == '"':
            result[i] = " "
            i += 1
            while i < n and command[i] != '"':
                if command[i] == "\\" and i + 1 < n:
                    result[i] = " "
                    result[i + 1] = " "
                    i += 2
                else:
                    result[i] = " "
                    i += 1
            if i < n:
                result[i] = " "
                i += 1
        else:
            i += 1
    return "".join(result)


def has_write_pattern(command: str) -> bool:
    # Code-level and command-level write calls are matched even inside quoted
    # strings, because the quoted text is often the code/script that performs
    # the write (e.g., python -c 'open("f","w")...' or bash -c '... | tee f').
    code_patterns = [
        re.compile(r"\bsed\s+(?:-[^\s|;&]+\s+)*-i\S*"),
        re.compile(r"\bperl\s+(?:-[^\s|;&]+\s+)*-p\s*i"),
        re.compile(r"\bperl\s+-pi"),
        re.compile(r"\btee\s+"),
        re.compile(r"open\([^)]*['\"]w"),
        re.compile(r"\.write(?:_text|_bytes)?\s*\("),
    ]
    if any(pattern.search(command) for pattern in code_patterns):
        return True

    # Shell-level redirect operators are only matched in unquoted regions.
    # This prevents false positives such as angle brackets in git commit messages.
    unquoted = _unquoted_mask(command)
    redirect_patterns = [
        re.compile(r">>"),
        re.compile(r"(?<![0-9&<])(?<![<>])>(?![=>&-])"),
    ]
    return any(pattern.search(unquoted) for pattern in redirect_patterns)


def looks_like_sed_script(token: str) -> bool:
    stripped = token.strip("\"'`")
    return stripped.startswith(("s/", "y/", "s\\", "/"))


def extract_candidate_paths(command: str) -> list[str]:
    paths: list[str] = []

    def add(raw: str) -> None:
        cleaned = raw.strip().strip("\"'`")
        if not cleaned or cleaned.startswith("-"):
            return
        if (
            "/" in cleaned
            or cleaned.startswith(".")
            or re.search(r"\.[A-Za-z0-9]+$", cleaned)
        ):
            paths.append(cleaned)

    for match in re.finditer(r">>?\s*([^\s|;&]+)", command):
        add(match.group(1))
    for match in re.finditer(r"\btee\s+(?:-a\s+)?([^|;&\s]+)", command):
        add(match.group(1))

    tokens = re.split(r"\s+", command.strip())
    for index, token in enumerate(tokens):
        if token in {">", ">>"} and index + 1 < len(tokens):
            add(tokens[index + 1])
        if token == "sed" or token.endswith("/sed"):
            if any(
                part == "-i" or part.startswith("-i") or part.startswith("-ibak")
                for part in tokens[index + 1 :]
            ):
                for part in tokens[index + 1 :]:
                    if part.startswith("-"):
                        continue
                    if looks_like_sed_script(part):
                        continue
                    add(part)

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
    explicit_candidates = extract_candidate_paths(command)
    fallback_candidates = [
        token.strip("\"'`")
        for token in re.split(r"\s+", command.strip())
        if token.strip("\"'`")
    ]
    seen: set[str] = set()
    for candidates, require_existing in (
        (explicit_candidates, False),
        (fallback_candidates, True),
    ):
        for raw_path in candidates:
            if raw_path in seen:
                continue
            seen.add(raw_path)
            resolved = resolve_candidate_path(raw_path, require_existing=require_existing)
            if resolved and is_managed_file(resolved):
                return True
    return False


def verify_file(cli: str, file_path: str) -> dict | None:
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


command = sys.argv[1]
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
