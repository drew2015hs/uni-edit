# ADR-0070: Whole-code audit rounds

## Status

Accepted (2026-09-24)

## Context

After A82/A83 landed, the owner directed two whole-repository audit
rounds - reviewing the entire product rather than recent additions -
each following audit, test, use-as-a-user, fix; only real problems and
friction points were to be fixed, with decisions recorded here.

## Round 1 (sweep, dogfooding, two fixes)

Sweep: non-test `unwrap`/`expect` sites were reviewed and found to be
invariants, expect-after-check patterns, or startup paths; no
user-input-reachable panic was found and a broken-pipe probe did not
reproduce (agent-mode budgets keep writes small and single-buffer). The
installed bin directory not being on PATH proved to be this machine's
`--no-modify-path`-style choice - the bootstrap modifies PATH by
default - so no product change. Dogfooding walked init --scan (GBK
detection correct once bytes are genuinely non-ASCII), config check,
doctor, create, find-read, hash replace, occurrence selection, patch,
batch via MCP, diff, and the analyzer against live host data; CRLF and
byte fidelity held throughout.

Fixes, both friction found by use:

1. Telemetry now flushes after every event. Conversational rates make
   the cost nil, live observation becomes possible, and the crash-loss
   window collapses from one 8 KiB buffer to nothing (this also retires
   the ADR-0069 buffered-tail caveat).
2. The typed `uni_edit_doctor` surface always exits 0: a doctor verdict
   is a finding carried by the payload's `ok`, not a transport failure,
   so hosts no longer frame diagnostics as tool errors. The CLI keeps
   nonzero exits for scripts.

## Round 2 (guidance executability, new flows, one fix)

Every `next_action` string's suggested command or flag was checked
against the actual surface; all exist (`--output` is a real init flag).
README quick-start commands match the CLI. New user flows all passed:
transactional apply v1, truncated-read continuation, staged
quoting-hostile fragments via `--old-file`/`--new-file`, and stale-patch
resolution via the typed surface (dry-run preview plus commit).

Fix: `uni-edit resolve_patch ...` on the CLI fell into a cutover-era
catch-all claiming the Rust core did not support the command - factually
wrong and a dead end for users. The fallback now names the typed MCP
surface for `resolve_patch` and says "unknown command" plainly otherwise.
A CLI `resolve_patch` subcommand remains deliberately unimplemented
(feature work, out of audit scope) and stays visible here as open work.

## Consequences

- Verified-by-use fixes: `95445f0` (round 1), `3ad7d83` (round 2).
- 332 workspace tests, clippy zero warnings, fmt clean, docs checks and
  analyzer self-test green after both rounds.
- Open items registered, not fixed by policy: CLI parity for
  `resolve_patch`; four-platform CI evidence.
