# ADR-0044: Use one immutable candidate plan for preview and publication

## Status

Accepted (2026-07-27)

## Context

The remaining native commands all transform decoded text into candidate bytes,
but they enter through different interfaces: inline replacement, versioned JSON
edits, strict unified patches, and batch apply. If preview and write commands
implement those transformations separately, a caller can authorize one byte
sequence and have another sequence published. Re-running a semantic edit after
preflight would create the same risk even when both paths share helper names,
because filesystem state, configuration, or implementation branches may have
changed between the two computations.

The repository already has a language-neutral structured-edit vector covering
replace, insertion, Unicode character spans, encoded byte spans including BOM
offsets, newline normalization, occurrence selection, and stable error codes.
The version 2 batch contract further requires every file to complete preflight
before any file is replaced.

## Decision

Build mutation support around two library layers.

The pure structured-edit layer:

- validates one strict edit schema and alias groups before execution;
- applies ordered edits to an in-memory Unicode string;
- counts non-overlapping matches with Python-compatible occurrence behavior;
- interprets character spans as Unicode scalar positions and byte spans against
  the complete encoded file, including its BOM;
- normalizes inserted fragments to the selected target newline;
- never reads, writes, stages, or invokes an external process;
- consumes `corpus/vectors/edit.json` directly in Rust tests.

The candidate layer loads one original snapshot and creates an immutable
`PreparedCandidate` containing the resolved path and policy, original bytes and
profile, updated text, exact candidate bytes and profile, match metadata, and a
bounded semantic preview. Candidate encoding and verification occur exactly
once. A `PreparedBatch` owns an ordered non-empty set of these candidates plus
the shared real config root.

`preview`, `apply --dry-run`, and later mutation commands render these prepared
objects. Publication code may stage and install only the exact candidate bytes
stored in the plan; it must not re-run an edit, re-resolve aliases, re-encode
text, or silently adopt a new configuration. Immediately before publication it
revalidates the original filesystem snapshot and active config identity. A
stale plan fails rather than being refreshed implicitly.

Version 1 and legacy specs prepare one candidate. Version 2 specs strictly
validate the complete top-level and per-file schemas, require a lowercase
SHA-256 revision for every file, resolve all targets from one documented base,
reject duplicate canonical targets and file identities, and finish all
candidate checks before returning a batch plan. File-backed specs use the spec
file's directory; stdin specs use the current directory.

Replacement and insertion commands will compile their arguments into the same
pure edit operations. Unified patch retains its dedicated strict parser because
hunk validation is a distinct contract, but hands its resulting text to the
same candidate encoder and verifier.

## Consequences

- Previewed candidate hashes identify the exact bytes later eligible for
  publication.
- Pure edit behavior can be tested exhaustively without filesystem timing or
  metadata noise.
- Batch preflight becomes reusable by both dry-run and commit paths and cannot
  partially write while discovering a late schema or candidate error.
- Plans retain full original and candidate bytes, increasing peak memory to
  roughly twice the selected file set plus decoded text. The batch command is
  therefore intentionally bounded later by explicit file and byte limits.
- A plan is process-local and short-lived; it is not a durable transaction log
  or a serializable authorization token.
- Unicode scalar indexing matches Python strings. It is not grapheme-cluster
  indexing; callers editing user-perceived characters should prefer guarded
  literal replacements.

## Acceptance criteria

- Rust consumes every structured-edit vector and matches result text, match
  count, active guard, and error code exactly.
- Tests cover schema aliases, unknown fields, non-overlapping occurrences,
  Unicode spans, BOM-aware byte spans, invalid hex, unencodable replacements,
  and all stable span/match failures.
- Single and batch previews expose hashes and diffs derived from stored
  candidate bytes and leave the complete filesystem tree unchanged.
- Version 2 preflight rejects a late stale target, duplicate path or identity,
  cross-root target, config target, unsafe metadata, and invalid candidate
  before publication is possible.
- Later write tests prove that committed bytes equal the previously prepared
  candidate bytes without recomputation.

## Alternatives considered

### Implement preview as a separate read-only command

Rejected. Similar output is insufficient; authorization is meaningful only
when preview and publication share the exact candidate object.

### Re-run edits immediately before writing

Rejected. A second computation creates a divergence point and can change match
selection or policy effects after the caller reviewed the first result.

### Use byte offsets for every edit

Rejected. Literal and Unicode character edits are the normal agent interface,
while raw byte spans remain an explicit expert operation for encoding-aware
cases.

### Serialize prepared plans for later execution

Rejected for this stage. Durable plans require expiration, configuration and
filesystem identity proofs, tamper resistance, and a recovery model beyond the
current command-scoped transaction boundary.

## References

- ADR-0014 (candidate verification and optimistic comparison)
- ADR-0032 (all-preflight batch apply)
- ADR-0039 (complete native product and no fallback)
- ADR-0040 (language-neutral vectors and filesystem corpus)
- `corpus/vectors/edit.json`
- `docs/rust-full-core-roadmap.md`
