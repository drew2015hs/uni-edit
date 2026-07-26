# ADR-0046: Share one ownership-proving native creation state machine

## Status

Accepted (2026-07-27)

## Context

ADR-0027 defines absence-based creation and ADR-0018 defines proposal-first
initialization. The Python implementation currently reaches those outcomes
through two exclusive-write implementations with different cleanup strength.
The complete Rust product needs one boundary that can be tested at every I/O
transition and reused by both user content and generated proposals.

Exclusive open proves that no directory entry was overwritten. It does not by
itself prove that a path still belongs to this invocation after a partial
write, close failure, reload race, or post-create validation failure.

## Decision

Rust owns one generic exclusive creation state machine. Callers prepare and
validate all candidate bytes before entering it, then supply a post-create
validator for command-specific policy and result construction.

The state machine performs these transitions in order:

1. provide an early diagnostic for any existing directory entry and require an
   existing parent directory;
2. open the target with create-new semantics, which is the authoritative
   absence boundary;
3. write in observed chunks, sync the file, snapshot metadata from the open
   handle, and explicitly close where the platform reports close errors;
4. reload through the pathname and require exact bytes and the same stable file
   version; and
5. run the caller's post-create validation before reporting success.

All transitions are behind a CreationIo trait so partial writes and failures at
write, sync, snapshot, close, reload, validation, and cleanup can be injected
deterministically.

After any caught failure following exclusive open, cleanup is conditional.
The path is removed only when it is still a regular file, has the same stable
identity and version captured from the creating handle, and contains exactly
the bytes known to have been written. The checks are repeated immediately
before unlink. If identity is unavailable, proof fails closed. A missing path
needs no recovery. A retained or unprovable entry produces
create_recovery_required with the original cause and target in structured
details. The portable final check/unlink race documented by ADR-0027 remains.

Create and init share this mechanism. They may translate collision diagnostics
to their public command-specific codes, but neither receives overwrite,
automatic parent creation, or weaker cleanup privileges. Init additionally
uses the same exact-byte reload check for proposal output.

## Consequences

- Fault behavior is one tested product invariant instead of command-specific
  best effort.
- External files and symlink replacements survive recovery attempts.
- A platform without stable file identity may retain an owned partial file and
  request inspection instead of risking deletion.
- Candidate generation stays separate from filesystem authority, so encoding,
  newline, scan, and policy failures occur before a directory entry is created.

## Alternatives considered

### Keep a smaller writer for init

Rejected. Generated configuration is security-sensitive and does not justify
weaker recovery behavior.

### Delete the target unconditionally after a caught error

Rejected. The pathname may already name another process's file or symlink.

### Stage and rename with a preflight absence check

Rejected. A preflight check is not an atomic no-replace boundary on every
supported platform.

## References

- ADR-0018
- ADR-0027
- ADR-0045
- docs/rust-full-core-roadmap.md
