# ADR-0041: Separate the native library and model Git as a byte-preserving process boundary

## Status

Accepted (2026-07-27)

## Context

The first Rust increment was a single binary crate. Its command dispatch, error
model, rendering, configuration, profiling, and read logic all lived behind
`main.rs`. That was sufficient to prove read-only differential parity, but it
is the wrong dependency direction for a complete product: non-mutating
diagnostics, candidate construction, writers, and recovery tests need reusable
library APIs that do not invoke the CLI.

Git is the first external process dependency required by the native expansion.
It carries file names through NUL-delimited byte streams, may materialize
working-tree-filtered bytes, and has several ordinary non-zero outcomes.
Calling a shell, decoding output prematurely, or hiding process creation inside
diagnostic functions would make quoting, path, and failure behavior difficult
to test.

## Decision

Make `rust-core` a library-plus-binary package. The library owns the error
model and product modules. The binary owns argument parsing, presentation, and
process exit only. Modules may return typed or ordered JSON-compatible values,
but they do not print or terminate the process.

Introduce one narrow command-runner interface. A production implementation
uses `std::process::Command` with an exact program and argument vector,
captured stdout/stderr, inherited environment, null stdin, and no shell.
Implementation-local tests provide scripted runners. The shipping CLI exposes
no environment variable or flag that changes process outcomes.

The Git module owns:

- repository-root discovery;
- NUL-delimited worktree, index, rename/copy, and untracked path collection;
- deterministic de-duplication in Python-oracle order;
- HEAD-first, index-second baseline selection;
- `git cat-file --filters --path=...` materialization so attributes and
  working-tree filters are honored;
- stable classification of missing Git, non-repository, command failure, and
  malformed protocol output.

Keep Git path fields as operating-system paths until presentation. On Unix,
NUL-delimited bytes become `OsString` without UTF-8 loss. On non-Unix
platforms, Git path fields must be valid UTF-8 or fail explicitly; lossy
decoding is permitted only for human error text. NUL remains the sole protocol
separator.

## Consequences

- Pure library code can be tested without spawning the CLI.
- Git failure and race tests can be deterministic without production
  backdoors.
- Non-UTF-8 Unix paths remain addressable through the native Git layer.
- Windows rejects a Git path it cannot represent instead of silently targeting
  a different path.
- The binary remains larger than the desired final thin adapter during
  migration; command parsing and rendering move incrementally as their modules
  land.
- Python remains the behavioral oracle, not a runtime dependency or fallback.

## Acceptance criteria

- The existing 27 Rust differential cases remain byte-for-byte green after the
  crate split.
- Rust fmt, clippy with warnings denied, unit tests, and locked release build
  pass.
- Git parser tests cover NUL paths, ordinary statuses, rename/copy pairs,
  malformed fields, non-ASCII names, ordering, and de-duplication.
- No Git command is assembled as shell text.
- No production fault-injection flag or environment variable is introduced.

## Alternatives considered

### Keep a binary-only crate

Rejected. It forces diagnostics and writers to depend on CLI state and makes
fault testing either indirect or invasive.

### Reuse the Python implementation for Git behavior

Rejected. The installed product must work without Python and must never switch
engines silently.

### Parse porcelain text split on lines

Rejected. Quoting, escapes, tabs, newlines, and non-ASCII paths make line-based
Git output unsafe as a file-selection protocol.

### Add a general subprocess framework

Rejected. The product needs a small injectable boundary, not a second command
execution platform.

## References

- ADR-0013 (checkout-filtered Git baselines and byte-safe paths)
- ADR-0032 (all-preflight batch apply)
- ADR-0039 (complete native product and no fallback)
- ADR-0040 (three-layer contract strategy)
- docs/rust-full-core-roadmap.md
