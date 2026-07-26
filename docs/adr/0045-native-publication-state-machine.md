# ADR-0045: Use one fail-closed native publication state machine

## Status

Accepted (2026-07-27)

## Context

ADR-0014 requires validated candidate bytes, same-directory staging, metadata
preservation, an optimistic final comparison, atomic per-path replacement, and
an exact post-write reload. ADR-0044 further requires publication to consume
the immutable candidate produced by preview instead of applying or encoding an
edit again.

The Rust candidate currently retains the target snapshot and the resolved
configuration values. It does not retain the configuration file snapshot or
whether configuration was explicit or discovered. A nearer configuration could
therefore appear, or the selected configuration could change, after planning.
Checking only the target would let the active write policy drift at the final
boundary.

Write failures also occur on both sides of the replacement boundary. Before
replacement, the original must remain authoritative and temporary artifacts
must either be removed or reported. After replacement, automatic rollback
could overwrite a concurrent writer, so a reload or verification failure needs
a truthful committed-but-unverified state rather than a hidden rollback.

## Decision

### Freeze both target and policy inputs

Every loaded configuration records:

- whether it was explicitly selected or discovered;
- the exact selected config path, if any;
- the config file bytes and handle-derived metadata snapshot used for parsing.

Immediately before replacement, publication:

1. proves the original target bytes, identity, size, timestamps, and supported
   metadata still match the candidate plan;
2. proves the selected config snapshot is unchanged;
3. repeats explicit selection or discovery and proves the same config remains
   active;
4. proves the effective encoding, newline, managed state, and matched rule are
   unchanged.

An initially unconfigured path also participates in this barrier: appearance
of a new discoverable .uni-edit.toml makes the plan stale. Configuration is
checked again after replacement as part of post-write verification. A stale
target or policy fails as concurrent_modification; the command never silently
replans.

### Centralize existing-file publication

All existing-file commands use one library state machine. It accepts only a
PreparedCandidate and never receives semantic edit arguments.

For a changed candidate the sequence is:

1. exclusively create a sibling staging file with a process-local unique name;
2. write all stored candidate bytes;
3. sync file contents;
4. close the staging handle;
5. copy supported owner/group, POSIX mode, and every available extended
   attribute;
6. sync the staged file again after metadata changes;
7. run the target and configuration barrier;
8. atomically replace the destination within the same directory;
9. reload the destination, compare exact bytes, recheck configuration, and run
   built-in verification.

An unchanged candidate skips staging and replacement but still runs both
snapshot barriers, reloads exact bytes, and verifies. A no-op is therefore not
permission to ignore a concurrent change.

Production I/O is behind an internal PublicationIo boundary. Tests can inject
failures at create, write, sync, close, metadata, barrier, replace, reload,
configuration, and verification without a shipping fault-control environment
variable.

### Make cleanup and post-commit state explicit

Before replacement, any failure triggers conditional staging cleanup. If
cleanup succeeds, the original failure code is returned. If cleanup cannot be
proved, the result is write_recovery_required and includes the retained
staging path plus the original cause.

After replacement, the staging entry no longer exists. Reload, policy, or
verification failures keep their underlying error code for compatibility and
add:

- publication_state: committed_unverified;
- the target in recovery_required;
- the exact planned candidate revision.

The tool does not automatically roll back after replacement. The live path may
already contain an external writer's bytes, and an unconditional rollback would
violate the same concurrency rule the product exists to enforce.

### Preserve a narrow metadata contract

On Unix, publication preserves owner/group when permitted, POSIX mode, and all
extended attributes exposed by the platform API. Listing xattrs may report that
the filesystem does not support them; a failure after listing begins is fatal.
Hard-linked files and nonzero file flags remain rejected.

On platforms without POSIX metadata or xattr APIs, publication preserves the
portable readonly attribute when supported and does not claim a stronger
guarantee. The three-platform corpus and release gate remain the authority for
actual host behavior.

The staging file is data-synced before and after metadata preparation. This ADR
does not claim durable cross-path transactions or power-loss recovery; those
remain outside ADR-0032's boundary.

## Consequences

- Previewed hashes identify the only bytes the writer may publish.
- A target cannot be written under a silently changed or newly discovered
  configuration.
- Every caught pre-commit failure either leaves no staging entry or reports the
  exact recovery path.
- Post-commit failures are operationally honest and do not risk erasing a
  concurrent change.
- Configuration snapshots add a small amount of memory per loaded target; this
  is acceptable because config files are bounded operational inputs and batch
  limits remain a later gate.
- The Rust standard library does not expose close errors through Drop on every
  platform. The Unix production adapter performs an explicit close syscall;
  other adapters use their strongest available close primitive, while the
  state machine's close-failure behavior remains deterministically tested.

## Acceptance criteria

- Tests inject every publication boundary failure and prove the target and
  staging-tree outcome.
- A final target race preserves the external bytes.
- Config mutation, replacement, removal, and newly discovered configuration
  make a plan stale before replacement.
- Changed and unchanged publications reload exact candidate bytes and include a
  successful built-in verification result.
- POSIX mode and supported xattrs survive replacement; hardlinks and flags fail
  before mutation.
- Public replace corpus cases pass with no staging artifacts.

## Alternatives considered

### Re-resolve configuration and adopt the new policy

Rejected. It would publish bytes planned under a different authorization and
make preview hashes misleading.

### Keep configuration values but not source identity

Rejected. Equal effective values do not prove that the same reviewed policy is
active, and an intervening invalid configuration must not be ignored.

### Roll back any post-replacement failure

Rejected. The current path may contain a concurrent writer's data. Conditional
rollback belongs to the explicit batch state machine in ADR-0032, where both
candidate and rollback identities are tracked.

### Implement a writer in every command

Rejected. Duplicated publication code would inevitably create different race,
metadata, cleanup, and reporting behavior across replace, patch, and apply.

## References

- ADR-0014
- ADR-0032
- ADR-0039
- ADR-0044
- docs/rust-full-core-roadmap.md
