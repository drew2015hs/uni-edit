# ADR-0014: Preflight candidate bytes and compare the loaded snapshot before replacement

## Status

Accepted (2026-07-23)

## Context

The write path previously encoded and atomically replaced the destination
before running `verify`. A candidate that violated the configured newline,
encoding, BOM, or text-safety policy could therefore remain on disk even when
the response reported `verified.ok=false`; the CLI also returned success.

The caller-supplied hash was checked only when the file was loaded. Another
writer could change the destination while uni-edit prepared its replacement,
and the later `os.replace` would overwrite that change.

Atomic replacement changes inode identity. The implementation preserved mode
but made no explicit promise for hardlinks, ownership, extended attributes,
ACLs, flags, or timestamps. A broad "permission-preserving" claim hid these
platform-dependent semantics.

## Decision

All core writes use the following sequence:

1. Open and read the destination while capturing `fstat` before and after the
   read. Reject a changing read or a path whose linked identity no longer
   matches the opened file.
2. Apply the semantic edit in memory.
3. Encode the complete candidate bytes and profile them with the effective
   rule, without touching the destination.
4. Reject the candidate unless it decodes to the requested text, round-trips
   byte-for-byte, contains no unsafe C0/DEL controls, and satisfies encoding,
   BOM, ambiguity, and newline policy.
5. Write and `fsync` a sibling temporary file, then prepare supported metadata.
6. Immediately before `os.replace`, re-read the destination and compare both
   bytes and `(device, inode, size, mtime_ns, ctime_ns)` with the loaded
   snapshot. Reject an observed difference as `concurrent_modification`.
7. Atomically replace the path and confirm that a post-write reload contains
   the candidate bytes.

Candidate validation is mandatory even when the API caller does not request
the optional post-write verification payload. JSON CLI writes continue to run
post-write verification, and any `verified.ok=false` result produces a nonzero
exit status.

Unsafe existing content and unsafe candidates are not writable through an
override in this stage. A future explicit binary policy would require its own
threat model and ADR.

### Metadata policy

The supported guarantee is intentionally narrow:

- preserve POSIX mode;
- preserve owner/group when the process has permission, otherwise abort before
  replacement;
- copy every extended attribute when the runtime exposes list/get/set xattr
  APIs, and abort on a partial copy;
- reject files with more than one hardlink because replacement would silently
  split the link topology;
- reject nonzero platform file flags rather than risk changing their meaning;
- do not promise inode identity, timestamp preservation, or ACL preservation.

Replacement always creates a new inode and naturally changes timestamps.
Python runtimes without extended-attribute APIs cannot provide an xattr
guarantee. Repositories that rely on inode identity, ACLs, hardlink topology,
file flags, or unavailable metadata APIs must mark those paths unmanaged.

## Consequences

Positive:

- a policy-invalid candidate cannot become the destination;
- candidate failures are structured, nonzero, and leave original bytes intact;
- sparse NUL/control insertion is rejected even when the old one-percent
  `text_like` heuristic would have classified the file as text;
- a concurrent edit observed through the final comparison is not overwritten;
- hardlink topology is protected by refusal instead of silent breakage;
- mode and supported ownership/xattr metadata have focused regression
  coverage.

Costs and limits:

- writes perform candidate profiling plus a final full-file read, increasing
  latency in exchange for a stronger safety boundary;
- the final comparison is optimistic userspace compare-and-swap, not a kernel
  transaction. POSIX offers no portable conditional rename, so a very small
  race remains between the last comparison and `os.replace`;
- another writer can also mutate the new file after replacement; the reload
  detects this when observed but does not roll back another process's work;
- xattr preservation depends on runtime APIs and ACL semantics remain
  platform-specific;
- files with hardlinks or flags must be handled outside uni-edit or first moved
  to an explicitly supported metadata model.

## Rejected alternatives

### Verify only after replacement

Rejected because reporting failure does not repair bytes already placed on
disk.

### Roll back after a failed post-write verify

Rejected because rollback adds another race and can overwrite a concurrent
writer. Candidate validation prevents the tool's own invalid output before the
first mutation.

### Trust only the caller's expected hash

Rejected because it proves what the caller read, not that the destination
remained unchanged while the edit was prepared.

### Claim complete metadata preservation

Rejected because inode identity necessarily changes and ACL/xattr/flag APIs
are not portable. Refusal and a narrow documented contract are safer than an
unverifiable guarantee.

### Edit the original inode in place

Rejected because a crash or partial write could corrupt the only copy and
would weaken the project's byte-preservation goal.

## References

- Audit findings A10, A11, A12, and A15
- ADR-0012
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `README.md`
