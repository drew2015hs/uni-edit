# ADR-0040: Extend the corpus from named bytes to filesystem-state contracts

## Status

Accepted (2026-07-27)

## Context

The original corpus format was intentionally small: initial regular-file bytes,
process arguments and streams, exit status, named final file bytes, and named
missing paths. That format proved the read-only Rust increment and basic write
behavior, but it cannot reject implementations that leave staging artifacts,
change unrelated paths, follow links, lose supported metadata, or normalize raw
stdin before the CLI receives it.

Some write guarantees are publicly reproducible on a real filesystem. Others,
such as a forced sync failure or a mutation in the final replacement interval,
need deterministic implementation-local injection. Treating both categories as
one subprocess fixture format would either leave gaps or add unsafe test
controls to the production command.

## Decision

Keep every original case valid and add an optional version 2 surface.

Ordered setup descriptors can create regular files, directories, symbolic
links, and hard links. Files retain exact base64 bytes and may request mode and
selected extended attributes. Cases declare platform capabilities explicitly;
the runner reports a visible skip when a required capability is unavailable.

Add stdin_raw_b64 for opaque bytes. Historical stdin_b64 remains a UTF-8 text
transport with step-result substitution so all recorded cases keep their exact
meaning. Providing multiple stdin forms is invalid.

Add expect_tree as an exact recursive workspace manifest. Its path set rejects
both missing and unexpected entries. Per-entry descriptors can assert type,
bytes, mode, selected xattrs, link count, symlink target, and same-file
identity. Legacy expect_files and expect_missing remain supported, but missing
checks use directory-entry semantics so dangling symlinks are not mistaken for
absence. expect_no_globs provides a concise staging-artifact assertion when a
complete manifest is not suitable.

Per-case and per-step environment values plus a relative step cwd are public
process inputs and support step-result substitution. Paths are validated as
relative and cannot escape the temporary workspace.

Do not add production fault-control flags or environment variables. Forced
open, write, sync, close, replace, reload, verification, barrier, and rollback
failures stay in implementation-local tests behind narrow Rust interfaces.
Publicly observable successful and rejected states are recorded in the
subprocess corpus.

## Acceptance criteria

- All existing corpus files replay unchanged.
- Invalid UTF-8 reaches a CLI unchanged through stdin_raw_b64.
- Exact-tree comparison detects extra artifacts, missing paths, and byte drift.
- Mode, supported xattr, symlink, hardlink, and dangling-link assertions have
  runner self-tests with explicit platform capability handling.
- Path traversal and unknown capabilities fail as case-definition errors.
- The runner imports neither the Python nor Rust implementation.
- Capability skips are printed and excluded from the runnable denominator.
- Public write cases can adopt the richer schema incrementally.

## Consequences

- Corpus cases can now prove much more of the public write trust boundary.
- Platform-specific filesystem behavior remains visible without making every
  case fail on unsupported hosts.
- Exact manifests are more verbose, so simple read cases may continue using the
  legacy schema.
- Deterministic low-level failure coverage remains duplicated per
  implementation, while outputs and final public states remain differential.
- The generator captures descriptors into reviewable exact-tree expectations
  while preserving byte-identical output for every legacy scenario.

## Outcome (2026-07-27)

All 53 pre-existing cases re-record byte-for-byte unchanged. Twenty-six rich
public write cases bring the executable corpus to 79 and cover complete state,
raw invalid stdin, modes, hardlinks, symlinks, write presentations, encoding
failures, patch authority, batch preflight, and non-overwriting creation.
Four portable suites freeze codec, newline, structured-edit, and strict-patch
transformations. Runner self-tests, the Python oracle, Ruff, and strict Mypy
all pass.

## Alternatives considered

### Replace every existing case with the new schema

Rejected. It would create a large no-behavior-change fixture diff and weaken
reviewability.

### Snapshot a tar or zip archive

Rejected. Archives hide path type, metadata intent, and reviewable per-entry
expectations.

### Treat Path.exists as the absence test

Rejected. It returns false for dangling symlinks even though create must treat
the directory entry as occupied.

### Inject failures through environment variables understood by the CLI

Rejected. A production test backdoor would enlarge the trusted interface and
could be activated accidentally.

## References

- ADR-0014 (write preflight and metadata boundary)
- ADR-0027 (exclusive creation)
- ADR-0032 (batch rollback)
- ADR-0036 (original recorded corpus)
- ADR-0039 (complete Rust migration)
- corpus/README.md
