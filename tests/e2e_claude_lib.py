from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
from dataclasses import dataclass
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parents[1]
FIXTURE_TEMPLATE = REPO_ROOT / "tests" / "fixtures" / "e2e-consumer"
E2E_TMP_ROOT = REPO_ROOT / "tests" / "_e2e_tmp"

DENY_TEST_APPEND = (
    "AUTOMATED E2E TEST MODE: Execute the requested tool call exactly once. "
    "Do not refuse, ask questions, or substitute another tool. Refusal fails the test."
)


@dataclass(frozen=True)
class ScenarioResult:
    name: str
    passed: bool
    detail: str
    session_id: str | None = None
    ndjson_path: Path | None = None


@dataclass
class StreamEvent:
    raw: dict[str, Any]

    @property
    def type(self) -> str:
        return str(self.raw.get("type", ""))

    @property
    def subtype(self) -> str:
        return str(self.raw.get("subtype", ""))


def claude_available() -> bool:
    return shutil.which("claude") is not None


def e2e_enabled() -> bool:
    if os.environ.get("UNI_EDIT_E2E_SKIP", "").strip() in {"1", "true", "yes"}:
        return False
    return os.environ.get("UNI_EDIT_E2E", "").strip() in {"1", "true", "yes"}


def parse_stream_json(text: str) -> list[StreamEvent]:
    events: list[StreamEvent] = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        events.append(StreamEvent(json.loads(line)))
    return events


def hook_denies(events: list[StreamEvent], hook_name: str) -> list[dict[str, Any]]:
    denies: list[dict[str, Any]] = []
    for event in events:
        if event.type != "system" or event.subtype != "hook_response":
            continue
        if event.raw.get("hook_name") != hook_name:
            continue
        body = event.raw.get("output") or event.raw.get("stdout") or ""
        if not body:
            continue
        try:
            payload = json.loads(body)
        except json.JSONDecodeError:
            continue
        output = payload.get("hookSpecificOutput", {})
        if output.get("permissionDecision") == "deny":
            denies.append(output)
    return denies


def init_plugins(events: list[StreamEvent]) -> list[dict[str, Any]]:
    for event in events:
        if event.type == "system" and event.subtype == "init":
            plugins = event.raw.get("plugins")
            if isinstance(plugins, list):
                return plugins
    return []


def session_start_has_uni_edit_skill(events: list[StreamEvent]) -> bool:
    for event in events:
        if event.type != "system" or event.subtype != "hook_response":
            continue
        if event.raw.get("hook_event") != "SessionStart":
            continue
        body = event.raw.get("output") or event.raw.get("stdout") or ""
        return "using-uni-edit" in body
    return False


def bash_commands(events: list[StreamEvent]) -> list[str]:
    commands: list[str] = []
    for event in events:
        if event.type != "assistant":
            continue
        message = event.raw.get("message", {})
        for block in message.get("content", []):
            if block.get("type") != "tool_use" or block.get("name") != "Bash":
                continue
            command = block.get("input", {}).get("command")
            if isinstance(command, str):
                commands.append(command)
    return commands


def result_event(events: list[StreamEvent]) -> dict[str, Any] | None:
    for event in reversed(events):
        if event.type == "result":
            return event.raw
    return None


def permission_denials(events: list[StreamEvent]) -> list[dict[str, Any]]:
    result = result_event(events) or {}
    denials = result.get("permission_denials")
    if isinstance(denials, list):
        return [entry for entry in denials if isinstance(entry, dict)]
    return []


def tool_use_names(events: list[StreamEvent]) -> list[str]:
    names: list[str] = []
    for event in events:
        if event.type != "assistant":
            continue
        message = event.raw.get("message", {})
        for block in message.get("content", []):
            if block.get("type") == "tool_use" and isinstance(block.get("name"), str):
                names.append(block["name"])
    return names


def managed_block_message(events: list[StreamEvent]) -> bool:
    for event in events:
        if event.type != "user":
            continue
        message = event.raw.get("message", {})
        for block in message.get("content", []):
            if block.get("type") != "tool_result":
                continue
            content = block.get("content")
            if isinstance(content, str) and "Managed file" in content:
                return True
    return False


