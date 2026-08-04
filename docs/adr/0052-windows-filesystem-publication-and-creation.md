# ADR-0052: Bind Windows publication and creation to stable handle evidence

## Status

Accepted (2026-08-04)

## Context

ADR-0045 and ADR-0046 define fail-closed state machines for existing-file
publication and exclusive creation. Native Windows review found two host-specific
gaps behind otherwise portable abstractions:

- publication closes the writable staging handle, applies portable readonly
  metadata, reopens the stage with `File::open`, and calls `sync_all`; Windows
  maps that reopen to a read-only handle, while `FlushFileBuffers` requires a
  handle opened for writing, so ordinary `replace`, `patch`, and `apply` fail
  with access denied;
- creation records version metadata while the writable handle is still open and
  compares it with a path reopened after close. Windows may finalize write-time
  metadata on handle close, so comparing the pre-close and post-close versions
  can report a false concurrent modification even when the bytes and file
  identity remain owned by uni-edit.

The Python reference has the same creation timing shape. Its generic
`file_version` also includes `st_ctime_ns`; on Windows that field is creation
time, not the NTFS change time used by the Rust implementation.

These are Windows host semantics, not a reason to alter the proven Unix call
chain or weaken the general concurrency contract.

## Decision

### Keep the staging handle writable through metadata sync on Windows

On Windows, publication reopens a prepared staging file with write access before
calling `sync_all`. The portable `PublicationIo` state machine and its ordering
remain unchanged. Unix continues to use its existing read-open metadata sync
path, preserving the already certified behavior and descriptor lifecycle.

Readonly metadata is still applied before the second sync. Because Windows
refuses a new write handle for a readonly staging file, the Windows adapter
briefly clears only the staging file's readonly bit, opens the write handle,
restores the bit while that handle remains valid, and then flushes through the
opened handle. The Windows integration test covers this exact sequence. Any
failure occurs before replacement and cleans or reports the exact staging
artifact.

Windows also refuses to replace a destination carrying the readonly attribute.
After the target and configuration barriers have both passed, the Windows
adapter therefore clears only that target bit immediately before rename. The
staging file already carries the preserved readonly metadata, so a successful
replacement restores the contract atomically with the new directory entry. If
rename fails, the adapter restores the original target permissions; if that
restoration cannot be proved, it reports both target and staging paths as
recovery-required. Non-Windows replacement remains the existing direct rename.

### Rebaseline created-file metadata after close on Windows

The creation state machine keeps the original pre-close snapshot for recovery
from write, sync, snapshot, or close failures. After a successful close, Windows
performs a normal reload and treats that exact post-close snapshot as the
committed creation baseline. It proves:

- the bytes equal the complete candidate;
- the path still resolves to a regular file;
- the file identity matches the handle-derived identity captured before close.

Subsequent validation failure cleanup is conditional on the post-close baseline,
so delayed timestamp finalization is not mistaken for an external writer while
identity replacement and byte changes remain protected.

Non-Windows creation keeps the existing full pre-close/post-close version
comparison unchanged.

### Align the Python reference without pretending `st_ctime_ns` is NTFS change time

On Windows, the Python reference compares identity, size, and last-write time in
its generic version tuple and rebaselines successful creation from a post-close
snapshot before validation. The reference does not claim that Python
`os.stat_result` exposes NTFS `ChangeTime`.

On non-Windows hosts, the existing device/inode/size/mtime/ctime tuple and
creation flow remain unchanged.

## Consequences

- Existing-file writes can complete on stable Rust Windows without relaxing
  metadata or pre-replacement barriers.
- Windows creation no longer converts handle-close timestamp finalization into a
  false concurrent modification.
- A same-identity, same-byte metadata-only race during the narrow Windows close
  boundary is not inferred from creation-time data unavailable to the Python
  reference. Rust still records native `ChangeTime` for ordinary snapshots and
  all later barriers.
- Unix publication, creation, metadata preservation, close handling, and tests
  retain their existing implementation paths.

## Acceptance criteria

- Real Windows `replace`, `patch`, and `apply` publish exact verified bytes with
  no staging artifact, including targets whose readonly metadata must survive.
- A Windows publication test exercises the second sync after readonly metadata
  preparation and the final replacement of a readonly destination.
- Repeated Windows exclusive creates do not report spurious concurrent changes.
- Injected external replacement or byte mutation is retained and reported rather
  than deleted.
- Python Windows create and replace smoke pass, while non-Windows creation and
  publication regression suites remain unchanged.
- Locked fmt, clippy, Rust tests, Python tests, corpus, and native smoke pass.

## Outcome

Implemented and verified on 2026-08-04. Windows publication now retains the
write access required for post-metadata flushes and handles readonly staging and
destination attributes without weakening precommit barriers. Windows creation
rebaselines only after a successful close while preserving identity, exact-byte,
and conditional-cleanup proofs.

Focused fault tests, real readonly writes, the complete Rust and Python suites,
both corpus implementations, standalone native certification, and direct release
CLI mutation smoke passed. Non-Windows publication and creation production paths
remain unchanged.

## Alternatives considered

### Skip the second staging sync on Windows

Rejected. It would hide the access-mode bug by weakening ADR-0045's durability
boundary for one advertised platform.

### Sync before applying metadata and omit the post-metadata sync

Rejected. The state machine intentionally syncs after metadata preparation; the
correct fix is to obtain an appropriate handle, not reorder the contract.

### Ignore all timestamps in Windows creation

Rejected. Identity and exact bytes are necessary but not sufficient for the
ordinary snapshot model. Only the close-boundary comparison is rebaselined; the
native Rust snapshot continues to carry last-write and change time.

### Change the cross-platform creation trait to return a new handle lifecycle

Rejected. A Windows-only post-close rebaseline is smaller, keeps injected state
machine tests stable, and avoids perturbing certified Unix behavior.

## Related decisions

- ADR-0014
- ADR-0045
- ADR-0046
- ADR-0050
