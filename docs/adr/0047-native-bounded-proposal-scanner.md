# ADR-0047: Make native onboarding deterministic, bounded, and proposal-only

## Status

Accepted (2026-07-27)

## Context

ADR-0018 defines conservative proposal-first onboarding. A native port must not
turn filesystem traversal order, generated directories, symlinks, undecodable
paths, or output publication into implicit policy authority. It must also reuse
the stronger creation recovery contract introduced by ADR-0046.

## Decision

The Rust scanner canonicalizes the scan root once, confines the proposal path
to that root while preserving its final directory entry, and never follows
symlinks. At every directory it processes regular filenames in stable lexical
order and then recurses through stable lexical directory names, matching the
reference walk order. Version-control, dependency, cache, build, and virtual
environment directories are excluded by name.

The file-count limit is global and counts encountered regular files before
profiling. The byte limit applies per file and is checked from metadata before
reading. Limit stops, oversize files, read failures, and directory enumeration
failures are reported in skipped diagnostics. Symlinks and known generated
trees are excluded rather than classified.

Profiling uses an in-memory unmanaged auto-encoding policy. Only concrete
encoding, BOM, or newline risks become active exact-path proposal rules.
Ambiguous, uncertain, binary-like, unprofiled, or non-Unicode paths remain
commented manual-review entries. The generated defaults remain managed=false;
the command never writes or renames .uni-edit.toml.

Proposal bytes are UTF-8 with LF and mode 0644 subject to the process umask.
They are published with the same exact-byte reload and ownership-proving
exclusive creation state machine as create. Existing files, directories, or
symlinks map to proposal_exists, including a collision after scanning. Parent
directories are never created.

## Consequences

- Identical trees and bounds produce identical proposal bytes on each platform.
- Discovery cannot activate policy or broaden a glob.
- Large and generated trees cannot make onboarding unbounded.
- A proposal write receives the same race and recovery guarantees as ordinary
  exclusive creation.
- Non-Unicode filenames are reviewable evidence, not silently lossy active
  rules.

## Alternatives considered

### Use a recursive walk dependency with platform-default order

Rejected because traversal order would become observable proposal order.

### Emit rules for ambiguous files using the first decoder

Rejected because discovery is not encoding authorization.

### Write .uni-edit.toml directly

Rejected because profiling evidence does not authorize repository-wide
enforcement.

## References

- ADR-0018
- ADR-0027
- ADR-0046
- docs/rust-full-core-roadmap.md
