# Contributing to uni-edit

The most useful contribution is a bug report that can be reproduced: the exact
command or tool call, its output, and the output of
`uni-edit inspect FILE --json` for the file involved.

## How the repository is organized

- Product code is Rust, in `crates/`: `uni-edit-core` (library),
  `uni-edit-cli` (the `uni-edit` binary) and `uni-edit-typed` (the
  `uni-edit-mcp` server).
- `reference/python` is a second implementation that the tests use as an
  oracle. Product behavior never goes there, and nothing in the product calls
  it. `scripts/ownership_checks.py` enforces this.
- `corpus/` holds the recorded cases that freeze the CLI's JSON output.
  [corpus/README.md](corpus/README.md) describes the format.
- `docs/adr/` records every decision. The register in
  [docs/findings/2026-07-23-deep-audit-and-roadmap.md](docs/findings/2026-07-23-deep-audit-and-roadmap.md)
  lists every known problem with its evidence.

## Editing files in this repository

This repository applies its own tool to itself. `.uni-edit.toml` pins the
encoding and line endings of its files, and `.gitattributes` stops Git from
converting them.

- An AI agent working here must follow [AGENTS.md](AGENTS.md): read with
  `./uni-edit read`, write with a revision-bound `replace`, `patch` or `apply`.
- If you edit by hand, keep files UTF-8 with LF line endings and run
  `./uni-edit verify --changed` before you commit.

`./uni-edit` runs the binary you built in `crates/target`; it never builds
anything itself.

## Build and check

Rust is pinned by `rust-toolchain.toml`. The scripts need Python 3.12.

```bash
cargo build --manifest-path crates/Cargo.toml --locked
cargo fmt --manifest-path crates/Cargo.toml --all -- --check
cargo clippy --manifest-path crates/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path crates/Cargo.toml --locked

python -m pip install -e "./reference/python[quality,release]"
python -m ruff check .
python -m mypy reference/python/src scripts/ownership_checks.py scripts/package_native.py scripts/native_archive_smoke.py scripts/bootstrap_smoke.py scripts/native_manifest.py tests/test_hooks.py
python scripts/docs_checks.py
python scripts/ownership_checks.py
python scripts/third_party_licenses.py
python -m unittest discover -v
python corpus/runner.py --cli crates/target/debug/uni-edit-rs
```

CI runs the same checks, then builds, packages and installs the archive for
each of the five supported targets on a matching host.

## Changing behavior

A change to what the tool does comes with:

1. a test that fails before the change and passes after it;
2. an updated or new corpus case when CLI output changes;
3. an ADR, or an amendment to the ADR that owns the behavior;
4. a row in the register, with the evidence you have and what it does not cover.

`scripts/docs_checks.py` checks that the ADR numbers, the register and the
implementation plan agree with each other.

## Pull requests

- One change per pull request. Say what failed before and how you checked the fix.
- Commit subjects use `type: summary`, with `feat`, `fix`, `test`, `docs`,
  `build` or `ci`.
- Contributions are accepted under the [MIT license](LICENSE).

Security problems go through [SECURITY.md](SECURITY.md), not a public issue.
