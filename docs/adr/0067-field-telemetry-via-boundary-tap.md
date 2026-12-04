# ADR-0067: Field telemetry via boundary tap

## Status

Accepted (2026-09-23; extended by ADR-0078 on 2026-12-05 with additive
event fields, path normalization in the report, and a host-side audit)

## Context

The E8 candidate register lists `successor_proof` / `selection_token`
slimming as an open decision. Every argument in that debate is currently
unmeasured: chain-edit frequency, proof utilization, mechanical re-reads
after writes, invalid proof presentations, and the response-byte share the
proofs occupy. The same gap blocks the agent-ergonomics roadmap more
broadly — error recovery wording (A80) and typed budget tuning have no
field feedback loop, and the encoding-mix premise that motivates the whole
tool has never been observed in the wild.

The tool deliberately has no session state (ADR-0001) and the typed
transport is stateless by construction, so any measurement must not
smuggle state, bytes, or fields into protocol responses. Agents and users
must be unable to perceive telemetry except for a log file they opted into.

## Decision

### Tap the JSON boundary, not the core edit paths

Instrument exactly two places in the typed MCP surface:

- the `initialize` branch of `handle_line`, which already receives
  `clientInfo` in the handshake, emitting one `session_start` event;
- `tools_call`, wrapping the existing dispatch with a stopwatch and
  reading the final tool result envelope, emitting one `call` event.

No core read, write, publication, or proof-validation path is modified.
Extraction happens on the already-materialized result JSON with a
content-free whitelist (below). This keeps the "telemetry can never fail
or delay an edit" guarantee structural: the tap is downstream of the
dispatch, fire-and-forget, and errors are swallowed.

### Side-channel NDJSON, opt-in, content-free

Activation is `UNI_EDIT_TELEMETRY=ndjson:<dir>` (plus optional
`UNI_EDIT_AGENT_ID` for model-level labeling that `clientInfo` cannot
provide). Bare forms `1`, `true`, or `ndjson` activate the platform state
directory (`%LOCALAPPDATA%\uni-edit\telemetry` on Windows,
`~/.local/state/uni-edit` elsewhere), so opting in never requires
inventing a path (amendment 2026-09-23). Unset or unparsable means fully
disabled; no config file discovery is involved. `uni_edit_doctor` reports
the side-channel state (`active`, `dir`, `events`) as a status object
that never warns or fails. Events append to
`<dir>/mcp-<pid>-<epoch-seconds>.ndjson`, one compact JSON object per
line, capped at 32 MiB per process file.

The content-free whitelist: paths, revisions, line numbers, byte counts,
durations, tool names, error **codes** (never messages), risk labels,
token **digests** (SHA-256 prefix of `selection_token` / `successor_proof`
/ `candidate_token` values, for lifecycle matching), and argument
presence flags for credential modes, and proof-omission reason codes
(the `successor_proof_omitted.reason` value, never its message; amendment
2026-09-23 - dogfooding showed inline-fragment writes omit proofs almost
exclusively, and that distribution decides the E8 scope-widening candidate).
Never logged: file text, `old` /
`new` fragments, `find` anchors, raw token envelopes, error message
strings, continuation tokens.

### Event schema v1: two events, derivation offline

- `session_start`: envelope plus surface, client name/version, agent label.
- `call`: envelope plus tool, outcome, exit code, duration, whitelisted
  extraction (path, revision, credential mode, proof digests emitted and
  consumed, changed span, truncated/continuation flags, response bytes,
  risk labels).

Envelope fields: `v` (schema version, additive-only within a version),
`ts` (epoch milliseconds), `seq` (per-process monotonic), `pid`.
Everything the report needs beyond these two events is derived by the
analyzer: proof lifecycle by digest matching, mechanical re-reads by
path-plus-revision adjacency, recovery outcome by the call following an
error, abandoned proofs as emitted-but-never-consumed.

### Synchronous append, disable on first failure

One process-global mutex-protected buffered writer; each event serializes
and appends while holding the lock. Tool calls arrive at human/HOST
conversational rates (single-digit Hz at most), so a bounded append has
unmeasurable latency and the classic writer-thread + bounded-queue
machinery would add concurrency surface for no benefit. Any I/O error
permanently disables telemetry for the process, silently. A clean
`session_end` flush is attempted when the stdio loop exits.

### MCP surface only in v1; analyzer as a script

The CLI surface is not tapped in v1: capturing its payloads would require
intercepting stdout plumbing for marginal gain, and the decision-relevant
traffic (agent behavior, proof economics) flows through MCP hosts. The
analyzer is `scripts/telemetry_report.py` — offline, deterministic, pure
function over NDJSON, with a `--self-test` mode over synthetic streams —
so the shipped CLI and typed contracts stay byte-frozen and the analyzer
stays out of the release surface.

## Consequences

- Protocol responses, exit codes, and golden fixtures are unchanged with
  telemetry on or off; fixture runs must still exclude the log directory.
- Field data can settle the E8 proof-slimming debate with arithmetic
  instead of argument: utilization, chain ratio, mechanical re-read rate,
  invalid presentation rate, and proof byte share fall directly out of
  the schema.
- The agent scorecard (per `clientInfo` grouping) is observational:
  workload mix, host configuration, and model entanglement are confounds,
  so reports stratify by risk labels and present Wilson intervals, and
  causal claims require the separate fixed-task harness (phase three of
  the observability plan).
- Shared reports alias client names by default; logs belong to the user
  who enabled them.
- Schema evolution is additive-only within `v:1`; the analyzer tolerates
  unknown fields so recorded corpora stay replayable when metrics grow.
