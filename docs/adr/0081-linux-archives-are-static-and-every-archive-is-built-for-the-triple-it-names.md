# ADR-0081: Linux archives are static, and every archive is built for the triple it names

## Status

Accepted (2026-12-06) - implemented (A102)

## Context

ADR-0051 named the Linux archive `x86_64-unknown-linux-gnu` and required it to
be built on a native host. The CI job built it with the host's default target
on the Ubuntu 24.04 runner. The result was named `gnu` but was specific to
that runner: the Rust standard library's weak references to `pidfd_spawnp`
and `pidfd_getpid` took the version `GLIBC_2.39` from the runner's glibc, and
the linker recorded that version as required. The v0.1.0 binaries started on
Ubuntu 24.04 and failed with `GLIBC_2.39 not found` on Ubuntu 22.04, Debian
12, Rocky Linux 9, Amazon Linux 2023 and older systems (A102). CI installed
each archive on the image that built it, so it could not see this.

The install command in the README therefore failed on most Linux systems in
use, and Linux on arm64 had no archive at all.

Run 47507186226 measured three alternatives, starting each binary in ten
distribution images: linking with GNU ld instead of LLD changed nothing;
`cargo zigbuild` against glibc 2.17 started on every glibc image and not on
Alpine; a static `x86_64-unknown-linux-musl` build started on all ten.

## Decision

The Linux archives are `x86_64-unknown-linux-musl` and
`aarch64-unknown-linux-musl`. They are statically linked and need no libc on
the host. `x86_64-unknown-linux-gnu` is no longer a supported target.

Every native-product job builds the triple it names. The job sets
`CARGO_BUILD_TARGET` to the `target` of its matrix row, installs that target
with the toolchain, and tests, builds and packages
`crates/target/<triple>/release`. This holds for the macOS and Windows rows
too, where the triple equals the host's default. `tests/test_native_manifest.py`
requires the binary path of each row to name the row's own target, so a row
cannot again ship what its runner happens to produce.

The Linux arm64 archive is built and certified on the `ubuntu-24.04-arm`
hosted runner. The rule of ADR-0051 stands: every target is built, tested,
installed and packaged on a matching native host.

`bootstrap.sh` selects the musl archive for Linux x64 and arm64. When v0.1.0
is requested it asks for the name that release was published under.

A static binary contains its libc. `THIRD-PARTY-LICENSES.txt` carries the
notices of musl libc and of the Rust standard library (ADR-0080 amendment).

## Consequences

- One Linux archive per architecture runs on glibc and musl distributions.
- The supported set grows from four to five targets, and a release has two
  more files.
- The Linux binaries use musl's allocator and string routines. The
  performance ceilings of ADR-0050 are met on both Linux targets; no
  comparison with the glibc build was made.
- A user who installed v0.1.0 on Linux keeps it as a payload named
  `0.1.0-x86_64-unknown-linux-gnu`; the installer switches to the musl
  payload on upgrade and can still roll back.
- The Python test that runs the recorded cases against the Rust binary now
  uses the binary named by `UNI_EDIT_NATIVE_BIN` when it is set, so the
  certification job tests the binary it packages.

## Alternatives considered

### Link against an old glibc with `cargo zigbuild`

Rejected. It keeps the archive name but adds a second toolchain, taken from
PyPI, to the release path, and the result does not run on musl distributions.

### Build inside an older distribution image

Rejected. The actions the job uses need a recent glibc themselves, the
resulting floor would be whatever image is chosen, and musl distributions
would still be excluded.

### Ship both a gnu and a musl archive

Rejected. The install script would have to choose between them on each host,
and the static archive already runs wherever the gnu archive would.

## Related decisions

- ADR-0050 (native release certification gate)
- ADR-0051 (native distribution, installation and cutover)
- ADR-0080 (third-party license notices)
