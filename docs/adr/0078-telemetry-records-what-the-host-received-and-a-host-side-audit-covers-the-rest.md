# ADR-0078: Telemetry records what the host received, and a host-side audit covers the rest

## Status

Accepted (2026-12-05) - implemented (A95); extends ADR-0067 with additive
schema v1 fields

## Context

The 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md))
compared the boundary telemetry of ADR-0067 with two hosts' own session
stores. Telemetry reported 97 calls with 5 errors for a host that had in
practice abandoned the tool. What it could not show:

- **Recovery was never measured.** Failed events logged the raw `file`
  argument and successful ones the Windows verbatim path, so the report's
  exact string match found no follow-up call and printed `n/a`.
- **Size was logical, not physical.** `resp_bytes` is the payload size; in
  the two-copy content mode the host received more than twice that, and the
  report had no view of results large enough for a host to cut.
- **Batch outcomes were opaque.** A failed batch logged an error code but
  not whether anything had been written.
- **Abandonment left no trace.** The last event of the audited process was
  a failed batch; nothing marked that the session ended there.
- **Host effects are outside the boundary.** Results cut by the host, shell
  commands unpacking spilled output, and `iconv` reads replacing the tools
  exist only in the host's session store.

## Decision

### Additive event fields

Each call event may carry `wire_bytes` (the serialized tool result as
sent), `content` (the server's content mode), and for a failed batch
`status` (`not_committed` or `partial_commit`). A failed call resolves its
`file` argument the way a success reports `resolved_path`, so one file has
one spelling. All fields are optional, content-free, and ignored by older
readers.

### Report

`scripts/telemetry_report.py` normalizes paths before matching (verbatim
prefix, separators, drive-letter case), so recovery is measured on old logs
too. It adds the share of responses above 9,000 bytes (using `wire_bytes`
when present), the number of sessions whose last call failed, the batch
failure status mix, and the content modes seen.

### Host-side audit

`scripts/host_session_audit.py` reads a Devin CLI session store read-only
and prints content-free counts per session: uni-edit MCP calls and errors,
results and tool listings cut by the host, shell commands that read spilled
output or run `iconv`, and what happened after the last MCP call (calls,
native writes, `iconv` reads). It is the instrument for the question
telemetry cannot answer: did the agent keep using the tool.

## Consequences

- On the audited logs the report now shows recovery 1/1 instead of `n/a`,
  51 of 261 responses above 9,000 bytes, and one session ending in an
  error.
- The host audit reproduces the audit's manual counts (for the abandoned
  session: 36 MCP calls, 3 errors, 16 results cut, 125 `iconv` reads and 4
  native writes after the last MCP call).
- Only the Devin CLI store is understood. Kiro's `messages.jsonl` and other
  hosts need their own readers.
- The session store holds complete conversations; the script prints counts
  only, but running it is a decision for the store's owner.
- Telemetry stays opt-in and content-free; nothing here changes when or
  whether events are written.