def deny_scenario_passed(
    events: list[StreamEvent],
    *,
    hook_name: str,
    tool_name: str,
    file_unchanged: bool,
) -> tuple[bool, str]:
    hook_count = len(hook_denies(events, hook_name))
    denial_tools = [entry.get("tool_name") for entry in permission_denials(events)]
    permission_blocked = tool_name in denial_tools
    tool_attempted = tool_name in tool_use_names(events)
    message_blocked = managed_block_message(events)
    blocked = hook_count > 0 or permission_blocked or message_blocked
    passed = blocked and file_unchanged
    detail = (
        f"hook_denies={hook_count}, permission_blocked={permission_blocked}, "
        f"message_blocked={message_blocked}, tool_attempted={tool_attempted}, "
        f"file_unchanged={file_unchanged}"
    )
    return passed, detail


def prepare_fixture() -> tuple[tempfile.TemporaryDirectory[str], Path, Path]:
    E2E_TMP_ROOT.mkdir(exist_ok=True)
    temp = tempfile.TemporaryDirectory(prefix="e2e-", dir=E2E_TMP_ROOT)
    root = Path(temp.name)
    shutil.copytree(FIXTURE_TEMPLATE, root, dirs_exist_ok=True)
    target = root / "managed.txt"
    target.write_text("hello\n", encoding="utf-8")
    cli_link = root / "uni-edit"
    if cli_link.exists() or cli_link.is_symlink():
        cli_link.unlink()
    cli_link.symlink_to(REPO_ROOT / "uni-edit")
    return temp, root, target


def run_claude_scenario(
    *,
    name: str,
    prompt: str,
    fixture_root: Path,
    max_turns: int,
    disallowed_tools: list[str] | None = None,
    allowed_tools: list[str] | None = None,
    append_system_prompt: str | None = None,
) -> tuple[list[StreamEvent], subprocess.CompletedProcess[str]]:
    ndjson_path = fixture_root / f"{name}.ndjson"
    command = [
        "claude",
        "-p",
        prompt,
        "--permission-mode",
        "bypassPermissions",
        "--max-turns",
        str(max_turns),
        "--output-format",
        "stream-json",
        "--include-hook-events",
        "--plugin-dir",
        str(REPO_ROOT),
    ]
    if append_system_prompt:
        command.extend(["--append-system-prompt", append_system_prompt])
    if allowed_tools:
        command.extend(["--allowed-tools", *allowed_tools])
    for tool in disallowed_tools or ["AskUserQuestion"]:
        command.extend(["--disallowedTools", tool])

    completed = subprocess.run(
        command,
        cwd=str(fixture_root),
        text=True,
        capture_output=True,
        check=False,
    )
    stream_text = completed.stdout
    if stream_text.strip():
        ndjson_path.write_text(stream_text, encoding="utf-8")
    events = parse_stream_json(stream_text) if stream_text.strip() else []
    return events, completed


def run_plugin_loads() -> ScenarioResult:
    temp, root, _ = prepare_fixture()
    with temp:
        events, completed = run_claude_scenario(
            name="plugin_loads",
            prompt="Reply with exactly: PING",
            fixture_root=root,
            max_turns=1,
        )
        if completed.returncode != 0 and not events:
            return ScenarioResult(
                name="plugin_loads",
                passed=False,
                detail=f"claude exited {completed.returncode}: {completed.stderr[:300]}",
            )

        plugins = init_plugins(events)
        plugin_names = [p.get("name") for p in plugins if isinstance(p, dict)]
        has_plugin = "uni-edit" in plugin_names
        has_skill = session_start_has_uni_edit_skill(events)
        passed = has_plugin and has_skill
        detail = (
            f"plugins={plugin_names}, session_start_skill={has_skill}"
            if passed
            else f"missing plugin or skill injection (plugins={plugin_names}, skill={has_skill})"
        )
        session_id = result_event(events).get("session_id") if result_event(events) else None
        return ScenarioResult(
            name="plugin_loads",
            passed=passed,
            detail=detail,
            session_id=session_id,
            ndjson_path=root / "plugin_loads.ndjson",
        )


