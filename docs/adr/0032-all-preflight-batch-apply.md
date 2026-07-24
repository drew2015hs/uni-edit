# ADR-0032: Add all-preflight batch apply with conditional rollback

## Status

Accepted (2026-07-24)

## Context

The single-file write boundary already protects encoding, BOM, newline, metadata,
candidate round trips, and optimistic concurrency. Cross-file work still forces
an agent to run several independent writes. A late stale revision, invalid
candidate, unsupported file, or write failure can therefore be discovered only
after earlier files have changed.

ADR-0026 approved a bounded batch operation for existing files under one config
root. It also rejected claims of cross-path atomic visibility and durable crash
recovery. A useful first version must improve failure behavior without weakening
the established per-file boundary or presenting userspace coordination as a
filesystem transaction.

## Decision

### Use an explicit version 2 apply schema

Legacy and explicit version 1 specs remain single-file and retain their existing
behavior. Batch behavior is opt-in:

```json
{
  "version": 2,
  "files": [
    {
      "file": "src/first.txt",
      "expect_hash": "64-lowercase-hex-characters",
      "edits": [
        {"type": "replace", "old": "before", "new": "after"}
      ]
    },
    {
      "file": "legacy/second.txt",
      "expect_hash": "64-lowercase-hex-characters",
      "edits": [
        {"type": "insert_after", "anchor": "line\r\n", "text": "next\r\n"}
      ]
    }
  ]
}
```

Version 2 has exactly the top-level keys `version` and `files`. Each non-empty
file entry has exactly `file`, `expect_hash`, and `edits`. Every revision is an
explicit lowercase SHA-256 digest; the hash requirement cannot be disabled for
a batch.

File-backed relative targets resolve from the spec directory. Stdin specs
resolve relative targets from the current working directory, matching version 1.

### Constrain the first batch version

Every target must:

- already exist as a regular text file;
- resolve under the same real config root and the same real config file;
- not be that config file;
- have a unique canonical path and file identity;
- pass the existing text-safety and metadata gates;
- match its explicit revision;
- produce a candidate that passes encoding, BOM, newline, and round-trip
  verification.

Canonical duplicates, symlink aliases, hard-linked files, cross-root targets,
unconfigured targets, config-file targets, stale revisions, invalid edit
schemas, and invalid candidates fail before the first target write.

Creation, deletion, rename, directory operations, config mutation, and
multi-file unified diffs remain out of scope.

### Execute plan, stage, barrier, commit, then verify

The implementation uses these phases:

1. Parse and validate the complete schema.
2. Load every target, verify its revision and policy, apply its ordered edits in
   memory, and validate every complete candidate.
3. Stage both candidate bytes and rollback bytes for every changed target in
   same-directory temporary files while preserving supported metadata.
4. Recheck every original path and snapshot as one pre-commit barrier.
5. Replace changed targets in spec order. Each replacement is atomic only for
   that one path.
6. Reload every replaced file, compare exact bytes, run requested post-write
   verification, and perform a final snapshot barrier.

No target is replaced until all targets have passed steps 1 through 4.
Unchanged candidates still participate in both barriers so they cannot silently
drift while another target commits.

### Roll back conditionally and in reverse order

A caught failure after replacements begin attempts rollback of replaced targets
in reverse order. Rollback replaces a target only when its current bytes and
file-version snapshot still match the exact candidate written by this batch.
Detected external changes are retained and reported; they are never
intentionally overwritten.

The result status is:

- `committed`: all batch candidates were installed, reloaded, and verified;
- `rolled_back`: no candidate replacement from this batch remains after the
  caught failure;
- `partial_commit`: at least one replaced target could not be proven safe to
  restore.

Per-file states include `committed`, `unchanged`, `rolled_back`,
`not_committed`, `external_change`, and `rollback_refused`. Results include the
observed final revision when it can be read. `partial_commit` also lists
`recovery_required` paths. Detailed JSON includes candidate profiles; compact
agent output omits profiles and keeps path, state, revisions, match count, and
bounded preview diffs.

All staged temporary files are removed on success and on caught failures. They
are not a durable journal or a recovery API.

### State the concurrency boundary honestly

Snapshot comparison followed by `os.replace` is a userspace optimistic check,
not a kernel compare-and-swap primitive. A process can still mutate a path in
the narrow interval between the last comparison and replacement. The
implementation checks immediately before replacement, reloads immediately
after it, checks again before conditional rollback, and refuses rollback when a
different observed version is present. These checks reduce and detect races;
they cannot provide an absolute no-overwrite theorem against an adversarial
concurrent writer.

There is no cross-path atomic visibility. Other processes can observe the
ordered intermediate replacements. A process crash, machine failure, or power
loss can stop the operation without running conditional rollback.

## Acceptance criteria

A41 is complete when tests prove:

- version 1 and legacy specs remain compatible;
- version 2 preview and commit preserve UTF-8, GBK, UTF-16 BOM, CRLF/LF, EOF,
  and supported mode metadata;
- relative file-backed and stdin targets use their documented bases;
- a stale revision, invalid candidate, duplicate canonical target, cross-root
  target, config target, missing config, or unsupported metadata causes no
  target write;
- every candidate and rollback file is staged before the pre-commit barrier;
- a barrier race causes no batch replacement;
- a caught mid-commit failure restores already committed targets in reverse;
- an external change to a committed target makes rollback refuse that path and
  yields `partial_commit`;
- an external change to a not-yet-committed target is retained;
- success, rollback, partial recovery, and dry-run paths leave no staging
  artifacts;
- plain, detailed JSON, and compact agent output report the same truthful
  state, and failed returned batch states exit nonzero.

## Consequences

- Agents can validate a related set of existing-file edits before any of them
  changes, reducing manual recovery after late preflight failures.
- The operation is safer than a shell loop but deliberately weaker than a
  database transaction.
- Callers must handle `partial_commit` as a recovery-required outcome and
  inspect the reported live revisions before taking further action.
- Batch specs are more verbose because every target carries an explicit read
  proof. This is intentional; batch convenience does not remove authorization
  by revision.
- Durable journals, recovery commands, filesystem transactions, and
  cross-process locking require separate evidence and decisions.

## Alternatives considered

### Extend version 1 with an optional `files` field

Rejected. A distinct version makes the changed result and failure semantics
explicit and prevents ambiguous mixed single-file/batch objects.

### Write each file immediately after its own preflight

Rejected. It reproduces the late-validation partial-write problem that A41 is
intended to solve.

### Roll back unconditionally

Rejected. An unconditional rollback can erase bytes written by another process
after this batch committed a target.

### Claim an atomic multi-file transaction

Rejected. Portable per-path replacement does not create one visibility boundary
across paths, and this version has no durable recovery journal.
