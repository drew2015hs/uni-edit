# Windows native hardening roadmap

This document is the execution reference for A56-A63 in the active audit
register. The register remains authoritative for priority and status; this file
records dependency order, implementation boundaries, and acceptance evidence.

## Product outcome

The advertised `x86_64-pc-windows-msvc` artifact must compile on stable Rust and
complete the same ordinary user workflow as Linux and macOS:

1. install or copy the native executable;
2. diagnose Git and adapter prerequisites honestly;
3. read a bounded managed file and resume with the emitted continuation;
4. create a file or modify an existing file with exact verified bytes;
5. run the full release certification and integration suite without invalid
   POSIX fixtures.

Windows-specific corrections must remain behind `cfg(windows)`, platform-aware
helpers, or host-conditional fixtures. Existing Unix state machines and product
semantics are not refactored merely for symmetry.

## Baseline findings

| ID | Priority | Surface | Baseline failure | Target evidence |
|---|---|---|---|---|
| A56 | P0 | Rust publication | The second staged-file `sync_all` uses a read-only reopen and fails with access denied, blocking `replace`, `patch`, and `apply`. | Real Windows write smoke plus focused publication integration coverage. |
| A57 | P1 | Continuation | Rust-generated verbatim Windows paths are rejected by the POSIX-only token decoder. | Multi-page `read --agent` resumes its own token on Windows; malformed tokens still fail. |
| A58 | P1 | Doctor | Case-sensitive `PATH`/`PATHEXT` lookup reports Git missing in normal Windows environments. | Mixed-case environment-map regression and real `doctor --agent` evidence. |
| A59 | P1 | Native certification | Restricted-PATH standalone and shipped-archive smoke invoke only `uni-edit.exe` and can fail before the copied binary starts. | Both harnesses launch the absolute installed copy while child `PATH` remains isolated. |
| A60 | P1 | Creation/reference | Pre-close and post-close metadata are compared across Windows timestamp finalization; Python also treats creation time as change time. | Repeated native/reference creates, identity-race tests, and conditional cleanup tests. |
| A61 | P2 | Rust tests | POSIX absolute paths and a newline-bearing filename make Windows integration tests fail for fixture reasons. | Complete Windows Rust suite with equivalent host-valid assertions. |
| A62 | P2 | Installation UX | Manual instructions run a bare executable although `install.ps1` does not edit `PATH`. | Copy-paste verification command works immediately after default install. |
| A63 | P1 | Stable Windows build | Native snapshots used unstable standard-library handle metadata APIs. | Already fixed in the preceding dedicated commit with target-only `windows-sys` calls; retained as a regression gate. |

## Execution order and commit boundaries

### W0 - Record and approve the hardening contract

- add A56-A63 to the canonical register;
- add ADR-0052 for publication/creation handle semantics;
- add ADR-0053 for paths, environment lookup, certification, tests, and install UX;
- update documentation checks and the implementation mirror.

Exit gate: documentation checks pass and the roadmap has no implementation
claims marked complete before evidence exists.

### W1 - Restore the Windows mutation trust boundary

- reopen staged files with write access for the post-metadata sync on Windows,
  temporarily toggling only the staging readonly bit when required;
- replace readonly Windows destinations after final barriers by temporarily
  clearing the target bit, with fail-closed permission restoration on rename
  failure;
- add a real readonly-metadata sync and replacement regression;
- rebaseline successful exclusive creation after close on Windows while keeping
  pre-close metadata for failure recovery;
- align the Python reference's Windows version tuple and create rebaseline.

Exit gate: real `replace`, `patch`, `apply`, and repeated `create` succeed on
Windows; injected external replacements are retained; non-Windows publication
and creation code paths are textually unchanged except shared test interfaces
that are required for coverage.

Commit boundary: filesystem correctness only, referencing ADR-0052.

### W2 - Restore Windows read and diagnostics continuity

- validate token paths with native component rules;
- add a Windows continuation round-trip test and portable malformed-path tests;
- use case-insensitive environment access on Windows for doctor and home/root
  expansion;
- add mixed-case `Path`/`PATHEXT` executable detection coverage.

Exit gate: an emitted token resumes and doctor finds Git on this host; Unix path
and environment behavior remains unchanged.

Commit boundary: runtime path and environment semantics only, referencing
ADR-0053.

### W3 - Make release evidence and guidance truthful

- launch the copied binary by absolute path in standalone and shipped-archive
  native smoke while preserving the restricted child environment;
- replace hardcoded POSIX path fixtures with host-native temporary paths;
- keep newline-filename Git coverage on supporting hosts and legal non-ASCII
  coverage on Windows;
- correct manual Windows verification and PATH guidance.

Exit gate: all Windows integration tests and installed-native smoke pass; docs
and release checks pass.

Commit boundary: certification, tests, and user guidance only, referencing
ADR-0053.

### W4 - Full release gate and closure

Run, in order:

- `cargo fmt --check`;
- `cargo clippy --all-targets --locked -- -D warnings`;
- `cargo test --locked`;
- locked release build;
- Python unittest discovery;
- Ruff and strict Mypy;
- all 80 corpus cases against reference and native binaries;
- documentation, version, release, archive, YAML, adapter, hook, and installed
  artifact checks applicable to the local host;
- direct CLI smoke for read/continue/create/replace/patch/apply/doctor.

After all evidence passes, mark A56-A62 done, retain A63 done, check W1-W4 in
the implementation mirror, and record exact commands/results in the final
commit message or ADR outcomes.

## Completion evidence

Status: complete on 2026-08-04 on Windows x86_64.

- W1 passed focused publication and creation regressions plus the complete locked
  Rust and Python suites. Existing-file writes, readonly preservation, exclusive
  creation, race detection, and conditional cleanup all passed.
- W2 passed native continuation round-trip, malformed-token, mixed-case
  environment, real doctor, and direct read/continue smoke.
- W3 passed standalone installed-binary certification and a deterministic Windows
  native archive installed through `install.ps1`. The archive then passed five
  adapter doctors, native and wrapper hooks, read/write, and performance checks
  with Python absent from child `PATH`.
- W4 passed Rust fmt, clippy with warnings denied, the full locked Rust suite,
  release build, Ruff, strict Mypy, documentation and release checks, and 255
  Python tests with 11 host-capability skips. Both reference and native corpus
  runs passed all 77 executable cases; the same three symlink/POSIX-mode cases
  were explicitly skipped on Windows.
- Python wheel and sdist artifacts were built twice at a fixed epoch, normalized,
  compared byte-for-byte, checked by Twine, and installed independently for CLI
  smoke. Direct release-binary smoke passed read/continue/create/replace/patch/
  apply/doctor.

No Python fallback, relaxed trust boundary, or Unix production-path refactor was
introduced. Shared changes are limited to platform-aware harnesses, stream setup,
and host-valid fixtures.

## Architecture guardrails

- No fallback from Rust to Python.
- No weakening of revision, policy, identity, metadata, or cleanup barriers to
  make Windows green.
- No broad cross-platform refactor when a target-specific implementation is
  sufficient.
- No silent test skips for advertised behavior.
- No use of Windows creation time as a substitute for NTFS change time.
- No expansion of child `PATH` merely to make certification launch.

## Rollback strategy

Each implementation stage is a dedicated commit. If a later gate exposes a
regression, revert only the responsible stage while preserving this roadmap and
the accepted ADRs as the record of the unresolved requirement. The prior stable
Windows metadata compilation commit remains independently revertible.
