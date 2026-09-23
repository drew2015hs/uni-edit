# Telemetry and Observability Plan (A82, ADR-0067)

## Purpose

Settle the E8 proof-economics debate with field data instead of argument,
and give the agent-ergonomics roadmap its missing feedback loop. The
measurement layer is invisible by contract (ADR-0067): protocol responses
stay byte-identical, activation is opt-in, events are content-free.

## Phase 1 — Boundary tap + offline analyzer (this change)

### Tap

Two instrumentation points in `crates/uni-edit-typed/src/lib.rs`:

- `initialize` → `session_start` (surface, clientInfo name/version,
  optional `UNI_EDIT_AGENT_ID` label);
- `tools_call` → one `call` event per tool call: tool name, outcome,
  exit code, duration, path, revision, credential mode, proof digests
  emitted/consumed, changed span, truncated/continuation flags, response
  bytes, risk labels.

Writer: `crates/uni-edit-core/src/telemetry.rs` — process-global
mutex-guarded append to the `UNI_EDIT_TELEMETRY` target file
`mcp-<pid>-<epoch>.ndjson`, 32 MiB cap, silent self-disable on I/O error,
flush attempt at stdio loop exit. Activation forms: `ndjson:<dir>` for an
explicit directory, or bare `1` / `true` / `ndjson` for the platform state
directory (`%LOCALAPPDATA%\uni-edit\telemetry` on Windows,
`~/.local/state/uni-edit` elsewhere). `uni_edit_doctor` surfaces the
status (`active`, `dir`, `events`) so activation is verifiable in one
call; per-host env snippets live in `docs/claude-code-integration.md`
(Telemetry section, applies to every MCP host).

### Analyzer

`scripts/telemetry_report.py` — deterministic pure function over NDJSON
directories. Three report sections:

1. **Proof economics** (feeds the E8 decision)
   - chain ratio: writes authorized by `successor_proof` / successful writes
   - proof utilization: consumed / emitted (digest matching)
   - mechanical re-read rate: reads whose path+revision equals the
     preceding write on that path
   - invalid presentation rate: failed calls that presented a credential
   - proof byte share: token bytes / total response bytes
   - proof omission reasons: the `successor_proof_omitted.reason`
     distribution (dogfooding says inline fragments dominate; this
     decides the scope-widening E8 candidate)
2. **Tool health**
   - latency percentiles per tool, error-code distribution, recovery
     success (did the call after an error follow `next_action` shape and
     succeed), truncation rate, risk-label distribution, reads-per-write
3. **Agent scorecard** (observational)
   - per `(client, version)`: first-pass success, error recovery rate,
     credential hygiene, read discipline, repeated-failure struggle
     signals; Wilson intervals; stratified by risk labels; client names
     aliased unless `--plain`

Analyzer self-check: `--self-test` replays a synthetic stream with known
answers.

## Phase 2 — Comparison test sets (after field data exists)

- **Replay corpus**: sanitized telemetry logs become edit-sequence
  fixtures; a replayer drives the typed server in proof variants
  (current envelope, slimmed envelope; reference-mode cost is analytic).
- **Synthetic generator**: parameterized scenarios (single-edit-heavy,
  chain-heavy, large-file narrow spans, mid-chain external modification)
  with fixed seeds.

## Phase 3 — Model-in-the-loop evals (the only API-cost tier)

- **Echo bench**: proof formats placed in context, model must reproduce
  them in a tool call; measures corruption per format per model.
- **Capability harness**: fixed task scripts × N repetitions × per host,
  measuring the same scorecard metrics under controlled workload — the
  causal complement to the observational scorecard.

## Decision rules

| Field data says | Action |
|---|---|
| proofs mostly abandoned, chain ratio low | slim the envelope only (revision prefix + span + checksum); no server state |
| invalid presentation rate material | echo corruption is real; slimming or reference-mode priority rises |
| byte share still painful after slimming, chaining frequent | server-side reference registry as aliasing cache, new ADR |
| data unremarkable | close the E8 candidate, change nothing |

## Non-negotiables

- No protocol response, exit-code, or fixture-visible change, telemetry
  on or off.
- No file text, raw tokens, anchors, or error messages in events, ever.
- Telemetry failures never propagate; the writer self-disables silently.
- Schema `v:1` evolves additively; the analyzer tolerates unknown fields.
- Golden fixture runs exclude the telemetry directory.
