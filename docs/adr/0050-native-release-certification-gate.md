# ADR-0050: Certify the complete native product on every supported host

## Status

Accepted (2026-07-27; amended 2026-12-05 for A99 and A100, the first hosted
runs)

## Context

The Rust core now implements every command advertised by root help and matches
all 80 recorded subprocess cases. Feature completeness alone is not a release
claim. The prior CI matrix still invoked a renamed read-only corpus test, had no
installed-native smoke, did not record performance/output budgets, and could not
prove malformed inputs avoided panic diagnostics. Platform-specific corpus
requirements also need an explicit policy: a Windows job must not silently
shrink because POSIX-only assertions are unavailable, while it also cannot be
required to implement POSIX mode bits.

S4.6 must turn the implementation into a release-blocking, auditable product
without yet choosing the final archive layout or replacing the installed Python
launcher. Those distribution and cutover decisions remain S4.7.

## Decision

### Require the complete language-independent contract

`RUST_NATIVE_CASES` contains every recorded case. The Python reference and the
Rust release binary each run all 80 case definitions. A case may be skipped only
when its checked-in `requires` list names a genuinely inapplicable host
capability. The test computes the runnable count from those declarations and
asserts the exact skip count; an unexpected skip, missing binary, renamed test,
or reduced case list fails.

Current host-specific cases cover POSIX modes and dangling symlinks. Windows has
portable collision, hard-link, metadata, creation, and publication tests in the
Rust suite, while the runner visibly reports the POSIX-only cases as skipped.
This is explicit platform applicability, not an implementation fallback.

### Add one installed-native certification harness

After a locked release build on Linux, macOS, and Windows, CI copies the binary
to a fresh temporary `bin` directory under the public name `uni-edit` (or
`uni-edit.exe`). Child processes receive that directory as their complete
`PATH`; Python environment variables and virtual-environment markers are
removed. The installed copy must:

- report the Cargo version and complete root help;
- perform a managed `read --agent` and revision-bound `replace --agent`;
- preserve exact expected bytes and emit valid compact JSON;
- succeed without locating a Python executable or repository launcher.

Python is allowed as the CI harness in S4.6, but not as a child runtime. S4.7
will additionally install from shipped archives in an environment with no
usable Python and will own the final installer.

### Enforce broad, stable regression budgets

The same harness records JSON evidence and fails when a release binary exceeds:

- 1.0 second median startup over seven `--version` invocations;
- 10 seconds for a bounded near-end search in a 5 MiB managed file;
- 10 seconds for a revision-bound replacement in a 1 MiB managed file;
- 16 KiB for root help;
- 64 KiB for the compact bounded-search response.

These are certification ceilings, not benchmark claims. They are deliberately
wide enough for shared Windows/macOS/Linux runners while detecting accidental
interpreter dispatch, unbounded output, whole-process stalls, and gross
algorithmic regressions. README benchmark medians remain descriptive and are
not substituted for gates.

### Make malformed-input behavior a binary-level invariant

A cross-platform Rust integration test sends invalid commands, enormous numeric
arguments, malformed UTF-8 stdin, invalid JSON, NUL-bearing patches, and missing
files through the actual executable. Every case must exit nonzero without
`panicked at`, Rust backtraces, or Python traceback markers. Agent cases must
retain structured error output.

Low-level parser/property tests continue to own exact error classes. The binary
robustness test owns only the no-crash/no-diagnostic-leak boundary.

### Run every certification step on the three-platform matrix

Each Rust matrix job must run locked formatting, clippy with warnings denied,
all unit/integration tests, a release build, repository version checks, the full
corpus, and installed-native certification. No step uses `continue-on-error`,
allows a missing binary, or conditionally skips Cargo. Build and tagged release
jobs remain dependent on the entire Rust matrix.

## Consequences

- Full observable parity is one permanent 80-case gate rather than an expanding
  hand-selected subset.
