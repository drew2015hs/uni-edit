# ADR-0080: Native archives carry third-party license notices

## Status

Accepted (2026-12-05) - implemented (A98)

## Context

The native binaries link the crates in `crates/Cargo.lock` statically. Those
crates are licensed under MIT, Apache-2.0, BSD-3-Clause, Unicode-3.0 and
similar terms, which require the copyright and permission notices to
accompany copies of the software, binaries included. The archives defined by
ADR-0051 contained only uni-edit's own `LICENSE`, and the three crates
declared no `license` in their manifests. The repository was published on
2026-12-05, so the first public release is the first copy that others
receive.

## Decision

`THIRD-PARTY-LICENSES.txt` at the repository root lists every third-party
package reached through normal dependencies of the workspace on any
supported target, with its license expression and repository, followed by
the license files those packages ship. Identical texts are printed once with
the packages they apply to.

`scripts/third_party_licenses.py` generates the file from
`cargo metadata --locked`. Without arguments it fails when the committed file
differs from what it would generate; `--write` regenerates it. The file is
committed rather than built while packaging, so packaging needs no network
and the archives stay deterministic (ADR-0022, ADR-0051).

Each native archive carries the file next to `LICENSE`. `package_native.py`
adds it to the entries and to the expected path set, so `validate_archive`
rejects an archive without it. The installers do not copy it into the
prefix; like `LICENSE` and `README.md` it stays in the extracted archive.

The three crates declare `license = "MIT"`.

`.uni-edit.toml` pins the file to UTF-8 and LF. Two license texts contain a
copyright sign, and with `encoding = "auto"` uni-edit refuses to create a
file whose few non-ASCII bytes also decode as GBK.

## Consequences

- One file covers all four targets, so an archive also lists packages that
  only another platform links. The notices are a superset for every target,
  never a subset.
- A dependency change makes the committed file stale. The quality job runs
  the check, which reads the registry sources of every locked package and
  therefore needs network access.
- Dev-only and build-only dependencies are not listed.
- The Python reference package bundles no third-party code and is unchanged.

## Alternatives considered

### Generate the notices per target while packaging

Rejected. Packaging would need the registry sources on the build host, and
the archive bytes would depend on them.

### List license names without the texts

Rejected. The MIT and BSD terms require the copyright notice itself, which
differs per package.
