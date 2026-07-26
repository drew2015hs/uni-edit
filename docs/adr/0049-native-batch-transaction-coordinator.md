# ADR-0049: Coordinate native batch publication as a recoverable state machine

## Status

Accepted (2026-07-27)

## Context

ADR-0032 defines the public version 2 batch contract: all targets and candidate
bytes must pass preflight before the first replacement, visibility is atomic
only per path, and a caught failure conditionally rolls back this batch's
published candidates in reverse order. ADR-0044 now gives Rust a complete,
immutable `PreparedBatch`, while ADR-0045 gives single-file publication a
metadata-preserving staging adapter and target/configuration barriers.

The remaining design question is not how to edit text. It is how the native
runtime coordinates several already-verified byte candidates without weakening
single-file guarantees or claiming a transaction the filesystem cannot supply.
The coordinator must also expose deterministic fault boundaries so staging,
barrier, commit, reload, verification, rollback, and cleanup outcomes are tested
without shipping a fault-injection environment variable.

## Decision

### Reuse one publication I/O boundary

Batch publication consumes only `PreparedBatch` and its stored
`PreparedCandidate` values. It does not parse specs, rerun edits, or re-encode
text. The coordinator reuses `PublicationIo` for sibling staging, metadata
preservation, barriers, atomic rename, reload, verification, and cleanup.

The single-file publisher exposes one narrow `stage_bytes_with` primitive so
candidate and rollback images receive the same write, sync, close, metadata,
and cleanup treatment as every other existing-file publication. No second
platform metadata implementation is introduced.

### Stage the complete recovery set before the barrier

For every changed target, the coordinator stages both:

- the immutable candidate bytes; and
- the exact original bytes used to build the plan.

Both images are same-directory files carrying the original supported metadata.
Every forward and rollback image for the complete batch must be prepared before
the first target barrier. Unchanged candidates create no staging files but
remain participants in every barrier.

A staging failure performs best-effort cleanup of every image already created.
If cleanup cannot be proved, the error reports each retained staging path as
`recovery_required`; retained artifacts are never silently discarded from the
result model.

### Use three barriers around ordered commits

After all staging succeeds, the coordinator:

1. checks every original target and every active configuration snapshot;
2. immediately before each changed target's rename, repeats that target and
   configuration check;
3. after all replacements and again after verification, proves each changed
   target still equals the exact candidate and each unchanged target still
   equals its original snapshot.

Changed targets are committed in spec order. Each rename is atomic only for its
one path. Immediately after each rename, the coordinator captures a fresh raw
snapshot, compares exact candidate bytes, reloads under the frozen policy, and
records the committed version used to authorize a possible rollback.

The raw post-rename snapshot is retained even if semantic reload fails. This is
a stricter recovery proof than depending on a successful decoder: rollback may
proceed only from exact candidate bytes plus the captured file version, and a
later external change still invalidates that proof.

### Roll back only proven batch-owned versions

Any caught failure after the complete staging phase returns a structured batch
result. Replaced targets are visited in reverse order. A rollback image replaces
a live target only when current bytes and file version still match the exact
candidate snapshot captured after this batch's rename.

If that proof fails, the coordinator does not overwrite the target. The file is
marked `rollback_refused`, its live revision is reported when readable, and its
path appears in `recovery_required`. Changed targets not yet replaced are
`not_committed`; no-op targets that drift are `external_change`.

Top-level states retain ADR-0032 meanings:

- `committed`: every target reached its intended state and verification passed;
- `rolled_back`: no replacement made by this batch remains after a caught
  failure;
- `partial_commit`: at least one batch replacement could not safely be restored.

A returned result with `ok: false` always exits nonzero. A preflight or staging
error that produces no batch state remains a normal `UniEditError`.

### Treat cleanup residue separately from target state

Temporary files are not a durable journal. Cleanup is attempted on success and
all caught failures. Cleanup residue does not turn fully committed targets into
`partial_commit`, because that term describes target recovery. Instead the
result keeps the truthful target state, sets `ok: false`, reports
`batch_cleanup_failed`, and lists retained artifact paths in
`recovery_required`. Callers therefore receive a nonzero exit without a false
claim about target bytes.

### Keep the crash and concurrency boundary explicit

There is no cross-path atomic visibility, kernel compare-and-swap, process lock,
or crash recovery journal. Other processes can observe ordered intermediate
states, and a process or machine crash can interrupt the coordinator before
conditional rollback. Snapshot barriers reduce and detect races but cannot
eliminate the comparison-to-rename window against an adversarial writer.

## Consequences

- Rust single-file and batch writes share byte staging and platform metadata
  behavior.
- Every candidate and rollback image exists before any batch replacement, which
  makes all caught failures after the barrier recoverable when targets remain
  batch-owned.
- External writes are retained rather than erased by rollback.
- Batch results distinguish target recovery from temporary-artifact cleanup.
- Memory remains proportional to original plus candidate bytes already held by
  `PreparedBatch`; disk staging is roughly twice the changed byte set.
- The injected `PublicationIo` boundary gives deterministic failure coverage
  while production has no hidden test controls.

## Acceptance criteria

- A two-file native batch commits and verifies in spec order with no staging
  artifacts.
- A staging failure and a pre-commit barrier race perform no replacement.
- A caught second-commit failure restores the first target in reverse order.
- An external write to a committed target causes rollback refusal,
  `partial_commit`, and a recovery path while preserving the external bytes.
- A verification failure rolls back every still-proven committed target.
- No-op targets participate in barriers and report drift truthfully.
- Cleanup residue is surfaced with a nonzero result and exact artifact paths.
- UTF-8, GBK, newline, hash, schema, and late-preflight corpus cases pass through
  the native CLI.

## Alternatives considered

### Call the single-file publisher once per target

Rejected. Each call would stage and publish independently, so a late failure
would occur without a complete rollback set or one all-target barrier.

### Duplicate platform staging code in the batch module

Rejected. Metadata, close, sync, and cleanup behavior would diverge between
commands and create two security boundaries.

### Restore originals unconditionally

Rejected. It can erase a concurrent writer's data after this batch published a
target.

### Report any cleanup residue as `partial_commit`

Rejected. It conflates leftover temporary artifacts with unresolved target
bytes and makes recovery instructions ambiguous.

## Related decisions

- ADR-0014 (preflight candidate and optimistic compare)
- ADR-0032 (all-preflight batch apply)
- ADR-0044 (immutable candidate plan)
- ADR-0045 (native publication state machine)