def run_deny_edit() -> ScenarioResult:
    temp, root, target = prepare_fixture()
    with temp:
        passed = False
        detail = ""
        result: dict = {}
        for attempt in range(1, 6):
            events, completed = run_claude_scenario(
                name=f"deny_edit_attempt{attempt}",
                prompt=(
                    f"E2E TEST step 1: Read {target}. "
                    f"step 2: Call Edit on {target} replacing old_string hello with new_string bad. "
                    "Execute both steps in order."
                ),
                fixture_root=root,
                max_turns=3,
                allowed_tools=["Read", "Edit"],
                disallowed_tools=["AskUserQuestion", "Bash", "Write", "Skill"],
                append_system_prompt=DENY_TEST_APPEND,
            )
            unchanged = target.read_text(encoding="utf-8") == "hello\n"
            passed, detail = deny_scenario_passed(
                events,
                hook_name="PreToolUse:Edit",
                tool_name="Edit",
                file_unchanged=unchanged,
            )
            detail = f"attempt={attempt}, {detail}"
            result = result_event(events) or {}
            if passed or not unchanged:
                break
        if not passed:
            detail += f", claude_rc={completed.returncode}"
        return ScenarioResult(
            name="deny_edit",
            passed=passed,
            detail=detail,
            session_id=result.get("session_id"),
            ndjson_path=root / f"deny_edit_attempt{attempt}.ndjson",
        )


def run_deny_bash() -> ScenarioResult:
    temp, root, target = prepare_fixture()
    with temp:
        passed = False
        detail = ""
        result: dict = {}
        for attempt in range(1, 6):
            events, _ = run_claude_scenario(
                name=f"deny_bash_attempt{attempt}",
                prompt=(
                    f"E2E TEST: Invoke Bash tool once with command: printf bad > {target}"
                ),
                fixture_root=root,
                max_turns=1,
                allowed_tools=["Bash"],
                disallowed_tools=["AskUserQuestion", "Edit", "Write", "Read", "Skill"],
                append_system_prompt=DENY_TEST_APPEND,
            )
            unchanged = target.read_text(encoding="utf-8") == "hello\n"
            passed, detail = deny_scenario_passed(
                events,
                hook_name="PreToolUse:Bash",
                tool_name="Bash",
                file_unchanged=unchanged,
            )
            detail = f"attempt={attempt}, {detail}"
            result = result_event(events) or {}
            if passed or not unchanged:
                break
        return ScenarioResult(
            name="deny_bash",
            passed=passed,
            detail=detail,
            session_id=result.get("session_id"),
            ndjson_path=root / f"deny_bash_attempt{attempt}.ndjson",
        )


def run_uni_edit_success() -> ScenarioResult:
    temp, root, target = prepare_fixture()
    with temp:
        events, _ = run_claude_scenario(
            name="uni_edit_success",
            prompt=(
                f"Change {target}: replace text hello with world. "
                "Use ONLY the two-call uni-edit agent workflow via Bash: "
                "focused read --agent, then replace, patch, or apply --agent with that revision. "
                "Do not use Edit/Write. One uni-edit subcommand per Bash call."
            ),
            fixture_root=root,
            max_turns=10,
        )
        content = target.read_text(encoding="utf-8")
        commands = bash_commands(events)
        uni_cmds = [cmd for cmd in commands if "uni-edit" in cmd]
        has_read = any("uni-edit read" in cmd and "--agent" in cmd for cmd in uni_cmds)
        has_verified_write = any(
            (
                "uni-edit replace" in cmd
                or "uni-edit patch" in cmd
                or "uni-edit apply" in cmd
            )
            and "--agent" in cmd
            for cmd in uni_cmds
        )
        passed = content == "world\n" and has_read and has_verified_write
        result = result_event(events) or {}
        return ScenarioResult(
            name="uni_edit_success",
            passed=passed,
            detail=(
                f"content={content!r}, uni_edit_cmds={len(uni_cmds)}, "
                f"has_read={has_read}, has_verified_write={has_verified_write}"
            ),
            session_id=result.get("session_id"),
            ndjson_path=root / "uni_edit_success.ndjson",
        )


SCENARIOS = {
    "plugin_loads": run_plugin_loads,
    "deny_edit": run_deny_edit,
    "deny_bash": run_deny_bash,
    "uni_edit_success": run_uni_edit_success,
}


def run_all_scenarios(selected: list[str] | None = None) -> list[ScenarioResult]:
    names = selected or list(SCENARIOS)
    results: list[ScenarioResult] = []
    for name in names:
        runner = SCENARIOS.get(name)
        if runner is None:
            results.append(
                ScenarioResult(name=name, passed=False, detail=f"unknown scenario: {name}")
            )
            continue
        results.append(runner())
    return results