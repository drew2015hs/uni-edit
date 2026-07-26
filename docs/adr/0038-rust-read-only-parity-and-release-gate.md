# ADR-0038: Harden Rust read-only parity and make its gate release-blocking

## Status

Accepted (2026-07-26)

## Context

ADR-0037 delivered the first parallel Rust increment for the read-only command
surface, but a follow-up audit found that its evidence and release gate were
too narrow for a byte-fidelity tool.

First, `encoding_rs::GBK` implements the web/WHATWG decoder rather than
Python's strict `gbk` codec, which is the repository's reference behavior.
An exhaustive comparison of every one- and two-byte input found no mapping
differences where both decoders succeed, but found 2,407 inputs accepted only
by `encoding_rs` (40,710 accepted inputs versus Python's 38,303). This could
classify invalid CP936 bytes as valid GBK in the Rust core.

Second, the 22-case Rust slice covered core read behavior but not the public
help surface, `inspect --field`, or plain rendering for `inspect`, `policy`,
and `config check`. Those commands therefore differed even though JSON/agent
paths passed.

Third, the Rust test could build on demand or skip when Cargo was unavailable.
CI had no pinned Rust version, rustfmt or clippy gate, Rust unit tests, platform
matrix, release dependency, or check that `rust-core/Cargo.toml` matched the
authoritative package version. A Python release could therefore pass while the
parallel core was absent or stale.

The same audit also found that documentation discovery entered generated
dependency trees such as `.opencode/node_modules`, so unrelated third-party
Markdown links could fail the repository documentation suite.

## Decision

### Match Python strict GBK before decoding

Keep `encoding_rs` for byte-to-Unicode mappings, but put a Python-CP936
compatibility filter in front of it. The filter rejects standalone `0x80`,
invalid lead/trail structure, and the unassigned double-byte ranges accepted
only by the web decoder.

Lock that correction with an exhaustive Rust unit test over every one- and
two-byte input. For every accepted input, hash its width, raw bytes, UTF-8
length, and UTF-8 result. The accepted count must be 38,303 and the
Python-derived SHA-256 digest must be
`4bb7e368b6280a4e8271848e0b444f6acee8f9ae031213c5d1adde30094bd20c`.
Representative web-only and ordinary Chinese sequences are asserted
separately for readable failure diagnostics.

### Expand the recorded read-only contract

The Rust core must match the reference CLI for:

- root and implemented-subcommand help;
- plain, detailed JSON, and compact agent presentations;
- `inspect --field` in all three presentations;
- rejection at a Python-strict GBK boundary.

Five recorded scenarios extend the complete corpus from 48 to 53 and the
explicit Rust slice from 22 to 27 cases. Write commands remain Python-only;
this ADR does not authorize distributing the Rust binary as a complete
standalone replacement.

### Make Rust a required release gate

Pin Rust 1.94.1 in `rust-toolchain.toml`. On Linux, macOS, and Windows, CI must
run all of the following before the Python build or tagged release can pass:

- `cargo fmt --check`;
- `cargo clippy --all-targets --locked -- -D warnings`;
- locked Rust unit tests;
- a locked release build;
- the 27-case Python/Rust subprocess differential suite.

The differential test retains a convenient local skip when neither a binary
nor Cargo exists, but the dedicated CI job sets `UNI_EDIT_REQUIRE_RUST=1`, so
missing Rust capability is an explicit failure on the release path. The
release checker also treats `rust-core/Cargo.toml` as a checked mirror of the
authoritative `src/uni_edit/__init__.py` version.

Documentation discovery ignores known generated dependency, build, and cache
trees while continuing to check every repository-authored Markdown document.

## Acceptance criteria

- The exhaustive GBK unit test passes with the Python-derived count and digest.
- All 53 cases pass against Python and all 27 read-only cases pass against the
  Rust release binary.
- Rust formatting and clippy with denied warnings are clean.
- Linux, macOS, and Windows jobs cannot skip the Rust build or differential
  suite, and build/release jobs depend on the matrix.
- Rust and Python package versions are checked equal.
- A regression test proves generated dependency/build Markdown is excluded.

## Consequences

- Rust cannot silently broaden the accepted GBK byte language relative to the
  reference core.
- Help and human-readable output become compatibility surfaces, not incidental
  text, for the implemented Rust commands.
- Rust toolchain upgrades and corpus changes become deliberate reviewed work;
  the added matrix increases CI time in exchange for a real release gate.
- The explicit CP936 hole table is maintenance debt, but it is bounded,
  exhaustively verified, and safer than changing the Python oracle or trusting
  a different codec contract.
- The Rust write surface remains deferred and Python remains the executable
  reference and differential oracle.

## Alternatives considered

### Accept WHATWG GBK as equivalent

Rejected. Broadening accepted bytes changes detection and future write safety;
the reference contract is Python strict `gbk`, not browser decoding.

### Cover a few representative GBK pairs

Rejected. The divergence spans 2,407 inputs and 53 unassigned ranges; an
exhaustive digest is faster, smaller, and stronger than a sampled claim.

### Keep Rust checks optional until write commands exist

Rejected. README and ADRs already describe a maintained parallel core. An
optional gate cannot support that claim and lets read-only regressions ship.

### Gate only on Linux

Rejected. The intended distribution constraint is cross-platform, and binary
paths, process execution, and argument handling are platform-sensitive.

## References

- ADR-0022 (release gating and authoritative version)
- ADR-0034 (parallel-core migration roadmap)
- ADR-0036 (recorded golden corpus)
- ADR-0037 (Rust read-only v1, amended here)
