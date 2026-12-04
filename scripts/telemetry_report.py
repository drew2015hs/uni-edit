#!/usr/bin/env python3
"""Offline analyzer for uni-edit boundary-tap telemetry (ADR-0067).

Reads the opt-in NDJSON event logs emitted by the typed MCP surface and
renders three report sections:

  1. proof economics - utilization, chain ratio, mechanical re-reads,
     invalid presentations, and the response-byte share proofs occupy;
     these feed the E8 slimming decision rules.
  2. tool health - latency percentiles, error-code distribution, error
     recovery outcomes, truncation rate, and risk-label mix.
  3. agent scorecard - observational per-client comparison with Wilson
     intervals; confounded by workload mix by construction.

Usage:
    python scripts/telemetry_report.py [--plain] LOG_PATH [LOG_PATH...]
    python scripts/telemetry_report.py --self-test

The analyzer is a deterministic pure function over event streams: it
tolerates unknown fields (schema v:1 is additive), skips torn tail lines
left by crashed processes, and aliases client names by default so shared
reports stay anonymous. Logs never contain file text (ADR-0067), so this
report cannot leak content either.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import sys
from collections import Counter, defaultdict
from pathlib import Path

TOKEN_CREDENTIALS = {"selection_token", "candidate_token", "successor_proof"}
WRITE_TOOLS = {
    "uni_edit_create",
    "uni_edit_replace",
    "uni_edit_patch",
    "uni_edit_resolve_patch",
    "uni_edit_apply",
    "uni_edit_batch",
}
READ_TOOLS = {"uni_edit_read"}
RECOVERY_WINDOW = 3
# Results larger than this are cut by at least one host (about 10,000
# characters shown to the model; ADR-0078).
HOST_CUT_BYTES = 9000


_BACKSLASH = chr(92)
_VERBATIM = _BACKSLASH * 2 + "?" + _BACKSLASH
_VERBATIM_UNC = _VERBATIM + "UNC" + _BACKSLASH


def normalize_path(path: object) -> str:
    """One spelling per file: failed calls used to log the raw argument and
    successful ones the Windows verbatim form (ADR-0078)."""
    if not isinstance(path, str) or not path:
        return ""
    text = path
    if text.startswith(_VERBATIM_UNC):
        text = _BACKSLASH * 2 + text[len(_VERBATIM_UNC):]
    elif text.startswith(_VERBATIM):
        text = text[len(_VERBATIM):]
    text = text.replace(_BACKSLASH, "/")
    if len(text) >= 2 and text[1] == ":":
        text = text.lower()
    return text


def load_events(paths: list[Path]) -> list[dict]:
    events: list[dict] = []
    for path in paths:
        try:
            text = path.read_text(encoding="utf-8")
        except OSError:
            continue
        for line in text.splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                event = json.loads(line)
            except json.JSONDecodeError:
                continue
            # Review issue 5: the log FILE is the session identity - one
            # file is one process - so PID reuse and multi-machine log
            # merging can never cross-wire sessions.
            event["_session"] = str(path)
            events.append(event)
    events.sort(key=lambda event: (event.get("ts", 0), event.get("seq", 0)))
    return events


def percentile(values: list[float], fraction: float) -> int:
    if not values:
        return 0
    ordered = sorted(values)
    index = max(0, math.ceil(fraction * len(ordered)) - 1)
    return int(ordered[index])


def wilson(successes: int, total: int, z: float = 1.96) -> tuple[float, float]:
    if total == 0:
        return (0.0, 1.0)
    proportion = successes / total
    denominator = 1 + z * z / total
    centre = (proportion + z * z / (2 * total)) / denominator
    half = (
        z
        * math.sqrt(
            proportion * (1 - proportion) / total + z * z / (4 * total * total)
        )
        / denominator
    )
    return (max(0.0, centre - half), min(1.0, centre + half))


def analyze(events: list[dict]) -> dict:
    # Review issue 5: sessions are keyed by the `_session` identity that
    # load_events stamps from the log file (one file = one process), with a
    # PID-based fallback for events that never passed through a file.
    sessions: dict[str, dict] = {}
    client_by_session: dict[str, str] = {}
    for event in events:
        if event.get("ev") == "session_start":
            session = event.get("_session") or f"pid:{event.get('pid', 0)}"
            client = event.get("client") or {}
            label = event.get("agent_label")
            name = label or f"{client.get('name', 'unknown')} {client.get('version', '')}".strip()
            client_by_session[session] = name
            sessions[session] = {"client": name, "start": event.get("ts", 0)}

    calls = [event for event in events if event.get("ev") == "call"]
    per_tool: dict[str, dict] = defaultdict(
        lambda: {"count": 0, "ok": 0, "durations": []}
    )
    error_codes: Counter = Counter()
    risk_labels: Counter = Counter()
    truncated = 0
    reads_ok = 0
    writes_ok = 0
    chained_writes = 0
    stale_rejections = 0
    write_attempts = 0
    invalid_presentations = 0
    emitted_digests: set[str] = set()
    consumed_digests: set[str] = set()
    proof_bytes = 0
    proof_omitted_reasons: Counter = Counter()
    response_bytes = 0
    mechanical_rereads = 0
    last_write_by_session_path: dict[tuple[str, str], tuple[str, int]] = {}
    calls_by_session: dict[str, list[dict]] = defaultdict(list)
    large_responses = 0
    batch_status: Counter = Counter()
    content_modes: Counter = Counter()
    per_client: dict[str, dict] = defaultdict(
        lambda: {
            "calls": 0,
            "ok": 0,
            "writes_ok": 0,
            "chained_writes": 0,
            "errors": 0,
            "recovered": 0,
            "recoverable": 0,
        }
    )

    for call in calls:
        session = call.get("_session") or f"pid:{call.get('pid', 0)}"
        client = client_by_session.get(session, "unknown")
        calls_by_session[session].append(call)
        tool = call.get("tool", "?")
        ok = bool(call.get("ok"))
        duration = call.get("dur_ms", 0)
        per_tool[tool]["count"] += 1
        per_tool[tool]["durations"].append(duration)
        stats = per_client[client]
        stats["calls"] += 1
        response_bytes += call.get("resp_bytes", 0)
        if ok:
            per_tool[tool]["ok"] += 1
            stats["ok"] += 1
        else:
            stats["errors"] += 1
            error_codes[call.get("error_code", "unknown")] += 1
        if call.get("truncated"):
            truncated += 1
        # wire_bytes is what the host received; older events carry only the
        # logical payload size.
        if call.get("wire_bytes", call.get("resp_bytes", 0)) > HOST_CUT_BYTES:
            large_responses += 1
        if call.get("status"):
            batch_status[str(call["status"])] += 1
        if call.get("content"):
            content_modes[str(call["content"])] += 1
        for label in call.get("risks", []):
            risk_labels[label] += 1
        path = normalize_path(call.get("path"))
        revision = call.get("rev")
        credential = call.get("credential", "none")
        # Review issue 4: a call may emit several credentials at once
        # (successor/selection token plus candidate tokens). New events
        # carry the full `proof_digests` array with summed `proof_bytes`;
        # older events carry a single `proof_emitted` digest.
        digests: list = []
        if isinstance(call.get("proof_digests"), list):
            digests = [str(digest) for digest in call["proof_digests"] if digest]
        elif call.get("proof_emitted"):
            digests = [str(call["proof_emitted"])]
        for digest in digests:
            emitted_digests.add(digest)
        if digests:
            proof_bytes += call.get("proof_bytes", 0)
        if call.get("proof_omitted"):
            proof_omitted_reasons[call["proof_omitted"]] += 1
        if call.get("proof_consumed"):
            consumed_digests.add(call["proof_consumed"])
            if not ok:
                invalid_presentations += 1
        if tool in WRITE_TOOLS:
            # A read-only batch (write_steps == 0) is not a write attempt.
            if tool != "uni_edit_batch" or call.get("write_steps", 1) > 0:
                write_attempts += 1
                if ok:
                    writes_ok += 1
                    stats["writes_ok"] += 1
                    # Server-side batch threading avoids the mechanical
                    # re-read by construction, so a successful batch with at
                    # least one write step counts as chained; legacy events
                    # without write_steps are approximated by any successful
                    # batch call.
                    batch_chained = tool == "uni_edit_batch" and call.get(
                        "write_steps", 1
                    ) > 0
                    if credential in TOKEN_CREDENTIALS or batch_chained:
                        chained_writes += 1
                        stats["chained_writes"] += 1
                    if path and revision:
                        last_write_by_session_path[(session, path)] = (
                            revision,
                            call.get("seq", 0),
                        )
        if tool in READ_TOOLS and ok and path and revision:
            reads_ok += 1
            previous = last_write_by_session_path.get((session, path))
            if previous and previous[0] == revision:
                mechanical_rereads += 1
        if credential != "none" and not ok and call.get("error_code") == "hash_mismatch":
            stale_rejections += 1

    recovered = 0
    recoverable = 0
    sessions_ending_in_error = 0
    for session, session_calls in calls_by_session.items():
        if session_calls and not session_calls[-1].get("ok"):
            sessions_ending_in_error += 1
        for index, call in enumerate(session_calls):
            failed_path = normalize_path(call.get("path"))
            if call.get("ok") or not failed_path:
                continue
            for follower in session_calls[index + 1 : index + 1 + RECOVERY_WINDOW]:
                if normalize_path(follower.get("path")) == failed_path:
                    recoverable += 1
                    if follower.get("ok"):
                        recovered += 1
                    break
    if calls:
        for stats in per_client.values():
            pass

    return {
        "sessions": len(sessions),
        "clients": {
            name: dict(stats) for name, stats in sorted(per_client.items())
        },
        "calls": len(calls),
        "per_tool": {
            tool: {
                "count": data["count"],
                "ok": data["ok"],
                "p50_ms": percentile(data["durations"], 0.50),
                "p95_ms": percentile(data["durations"], 0.95),
            }
            for tool, data in sorted(per_tool.items())
        },
        "error_codes": dict(error_codes),
        "risk_labels": dict(risk_labels),
        "truncated": truncated,
        "reads_ok": reads_ok,
        "writes_ok": writes_ok,
        "write_attempts": write_attempts,
        "chained_writes": chained_writes,
        "stale_rejections": stale_rejections,
        "invalid_presentations": invalid_presentations,
        "proofs_emitted": len(emitted_digests),
        "proofs_consumed": len(consumed_digests & emitted_digests),
        "proof_bytes": proof_bytes,
        "proof_omitted_reasons": dict(proof_omitted_reasons),
        "response_bytes": response_bytes,
        "mechanical_rereads": mechanical_rereads,
        "recovered": recovered,
        "recoverable": recoverable,
        "large_responses": large_responses,
        "batch_status": dict(batch_status),
        "content_modes": dict(content_modes),
        "sessions_with_calls": len(calls_by_session),
        "sessions_ending_in_error": sessions_ending_in_error,
    }


def _ratio(numerator: int, denominator: int) -> str:
    if denominator == 0:
        return "n/a"
    return f"{100 * numerator / denominator:.1f}%"


def _alias(name: str) -> str:
    digest = hashlib.sha256(name.encode("utf-8")).hexdigest()[:8]
    return f"client-{digest}"


def render(report: dict, plain: bool = False) -> str:
    lines: list[str] = []
    lines.append("uni-edit telemetry report")
    lines.append(
        f"sessions={report['sessions']} calls={report['calls']} "
        f"writes_ok={report['writes_ok']} reads_ok={report['reads_ok']}"
    )
    lines.append("")
    lines.append("== Proof economics ==")
    lines.append(
        f"proof utilization      {_ratio(report['proofs_consumed'], report['proofs_emitted'])} "
        f"({report['proofs_consumed']}/{report['proofs_emitted']})"
    )
    lines.append(
        f"chain ratio            {_ratio(report['chained_writes'], report['writes_ok'])} "
        f"({report['chained_writes']}/{report['writes_ok']})"
    )
    lines.append(f"mechanical re-reads    {report['mechanical_rereads']}")
    if report["proof_omitted_reasons"]:
        mix = ", ".join(
            f"{reason}={count}"
            for reason, count in sorted(
                report["proof_omitted_reasons"].items(),
                key=lambda item: -item[1],
            )
        )
        lines.append(f"proof omission reasons {mix}")
    lines.append(
        f"invalid presentations  {report['invalid_presentations']} "
        f"({_ratio(report['invalid_presentations'], report['write_attempts'])} of write attempts)"
    )
    lines.append(
        f"stale rejections       {report['stale_rejections']} "
        f"({_ratio(report['stale_rejections'], report['write_attempts'])} of write attempts)"
    )
    lines.append(
        f"proof byte share       {_ratio(report['proof_bytes'], report['response_bytes'])} "
        f"({report['proof_bytes']}/{report['response_bytes']} bytes)"
    )
    lines.append("")
    lines.append("== Tool health ==")
    for tool, data in report["per_tool"].items():
        lines.append(
            f"{tool:24s} n={data['count']:5d} ok={_ratio(data['ok'], data['count'])} "
            f"p50={data['p50_ms']}ms p95={data['p95_ms']}ms"
        )
    if report["error_codes"]:
        for code, count in sorted(
            report["error_codes"].items(), key=lambda item: -item[1]
        ):
            lines.append(f"error {code:24s} {count}")
    lines.append(
        f"recovery success       {_ratio(report['recovered'], report['recoverable'])} "
        f"({report['recovered']}/{report['recoverable']})"
    )
    lines.append(
        f"truncated responses    {report['truncated']} "
        f"({_ratio(report['truncated'], report['calls'])})"
    )
    lines.append(
        f"responses > {HOST_CUT_BYTES} B     {report['large_responses']} "
        f"({_ratio(report['large_responses'], report['calls'])}; a host that cuts "
        "results near 10,000 characters loses part of each)"
    )
    lines.append(
        f"sessions ending in error {report['sessions_ending_in_error']} "
        f"({_ratio(report['sessions_ending_in_error'], report['sessions_with_calls'])} "
        "of sessions with calls; a possible abandonment signal)"
    )
    for label, key in (("batch failure status", "batch_status"), ("content modes", "content_modes")):
        if report[key]:
            mix = ", ".join(
                f"{name}={count}"
                for name, count in sorted(report[key].items(), key=lambda item: -item[1])
            )
            lines.append(f"{label:22s} {mix}")
    if report["risk_labels"]:
        mix = ", ".join(
            f"{label}={count}"
            for label, count in sorted(
                report["risk_labels"].items(), key=lambda item: -item[1]
            )
        )
        lines.append(f"risk labels            {mix}")
    lines.append("")
    lines.append("== Agent scorecard (observational) ==")
    for raw_name, stats in report["clients"].items():
        shown = raw_name if plain else _alias(raw_name)
        low, high = wilson(stats["ok"], stats["calls"])
        lines.append(
            f"{shown}: calls={stats['calls']} ok={_ratio(stats['ok'], stats['calls'])} "
            f"[{100 * low:.0f}%-{100 * high:.0f}%] errors={stats['errors']} "
            f"chain={_ratio(stats['chained_writes'], stats['writes_ok'])}"
        )
    lines.append(
        "(confounds: workload mix, host config, model behind the client;"
        " causal claims need the phase-3 fixed-task harness)"
    )
    return "\n".join(lines)


def _event(kind: str, **fields) -> dict:
    base = {"v": 1, "ev": kind, "ts": 1700000000000, "seq": fields.pop("seq", 1), "pid": fields.pop("pid", 1)}
    base.update(fields)
    return base


def self_test() -> None:
    events = [
        _event("session_start", seq=1, pid=1, surface="mcp", client={"name": "alpha", "version": "1.0"}),
        _event("call", seq=2, pid=1, tool="uni_edit_read", ok=True, dur_ms=5, path="/w/a.txt", rev="r1",
               credential="none", proof_emitted="aa11", proof_bytes=300, resp_bytes=1000, risks=["unmanaged"]),
        _event("call", seq=3, pid=1, tool="uni_edit_replace", ok=True, dur_ms=7, path="/w/a.txt", rev="r2",
               credential="hash", proof_emitted="bb22", proof_bytes=390, resp_bytes=1500),
        _event("call", seq=4, pid=1, tool="uni_edit_replace", ok=True, dur_ms=6, path="/w/a.txt", rev="r3",
               credential="successor_proof", proof_consumed="bb22", resp_bytes=800),
        _event("call", seq=5, pid=1, tool="uni_edit_replace", ok=False, dur_ms=4, path="/w/a.txt",
               credential="hash", error_code="hash_mismatch", resp_bytes=300),
        _event("call", seq=6, pid=1, tool="uni_edit_read", ok=True, dur_ms=5, path="/w/a.txt", rev="r3",
               credential="none", resp_bytes=900),
        _event("call", seq=7, pid=1, tool="uni_edit_replace", ok=True, dur_ms=8, path="/w/b.txt", rev="r4",
               credential="hash", proof_emitted="cc33", proof_bytes=410, resp_bytes=1600),
        _event("call", seq=8, pid=1, tool="uni_edit_replace", ok=True, dur_ms=6, path="/w/b.txt", rev="r5",
               credential="hash", proof_omitted="non_line_aligned_observed_scope", resp_bytes=700),
        _event("call", seq=9, pid=1, tool="uni_edit_batch", ok=True, dur_ms=11,
               credential="none", steps=3, write_steps=1, resp_bytes=446),
        _event("session_start", seq=1, pid=2, surface="mcp", client={"name": "beta", "version": "2.0"}),
        _event("call", seq=2, pid=2, tool="uni_edit_read", ok=True, dur_ms=9, path="/w/c.txt", rev="r5",
               credential="none", proof_emitted="dd44", proof_bytes=320, resp_bytes=1100, truncated=True),
        _event("call", seq=3, pid=2, tool="uni_edit_replace", ok=False, dur_ms=3, path="/w/c.txt",
               credential="none", error_code="invalid_arguments", resp_bytes=200),
        _event("call", seq=4, pid=2, tool="uni_edit_replace", ok=True, dur_ms=6, path="/w/c.txt", rev="r6",
               credential="selection_token", proof_consumed="dd44", resp_bytes=700),
    ]
    report = analyze(events)
    assert report["calls"] == 11, report["calls"]
    assert report["proofs_emitted"] == 4
    assert report["proofs_consumed"] == 2
    assert report["writes_ok"] == 6
    assert report["chained_writes"] == 3
    assert report["proof_omitted_reasons"] == {"non_line_aligned_observed_scope": 1}
    assert report["mechanical_rereads"] == 1
    assert report["stale_rejections"] == 1
    assert report["invalid_presentations"] == 0
    assert report["truncated"] == 1
    assert report["error_codes"] == {"hash_mismatch": 1, "invalid_arguments": 1}
    assert report["risk_labels"] == {"unmanaged": 1}
    assert report["recovered"] == 2 and report["recoverable"] == 2
    assert set(report["clients"]) == {"alpha 1.0", "beta 2.0"}
    alpha = report["clients"]["alpha 1.0"]
    assert alpha["calls"] == 8 and alpha["ok"] == 7
    low, high = wilson(7, 8)
    assert low < 7 / 8 < high

    # Review issue 4: one response emitting several credentials (a find
    # read with two candidate tokens), one of them consumed afterwards.
    multi = [
        _event("session_start", seq=1, pid=7, _session="m1", surface="mcp",
               client={"name": "gamma", "version": "3.0"}),
        _event("call", seq=2, pid=7, _session="m1", tool="uni_edit_read", ok=True,
               dur_ms=5, path="/w/g.txt", rev="r9", credential="none",
               proof_emitted="ff11", proof_digests=["ff11", "ff22"],
               proof_emitted_count=2, proof_bytes=900, resp_bytes=1100),
        _event("call", seq=3, pid=7, _session="m1", tool="uni_edit_replace", ok=True,
               dur_ms=6, path="/w/g.txt", rev="r10", credential="candidate_token",
               proof_consumed="ff22", resp_bytes=700),
    ]
    multi_report = analyze(multi)
    assert multi_report["proofs_emitted"] == 2, multi_report["proofs_emitted"]
    assert multi_report["proofs_consumed"] == 1
    assert multi_report["proof_bytes"] == 900

    # Review issue 5: two complete sessions reusing ONE pid, plus a
    # cross-session read that must not count as a mechanical re-read.
    reuse = [
        _event("session_start", seq=1, pid=123, _session="f1", surface="mcp",
               client={"name": "alpha", "version": "1.0"}),
        _event("call", seq=2, pid=123, _session="f1", tool="uni_edit_replace", ok=True,
               dur_ms=5, path="/w/s.txt", rev="rr1", credential="hash", resp_bytes=700),
        _event("call", seq=3, pid=123, _session="f1", tool="uni_edit_read", ok=True,
               dur_ms=4, path="/w/s.txt", rev="rr1", credential="none", resp_bytes=800),
        _event("session_start", seq=1, pid=123, _session="f2", surface="mcp",
               client={"name": "beta", "version": "2.0"}),
        _event("call", seq=2, pid=123, _session="f2", tool="uni_edit_read", ok=True,
               dur_ms=4, path="/w/s.txt", rev="rr1", credential="none", resp_bytes=800),
    ]
    reuse_report = analyze(reuse)
    assert reuse_report["sessions"] == 2, reuse_report["sessions"]
    assert set(reuse_report["clients"]) == {"alpha 1.0", "beta 2.0"}
    assert reuse_report["clients"]["alpha 1.0"]["calls"] == 2
    assert reuse_report["clients"]["beta 2.0"]["calls"] == 1
    assert reuse_report["mechanical_rereads"] == 1, (
        "same-path same-revision read in ANOTHER session must stay separate: "
        f"{reuse_report['mechanical_rereads']}"
    )
    # A95 (ADR-0078): a failed call logged the raw path and the successful
    # retry the Windows verbatim form; recovery must still be recognized.
    # The batch failure status, the content mode, responses a host would
    # cut, and a session that ends on an error are reported.
    field = [
        _event("session_start", seq=1, pid=9, _session="w1", surface="mcp",
               client={"name": "delta", "version": "1.0"}),
        _event("call", seq=2, pid=9, _session="w1", tool="uni_edit_read", ok=False,
               dur_ms=3, path='C:\\w\\d.txt', credential="none",
               error_code="response_too_large", resp_bytes=400, wire_bytes=500, content="json"),
        _event("call", seq=3, pid=9, _session="w1", tool="uni_edit_read", ok=True,
               dur_ms=4, path='\\\\?\\C:\\w\\d.txt', rev="rw1", credential="none",
               resp_bytes=5000, wire_bytes=12000, content="json"),
        _event("call", seq=4, pid=9, _session="w1", tool="uni_edit_batch", ok=False,
               dur_ms=9, credential="none", error_code="target_not_found", steps=3,
               write_steps=2, status="not_committed", resp_bytes=300, wire_bytes=700,
               content="json"),
    ]
    field_report = analyze(field)
    assert field_report["recovered"] == 1 and field_report["recoverable"] == 1, field_report
    assert field_report["large_responses"] == 1
    assert field_report["batch_status"] == {"not_committed": 1}
    assert field_report["content_modes"] == {"json": 3}
    assert field_report["sessions_ending_in_error"] == 1
    assert field_report["sessions_with_calls"] == 1
    field_text = render(field_report)
    assert "sessions ending in error 1" in field_text
    assert "batch failure status" in field_text and "not_committed=1" in field_text
    assert normalize_path('\\\\?\\C:\\w\\d.txt') == normalize_path('C:\\w\\d.txt') == "c:/w/d.txt"
    assert "proof omission reasons" in render(report)
    text = render(report)
    assert "client-" in text and "alpha" not in text, "aliasing by default"
    assert "alpha" in render(report, plain=True)
    print("telemetry_report self-test PASS")


def collect_paths(inputs: list[str]) -> list[Path]:
    paths: list[Path] = []
    for raw in inputs:
        path = Path(raw)
        if path.is_dir():
            paths.extend(sorted(path.glob("*.ndjson")))
        else:
            paths.append(path)
    return paths


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("inputs", nargs="*", help="NDJSON files or directories")
    parser.add_argument("--plain", action="store_true", help="show real client names")
    parser.add_argument("--self-test", action="store_true", help="run built-in checks")
    args = parser.parse_args(argv)
    if args.self_test:
        self_test()
        return 0
    if not args.inputs:
        parser.error("provide at least one log file or directory (or --self-test)")
    events = load_events(collect_paths(args.inputs))
    if not events:
        print("no events found", file=sys.stderr)
        return 1
    print(render(analyze(events), plain=args.plain))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))

