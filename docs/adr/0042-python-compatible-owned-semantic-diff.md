# ADR-0042: Own a Python-compatible semantic diff algorithm

## Status

Accepted (2026-07-27; amended 2026-12-06 for A103, Git object names on
Windows)

## Context

`uni-edit diff` and every dry-run preview expose a decoded unified diff as part
of the public JSON and agent contracts. The Python reference builds that output
with `str.splitlines()`, `difflib.SequenceMatcher`, grouped opcodes with three
context lines, and exact prefix truncation. These details affect repeated-line
tie breaking, files longer than 200 lines, hunk boundaries, zero-length range
formatting, line counts, and the exact text an agent reviews before authorizing
a write.

General Rust diff crates optimize for their own algorithms and presentation.
They do not promise Python's earliest-match tie breaking, one-percent
auto-popularity rule, or grouped-opcode behavior. Calling Python would violate
the native product requirement, while asking Git for a textual diff would lose
uni-edit's decoded encoding and newline-profile semantics.

## Decision

Implement and own the small deterministic semantic-diff algorithm in the Rust
library. Its observable contract is:

- normalize CRLF and CR to LF before comparison;
- split decoded text with Python `str.splitlines()` boundaries and without line
  terminators;
- reproduce `SequenceMatcher` matching blocks, earliest-match tie breaking,
  the `len(b) >= 200` auto-popularity threshold, opcode construction, and
  three-line grouped context;
- reproduce unified zero-length range formatting and header/hunk ordering;
- compute the complete diff first, then expose the exact first
  `--max-diff-lines` lines and complete/shown counts;
- treat byte-only newline or encoding changes as `changed=true` and
  `semantic_changed=false`, reporting those differences through ordered profile
  changes instead of inventing text changes.

The Git source, rename path, index fallback, and worktree-filter materialization
remain owned by the byte-preserving boundary from ADR-0041. Semantic diffing
never shells out and never invokes Python.

Add `corpus/vectors/semantic-diff.json` as the language-neutral pure contract.
Both Python and Rust tests consume the same cases. Rust real-repository tests
cover HEAD, index/rename, untracked, worktree-filter, legacy-encoding, newline-
only, output-presentation, and safety failures. During implementation, seeded
randomized and auto-popularity differential runs compare complete Python and
Rust JSON payloads; stable edge cases are retained in the shared vector.

## Consequences

- Preview output remains reviewable and byte-for-byte predictable across the
  Python reference and native product.
- Repeated lines and large generated files do not silently change hunk choices
  during migration.
- The owned algorithm adds code that must be maintained, but it has no runtime
  dependency and is isolated from mutation and filesystem publication.
- A future algorithm change is a public-contract change requiring new vectors
  and an ADR rather than an incidental dependency upgrade.

## Acceptance criteria

- Both implementations pass every semantic-diff vector exactly.
- Rust integration tests prove Git baseline sources, paths, filters, legacy
  decoding, newline-only changes, truncation, and all three presentations.
- Seeded randomized cases and cases above the auto-popularity threshold produce
  identical detailed JSON in Python and Rust.
- Rust formatting, warnings-as-errors clippy, unit/integration tests, the locked
  release build, and the existing read-only corpus remain green.
- The shipping Rust command contains no Python or shell fallback.

## Alternatives considered

### Use a general Rust diff crate

Rejected. Similar-looking hunks are insufficient because hunk text and counts
are already part of the agent authorization contract, and common algorithms
differ on repeated lines and large inputs.

### Invoke Python's `difflib`

Rejected. The installed native product must be complete without Python and must
not switch engines according to host state.

### Delegate rendering to `git diff`

Rejected. Git compares repository bytes and attributes according to its own
text rules; uni-edit must compare safely decoded text while reporting encoding,
BOM, and newline-profile changes separately.

### Specify only semantic equivalence

Rejected. Agents and tests consume exact hunk boundaries, line counts, and
truncation. Weakening the contract would make review output drift at the point
where the product is intended to reduce editing risk.

## References

- ADR-0013 (checkout-filtered Git baselines and byte-safe paths)
- ADR-0039 (complete native product and no fallback)
- ADR-0040 (three-layer contract strategy)
- ADR-0041 (native library and exact-argv Git boundary)
- `docs/rust-full-core-roadmap.md`

## Amendment (2026-12-06, A103)

On Windows the Rust diff reported every tracked file below the repository
root as untracked and printed the whole file as added. The path relative to
the Git root came from the file system, with backslashes, and was used in the
object names `HEAD:<path>` and `:<path>`. Git resolves those names only with
forward slashes, so the baseline was never found. A file in the root has no
separator, and every diff test and recorded case used a root file.

`git::tree_path` now builds the relative path with forward slashes on every
platform. `relative_path`, `baseline_path` and the labels of the diff
therefore use Git's spelling on Windows as well. `verify --changed` was not
affected: it takes its paths from Git output.

The Python reference was not checked for the same defect on Windows, and no
recorded case uses a nested path.
