# ADR-0072: Batch plans in memory and publishes each file once

## Status

Accepted (2026-12-05) - implemented (A86); amends ADR-0068 sections
"Orchestration only" and "Failure semantics mirror apply"

## Context

The 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md))
found that `uni_edit_batch` failed in five of its nine write attempts across
two hosts, and that the failures drove one host to abandon the tool:

- A batch-internal read step used the agent response budget (8192 estimated
  tokens) although it returns no text. On any file above roughly 25-32 KB a
  full-file read left no observed span and the next write failed with
  `successor_proof_stale`; a wide line range was silently shortened and the
  write failed with `successor_proof_out_of_scope`.
- Steps were published one at a time, so `[read, w1, w2]` on one file left
  `w1` on disk when `w2` failed (`partial_commit`).
- `revision_of` required the edit to lie inside the referenced step's line
  span. The same step may instead carry `expect_hash`, which authorizes the
  whole file, so the span rule restricted nothing an agent could not do
  anyway. It only produced rejections: a unique anchor on a find-context
  line, a second write referencing the first read, an LF anchor against a
  CRLF file.

ADR-0068 registered "same-file multi-edit compilation into one candidate" as
a deferred v2.

## Decision

### Two phases: plan, then commit

`batch::execute` first plans every step in order against an in-memory state
of each file it touches. The plan uses the existing matcher, patch compiler,
candidate preflight and verification unchanged; a new
`read::read_output_for_loaded` runs a read against a loaded snapshot. Only
when every step planned successfully does the commit phase publish each
changed file once through the unchanged publication pipeline (optimistic
snapshot check, staged replace, reload, verification). A file the batch
creates is created once with its final content.

A failing step therefore reports `status: not_committed` and no file has
changed. `partial_commit` remains possible only when publication fails
between two different files; each listed path then holds the batch's
complete result for that file.

### `revision_of` threads file state and carries no line scope

`revision_of` names an earlier step on the same file and means "continue
the batch's own state of that file". It stays valid across the batch's own
later writes, so several writes may reference one read. A reference to a
step on a different file is rejected by static validation with
`invalid_arguments` before anything is planned.

`expect_hash` remains available on every write step and must equal the
file's current planned revision.

Exact unique anchors and zero-fuzz hunks remain the guard against editing
the wrong place. The referenced read step's window is kept for one purpose:
when an anchor repeats in the file and the window (still valid for the
current state) contains exactly one match, that occurrence is selected.
The window never rejects an edit. Replace steps also accept an explicit
1-based `occurrence`.

### Internal reads are not budgeted

A read step selects its lines in full regardless of size; the response
budget applies to what is returned, and a read step returns only a line
count.

### Failure envelope

Failures add `failed_step` (the step id, or `#position`) and prefix the
message with the step label. `successor_proof_stale`,
`successor_proof_out_of_scope` and `successor_proof_replay` are no longer
produced by the batch.

## Consequences

- The field shapes `[read(full), write...]`, `[r, w1(r), w2(r)]`,
  `[r, w1, r, w2, ...]` and `[read(find, context), write on a context line]`
  succeed, and a failing step in any of them writes nothing.
- A batch performs one publication per file instead of one per write step.
- `mint_proof` is unchanged for callers: the proof is minted from the last
  write's planned state, which is byte-identical to what was published.
- `verify` steps check the planned state before commit; the publication
  pipeline still verifies the bytes on disk.
- Tests that pinned span containment (core batch unit tests, typed T3, T7,
  T8, T11, and the typed summary test) were rewritten to pin the new
  contract; T14 covers the two field shapes at the MCP boundary.
- Selection tokens and successor proofs on the single-shot tools keep their
  span semantics; this ADR changes only the batch.
