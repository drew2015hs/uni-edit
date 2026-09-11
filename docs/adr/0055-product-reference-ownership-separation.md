# ADR-0055: Separate product and reference repository ownership

## Status

Accepted (2026-09-11)

## Context

Since the native cutover (ADR-0051), the installed product is Rust-only and
Python is the differential oracle. The repository layout still presents
`rust-core/` and `src/uni_edit/` as peer top-level implementations. Agents,
contributors, searches, and CI can therefore place product work in the
reference tree, restore Python as an accidental production backend, or package
reference code into native archives. The agent ergonomics roadmap makes this
separation the hard gate (E0-R) before typed transport (E1), because typed
tool implementations must land in an unambiguously product-owned tree.

## Decision

Keep the monorepo and make ownership visibly asymmetric and machine-enforced.

### Move to a product-owned crate tree

The Rust product moves from `rust-core/` to `crates/`:

- `crates/uni-edit-core` - production Rust safety and edit semantics;
- `crates/uni-edit-cli` - production CLI and release binary;
- `crates/uni-edit-typed` - reserved; created only when E1 lands.

Moving existing crates is a mechanical relocation. `crates/uni-edit-typed` is
not created in E0-R.

### Move Python to a reference-owned tree

`src/uni_edit/` moves to `reference/python/`. The distribution, import
package, and executable keep the names `uni-edit-reference` and
`uni_edit_reference` during E0-R; a later staged rename with compatibility
aliases may align package names with the tree, evaluated separately.
`corpus/`, portable vectors, and shared fixtures remain top-level shared
contracts consumed by both sides.

### Point all production wiring at Rust only

Host manifests, adapters, hooks, installers, release assembly, the repository
`./uni-edit` wrapper, doctor expectations, and CI workflows reference only
Rust product entry points and product paths. Packaging and release artifacts
exclude the Python reference; a maintainer-only reference package may be
built deliberately but never ships as product.

### Enforce ownership with machine checks

Repository checks fail when:

- a production crate, build script, adapter, hook, installer, or host manifest
  imports, executes, or packages reference code or invokes
  `uni-edit-reference`;
- a native archive contains the Python reference or requires Python at
  runtime;
- typed server or tool code appears under the reference tree;
- a production feature is implemented only in Python without an explicit
  oracle, fixture, or differential-test justification;
- a release or host test exercises the reference while claiming product
  proof.

CI distinguishes `native-product-tests`, `reference-python-tests`,
`differential-product-reference`, and `installed-native-smoke` roles by name.
Agent guidance states that new production behavior lands in the product crate
tree and that reference changes must justify their oracle or fixture purpose.

### Migrate as a dedicated structural series

The separation lands as structural commits without typed-tool feature changes:
preserve file history, update imports, packaging, manifests, documentation
links, and agent guidance mechanically, move tests into explicit
product/reference groups, and keep the complete corpus and release evidence
green after each commit. No safety refactor mixes into the relocation.

## Consequences

All `rust-core/` path references - CI workflows, the repository wrapper,
doctor defaults, packaging, documentation, and agent guidance - must move in
the same series, and the full Rust, reference, differential corpus, release,
and archive gates must pass after relocation. Contributors gain an unambiguous
place for product and reference work, and E1 can be scheduled after the exit
gate. Python remains independently runnable as the oracle; nothing about its
differential role changes.

## Acceptance criteria

- `crates/uni-edit-core` and `crates/uni-edit-cli` build with pinned toolchain
  gates; `crates/uni-edit-typed` does not exist yet.
- `reference/python` runs the reference suite and differential corpus
  independently green under the `uni-edit-reference` command.
- Installed native product and archive smoke pass with Python absent from the
  child runtime.
- Product crates, adapters, hooks, installers, manifests, and release
  assemblies contain no reference dependency, proven by the machine checks.
- CI job names distinguish product, reference, differential, and installed
  smoke roles.
- Agent guidance and automated checks reject reference-first production work.
- The complete existing corpus and release evidence remain valid after
  relocation, and `python scripts/docs_checks.py` stays green.

## Outcome

Landed on 2026-09-11 as three structural commits: the Rust product moved to
a `crates/` workspace (`uni-edit-core` library, `uni-edit-cli` binary) with
the repository wrapper, hooks, CI, packaging, and tests repointed; the
Python reference moved to `reference/python` with its own README, LICENSE,
and packaging while the root pyproject keeps only quality tool config; and
`scripts/ownership_checks.py` now fails when product wiring references the
reference tree, when legacy `rust-core/` or `src/uni_edit/` paths reappear,
or when CI stops naming the native-product and reference-package roles.
The reference launcher keeps the `uni-edit-reference` name. The full Rust
(135 tests), Python (255 tests), differential corpus, and documentation
gates stayed green after each relocation.

## Alternatives considered

### Rename the Python package in the same series

Rejected. A distribution/import rename multiplies compatibility risk during a
structural move; staged aliases can follow without weakening the boundary.

### Split product and reference into separate repositories

Rejected. A monorepo keeps same-version corpus, vectors, ADRs, and release
evidence synchronized; splitting requires a later ADR proving equivalent
pairing.

### Keep the layout and rely on documentation

Rejected. Prose already failed to prevent peer-implementation ambiguity;
machine-enforced checks and asymmetric directories are the roadmap's gate.

## References

- ADR-0039
- ADR-0050
- ADR-0051
- docs/agent-ergonomics-roadmap.md
- docs/findings/2026-07-23-deep-audit-and-roadmap.md