- Installed behavior and performance/output ceilings are checked on every
  supported host before artifacts or a tag can proceed.
- Platform-inapplicable assertions remain visible and counted instead of being
  mistaken for passes.
- The certification harness uses only the standard library and can be reused by
  S4.7 artifact installers.
- This ADR does not define archive names, checksums, signing, upgrade paths, or
  the final default launcher; a follow-up distribution ADR will own those choices.

## Acceptance criteria

- Python and Rust both pass all 80 recorded cases locally; the Rust matrix
  asserts the exact runnable and skipped counts on each host.
- Formatting, denied-warning clippy, locked tests, release build, version checks,
  full corpus, and installed-native certification are mandatory matrix steps.
- Installed read and replace pass with a child `PATH` containing no Python.
- Startup, large-read, write-latency, help-size, and compact-output budgets pass
  and are printed as machine-readable evidence.
- Malformed binary invocations never expose panic or traceback markers.
- Documentation and release consistency checks remain green.

## Alternatives considered

### Treat 80 corpus cases as sufficient certification

Rejected. The corpus proves behavior but not installed naming, runtime
independence, gross performance, or panic presentation.

### Benchmark only on one fast Linux runner

Rejected. Startup, path, rename, and process behavior differ materially on
Windows and macOS, which are advertised platforms.

### Fail Windows for POSIX-only case requirements

Rejected. POSIX mode bits are not a Windows product capability. Exact declared
skips plus portable Windows tests are more truthful than either pretending the
case passed or dropping the whole matrix.

### Bundle final installers in this stage

Rejected. It would combine certification with the higher-risk distribution and
default-cutover decision reserved for S4.7.

## Related decisions

- ADR-0022 (reproducible versioned release pipeline)
- ADR-0038 (three-platform Rust release gate)
- ADR-0039 (complete Rust core and native default)
- ADR-0040 (filesystem-state corpus contract)

## Amendment (2026-12-05, A99)

The gate first ran on hosted runners on 2026-12-05, after the repository was
published; until then its steps had run only on developer machines. Those
runs, and a second local checkout under a longer path, found four defects.
None was in the product.

- A Rust read test expected the second page to start at line 3. The page
  size depends on the length of the workspace path, and a short `/tmp` path
  fits three lines on the first page.
- A Rust telemetry test compared the logged path with the raw temporary
  directory argument, which differs on a Windows host where `TEMP` is an 8.3
  short name.
- The SessionStart budget test counted the resolved CLI path at its real
  length (ADR-0033 amendment).
- The quality job installed the pinned toolchain without the `clippy` and
  `rustfmt` components that `rust-toolchain.toml` names, so rustup installed
  them during the job's first cargo call. On the third run that install
  failed with `detected conflict: 'bin/cargo-fmt'`.

The two Rust tests now derive their expectations from the run, and the
SessionStart limits count the path at a nominal length. Every job that runs
cargo has one toolchain step that names the channel and the components of
`rust-toolchain.toml`, so no cargo call changes the toolchain;
`tests/test_native_manifest.py` requires this.

Hosted run 47503548491 then passed every job: quality, native product on all
four targets, reference package smoke on three hosts, the reference package
build and native release assembly. The `release` job runs only for a version
tag and was not part of that run.

## Amendment (2026-12-05, A100)

The v0.1.0 tag run failed once on Linux and passed when the job was rerun:
`argument_and_stdin_failures_are_structured_and_leave_files_untouched`
panicked with `BrokenPipe`. Five CLI test helpers wrote the stdin payload
after spawning the child and unwrapped the result. A child that rejects its
arguments exits without reading stdin; when it exits before the helper
writes, the write fails. The binary-level tests of this ADR pass stdin to
exactly such invocations.

The helpers now accept `BrokenPipe` from that write and fail on any other
error. The hook and typed-server tests are unchanged: those children read
stdin to the end before they exit.
