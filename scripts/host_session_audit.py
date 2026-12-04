#!/usr/bin/env python3
"""Host-side session audit for uni-edit (ADR-0078).

Boundary telemetry sees what the server sent. It cannot see a host cutting
a result, an agent unpacking spilled output in a shell, or an agent that
stops calling the tools. This script reads a Devin CLI session store and
prints, per session, counts that expose those effects.

Usage:
    python scripts/host_session_audit.py [--db PATH] [SESSION_ID ...]
    python scripts/host_session_audit.py --self-test

The output holds counts and tool names only - no prompts, file text,
commands, or paths. The store itself is sensitive: it contains complete
conversations. Only the Devin CLI store (`sessions.db`) is understood.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sqlite3
import sys
from collections import Counter
from pathlib import Path

SERVER = "uni-edit"
CUT_MARKERS = ("truncation_notice", "chars truncated")
ICONV = re.compile(r"\biconv\b")
NATIVE_WRITE_TOOLS = {"edit", "write", "apply_patch"}


def default_store() -> Path:
    base = os.environ.get("APPDATA") or str(Path.home() / ".config")
    return Path(base) / "devin" / "cli" / "sessions.db"


def text_of(content: object) -> str:
    return content if isinstance(content, str) else json.dumps(content, ensure_ascii=False)


def audit_session(connection: sqlite3.Connection, session: str) -> dict[str, int]:
    rows = connection.execute(
        "select chat_message from message_nodes where session_id=? order by node_id",
        (session,),
    ).fetchall()
    # The store can hold one assistant message in several nodes; a tool call
    # is counted once, by its id.
    by_id: dict[str, tuple[str, str, dict[str, object]]] = {}
    results: dict[str, str] = {}
    for (raw,) in rows:
        message = json.loads(raw)
        if message.get("role") == "assistant":
            for call in message.get("tool_calls") or []:
                arguments = call.get("arguments") or {}
                call_id = str(call.get("id"))
                by_id.setdefault(call_id, (call_id, str(call.get("name")), arguments))
        elif message.get("role") == "tool":
            results.setdefault(str(message.get("tool_call_id")), text_of(message.get("content")))

    calls = list(by_id.values())
    counts: Counter[str] = Counter()
    last_mcp = -1
    for index, (call_id, name, arguments) in enumerate(calls):
        result = results.get(call_id, "")
        cut = any(marker in result for marker in CUT_MARKERS)
        if name == "mcp_list_tools" and arguments.get("server_name") in (SERVER, None):
            counts["tool_listings"] += 1
            counts["tool_listings_cut"] += int(cut)
        elif name == "mcp_call_tool" and arguments.get("server_name") == SERVER:
            last_mcp = index
            counts["mcp_calls"] += 1
            if result.startswith("MCP tool"):
                counts["mcp_errors"] += 1
            elif cut:
                counts["mcp_results_cut"] += 1
        elif name == "exec":
            command = str(arguments.get("command") or "")
            counts["shell_overflow_reads"] += int("overflows" in command)
            counts["shell_iconv"] += int(bool(ICONV.search(command)))
    for index, (_, name, arguments) in enumerate(calls):
        if index <= last_mcp or last_mcp < 0:
            continue
        counts["native_writes_after_last_mcp"] += int(name in NATIVE_WRITE_TOOLS)
        if name == "exec" and ICONV.search(str(arguments.get("command") or "")):
            counts["shell_iconv_after_last_mcp"] += 1
    counts["tool_calls"] = len(calls)
    counts["calls_after_last_mcp"] = len(calls) - 1 - last_mcp if last_mcp >= 0 else 0
    return dict(counts)


FIELDS = (
    "tool_calls",
    "mcp_calls",
    "mcp_errors",
    "mcp_results_cut",
    "tool_listings",
    "tool_listings_cut",
    "shell_overflow_reads",
    "shell_iconv",
    "calls_after_last_mcp",
    "native_writes_after_last_mcp",
    "shell_iconv_after_last_mcp",
)


def render(session: str, counts: dict[str, int]) -> str:
    parts = [f"{field}={counts.get(field, 0)}" for field in FIELDS]
    return f"{session}: " + " ".join(parts)


def sessions_using_server(connection: sqlite3.Connection) -> list[str]:
    rows = connection.execute(
        "select distinct session_id from message_nodes where chat_message like ? order by session_id",
        (f'%"server_name": "{SERVER}"%',),
    ).fetchall()
    return [str(row[0]) for row in rows]


def self_test() -> None:
    connection = sqlite3.connect(":memory:")
    connection.execute(
        "create table message_nodes (session_id text, node_id integer, chat_message text)"
    )

    def add(node: int, message: dict[str, object]) -> None:
        connection.execute(
            "insert into message_nodes values (?, ?, ?)",
            ("s1", node, json.dumps(message)),
        )

    def call(node: int, call_id: str, name: str, arguments: dict[str, object], result: str) -> None:
        add(node, {"role": "assistant", "tool_calls": [{"id": call_id, "name": name, "arguments": arguments}]})
        add(node + 1, {"role": "tool", "tool_call_id": call_id, "content": result})

    mcp = {"server_name": SERVER, "tool_name": "uni_edit_read"}
    call(1, "a", "mcp_list_tools", {"server_name": SERVER}, "[...] <truncation_notice>")
    call(3, "b", "mcp_call_tool", mcp, "{...} (98 chars truncated)")
    call(5, "c", "exec", {"command": "python show.py devin.exe-overflows/x/content.txt"}, "ok")
    call(7, "d", "mcp_call_tool", mcp, "MCP tool 'uni_edit_batch' returned an error: [...]")
    call(9, "e", "exec", {"command": "iconv -f gbk -t utf-8 a.cpp | sed -n '1,9p'"}, "text")
    call(11, "f", "write", {"file_path": "a.md"}, "ok")
    # The same call stored a second time must not be counted twice.
    call(13, "f", "write", {"file_path": "a.md"}, "ok")
    connection.commit()

    assert sessions_using_server(connection) == ["s1"]
    counts = audit_session(connection, "s1")
    assert counts["tool_calls"] == 6, counts
    assert counts["mcp_calls"] == 2 and counts["mcp_errors"] == 1, counts
    assert counts["mcp_results_cut"] == 1 and counts["tool_listings_cut"] == 1, counts
    assert counts["shell_overflow_reads"] == 1 and counts["shell_iconv"] == 1, counts
    assert counts["calls_after_last_mcp"] == 2, counts
    assert counts["native_writes_after_last_mcp"] == 1, counts
    assert counts["shell_iconv_after_last_mcp"] == 1, counts
    line = render("s1", counts)
    assert "a.cpp" not in line and "iconv -f" not in line, "output is content-free"
    print("host_session_audit self-test PASS")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sessions", nargs="*", help="session ids (default: every session that called the server)")
    parser.add_argument("--db", type=Path, default=None, help="path to the Devin CLI sessions.db")
    parser.add_argument("--self-test", action="store_true", help="run built-in checks")
    args = parser.parse_args(argv)
    if args.self_test:
        self_test()
        return 0
    store = args.db or default_store()
    if not store.is_file():
        print(f"session store not found: {store}", file=sys.stderr)
        return 1
    connection = sqlite3.connect(f"file:{store.as_posix()}?mode=ro", uri=True, timeout=5)
    try:
        sessions = args.sessions or sessions_using_server(connection)
        for session in sessions:
            print(render(session, audit_session(connection, session)))
    finally:
        connection.close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
