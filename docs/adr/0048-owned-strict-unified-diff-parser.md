# ADR-0048: Own a strict single-file unified-diff parser in Rust

## Status

Accepted (2026-07-27)

## Context

Patch is useful to agents because known-position multiline edits avoid temporary
fragments and JSON escaping. Delegating to patch or git apply would also import
their path routing, offset search, fuzz, whitespace heuristics, environment,
and version-dependent diagnostics into the trusted write boundary.

The parser must be independently testable before CLI publication is connected.

## Decision

Rust owns a bounded parser and exact application engine with no subprocess.
The caller's FILE is always authoritative. Optional file labels and a narrowly
validated Git prelude are retained only as diagnostics.

The accepted grammar contains one ordinary file section or hunk-only input,
one or more ordered hunks, context/removal/addition lines, and the standard
explicit no-final-newline marker. Patch transport accepts LF or CRLF and rejects
bare CR, BOM, NUL, invalid headers, more than 4 MiB, more than 100,000 protocol
lines, and hunk numbers longer than 18 digits.

The engine applies at declared old and new coordinates without searching,
offset, fuzz, or whitespace normalization. Context and removals must equal the
target line exactly. Existing line endings are retained on context; additions
use the target policy's selected newline. EOF markers must describe the actual
target and may only create the final output line.

Creation/deletion headers, multiple file sections, binary data, mode changes,
rename/copy metadata, overlapping or out-of-order hunks, malformed counts, and
context-only hunks fail before candidate preparation.

The language-independent patch vectors are a permanent Rust unit gate. CLI
integration must reuse the shared candidate and publication state machines; it
may not add an alternate writer.

## Consequences

- Patch behavior is deterministic and independent of installed Git tooling.
- Header paths never acquire filesystem authority.
- Parser failures cannot touch target bytes.
- Strictness rejects patches that a human-oriented tool might relocate; agents
  must regenerate against the establishing revision.

## Alternatives considered

### Invoke git apply with safety flags

Rejected because its parser, path semantics, attributes, and diagnostics are
external mutable dependencies.

### Support offset or whitespace fuzz

Rejected because a revision-bound agent edit should fail when its exact proof
no longer matches.

### Reuse structured-edit JSON for patch text

Rejected because unified diff has distinct EOF, coordinate, and context
semantics worth modeling directly.

## References

- ADR-0014
- ADR-0024
- ADR-0044
- ADR-0045
- docs/rust-full-core-roadmap.md
