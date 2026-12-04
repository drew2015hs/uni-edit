# ADR-0068: Batch editing with server-side credential threading

## Status

Accepted (2026-09-24; amended by ADR-0071 on 2026-09-26 and by ADR-0072 on
2026-12-05) - implemented (A83), audited over five owner-run rounds
(ADR-0069)

## Context

Chained edits on native function-calling hosts force every intermediate
value through the agent context: a read envelope (~850 bytes, two thirds
of it the selection token), then the hash or proof echoed back on the next
call. DeepSeek Harness's PTC mode proved the alternative end to end on
this machine (A82 postscript): when the composition runs server-side, the
credential never enters model history and the whole chain costs one
round trip. PTC is a host-side transport, though - ZCode, Claude Code,
Cursor, and Qoder have nothing equivalent, and even on PTC hosts a model
must write program text (~100 tokens) per chain.

PTC generalizes by executing arbitrary programs in a sandbox because it
serves every tool. File editing is a closed domain: a handful of verbs
with an enumerable composition space, which is exactly what uni-edit's
strict, golden-fixture-testable identity requires.

## Decision

### One declarative batch tool, not a program language

Add a typed-MCP tool `uni_edit_batch` taking an ordered step array
(read / replace / patch / create / verify, at most 16 steps). Steps
authorize each other by reference (`revision_of: "<step-id>"`); the
server resolves the reference to the same (revision, observed-or-produced
span) material a selection or successor token carries, and validates the
edit against it with the existing token-consumption rules. The credential
envelope is minted and consumed in process and is never serialized into
any response. `mint_proof: true` opts the final write step into emitting
one successor proof for continued editing after the batch.

### Orchestration only; zero new edit semantics

Every step executes through the unchanged existing pipeline (anchor
match, revision check, policy, publication, post-write verification).
The batch adds sequencing, reference resolution, and a single curated
result envelope; it loosens nothing. Security equivalence with tokens
holds because the referenced step's observation or production happens in
the same server transaction that consumes it.

### Failure semantics mirror apply

Validate the whole spec before executing anything (unknown references,
duplicate ids, over-cap step counts, and non-absolute paths fail with
`invalid_arguments` and execute nothing). Execution is sequential and
stops at the first failing step; completed writes stay written with
per-path atomicity, and the response reports `completed_steps` and
`recovery_required` exactly like apply's partial-commit path. Same-file
multi-edit compilation into one candidate is deferred (v2) - v1 executes
sequential verified publications.

### One envelope, per-step one-line audit

The response carries per-file final revisions, a one-line summary per
step (id, kind, ok, line span - never text), and failure diagnostics.
This keeps transcripts self-describing where PTC reconstructs from
out-of-band logs, preserving the ADR-0001 audit ethos. The typed result
budget applies to the final envelope as usual.

## Consequences

- Native hosts get PTC-class credential economics for editing chains
  without host support; PTC hosts get a cheaper one-call alternative to
  writing programs.
- The A82 telemetry records one `uni_edit_batch` call with an additive
  step count; mechanical re-reads should fall as adoption rises, giving
  the metric a second life as an adoption gauge.
- v1 is typed-MCP only; CLI parity and same-file candidate compilation
  are registered as follow-ups, not silent gaps.

## Amendment (2026-09-26, ADR-0071)

Failure envelopes carry `status`: `partial_commit` when `recovery_required`
is non-empty, `not_committed` when no step changed any file. The
not-committed `next_action` says no file changed and asks for a rerun of the
whole batch instead of repeating the partial-commit recovery wording.

## Amendment (2026-12-05, ADR-0072)

Field data replaced two parts of this decision. Execution is no longer
"sequential verified publications": the batch plans every step in memory
and publishes each changed file once, which is the same-file compilation
this ADR deferred as v2. `revision_of` no longer resolves to an observed or
produced line span validated by token-consumption rules: it threads the
batch's own state of one file, with the same whole-file authority
`expect_hash` already grants on the same step. The envelope shape and the
`mint_proof` contract are unchanged.
