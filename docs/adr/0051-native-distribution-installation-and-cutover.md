# ADR-0051: Ship versioned native distributions and cut over without fallback

## Status

Accepted (2026-07-27; amended 2026-12-05 for A97, the Windows installer
under a running host and under Windows PowerShell 5.1, and for A101, the
bootstrap script without a terminal; amended 2026-12-06 for A104, the
Windows bootstrap script and the bootstrap smoke; the target table is
replaced by ADR-0081)

## Context

S4.6 certifies that the Rust executable implements every public command and
passes the complete language-independent corpus. The installed product is not
native yet: the repository launcher and Python wheel still publish `uni-edit`,
there are no target archives or checksums, and the Claude guard hooks execute a
large Python decision engine. Copying only the Rust executable would therefore
make ordinary commands Python-free while silently breaking the strongest
adapter on machines without Python.

Distribution is also a byte-safety concern. Users need one unambiguous runtime,
shared adapter assets must remain discoverable after relocation, upgrades must
not destroy the last known-good version, and a failed or partial installer must
not leave `uni-edit` pointing at a mixture of versions. Release automation must
prove these properties from the artifacts that users download, not from a
source-tree binary.

## Decision

### Support only targets with native end-to-end certification

The first stable native release supports these Rust targets:

| Product target | Archive | Required native host evidence |
|---|---|---|
| `x86_64-unknown-linux-gnu` | `.tar.gz` | Linux x64 |
| `aarch64-apple-darwin` | `.tar.gz` | macOS arm64 |
| `x86_64-apple-darwin` | `.tar.gz` | macOS Intel |
| `x86_64-pc-windows-msvc` | `.zip` | Windows x64 |

Every listed target is built, installed, exercised, and packaged on a matching
native host. Cross-compilation alone is not release evidence. Linux arm64 and
Windows arm64 remain unsupported until stable native runners and the same
corpus, installer, hook, and recovery gates are available. CI runner labels may
change without amending this ADR; the target triples and native-evidence rule
are the product contract.

Artifacts are named
`uni-edit-<version>-<target>.<format>`. A release also contains one
`SHA256SUMS` file covering exactly the four native archives. The checksum
manifest is generated from downloaded matrix artifacts and then independently
validated before a release is created. Checksums detect corruption and release
assembly mistakes; cryptographic signing and platform notarization are separate
future supply-chain decisions and are not implied here.

### Use one relocatable, deterministic prefix layout

Each archive has one top-level directory and contains:

```text
uni-edit-<version>-<target>/
  VERSION
  TARGET
  LICENSE
  README.md
  install.sh
  install.ps1
  bin/uni-edit[.exe]
  share/uni-edit/
    AGENTS.md
    CLAUDE.md
    GEMINI.md
    package.json
    skills/...
    hooks/...
    .claude-plugin/...
    .cursor-plugin/...
    .opencode/plugins/...
    .codex/INSTALL.md
```

Archive paths, order, timestamps, owners, modes, and gzip/ZIP metadata are
normalized from `SOURCE_DATE_EPOCH`. The packager verifies the binary version
before including it and rejects an unknown target, missing required asset,
unexpected executable name, or mismatched version. No native binary is checked
into Git.

The `bin`/`share` relationship preserves ADR-0043 doctor discovery both before
and after installation. Packaging includes only runtime adapter assets; caches,
development settings, dependency trees, tests, and Python sources are excluded.

### Install versioned payloads and switch the stable entry atomically

The archive-local POSIX shell and PowerShell installers require no Python and
accept an explicit prefix. Defaults are `$HOME/.local` on POSIX and
`$LOCALAPPDATA\\Programs\\uni-edit` on Windows. They never download code, edit a
shell profile, or delete an older installed version.

An installation stores the immutable payload below
`<prefix>/lib/uni-edit/<version>-<target>/`. On POSIX, temporary symlinks are
renamed into `<prefix>/bin/uni-edit` and `<prefix>/share/uni-edit`; on Windows,
where unprivileged symlinks are not dependable, temporary copies are renamed
into `<prefix>\\bin\\uni-edit.exe` and `<prefix>\\share\\uni-edit`. The stable
binary and share bundle always come from the same versioned payload. Existing
unrelated paths are rejected rather than overwritten.

Reinstalling the same payload is idempotent. Installing a newer payload keeps
the previous payload. `--rollback <version-target>` on POSIX and
`-Rollback <version-target>` on Windows switch only to a complete locally
installed payload and need no network. Rollback is explicit; no command-level
or error-triggered fallback is allowed. Installers also provide a list operation
so operators can select an exact rollback identifier.

### Move the Claude hook decision boundary into Rust

The three enforcing Claude hooks keep their existing JSON stdin/stdout protocol
and shell entry filenames. Their decision engine moves into a hidden native
`__hook` executable entry that is intentionally absent from public root help.
The native module owns:

- fail-closed hook JSON parsing and response envelopes;
- quote-, heredoc-, substitution-, redirect-, and compound-command-aware shell
  classification;
- managed-path policy resolution, including absent and corrupt paths;
- direct file and changed-set verification;
- per-session warning deduplication.

Shell wrappers only resolve the native executable and pass stdin through. They
never invoke Python, import the reference package, auto-build Rust, or dispatch
through a public command fallback. The prior Python hook implementation remains
test evidence only until the native test vectors cover its safety cases; it is
not packaged as runtime code.

Archive smoke tests install into a fresh prefix with a PATH that contains no
usable Python, exercise the CLI, run all adapter doctor probes, and execute the
guard hooks against the installed native binary. A hook that cannot resolve the
native executable fails visibly.

### Give the reference implementation an explicit non-default name

After artifact and adapter gates pass:

- installed artifacts publish only `uni-edit`, the Rust executable;
- the source checkout's `./uni-edit` becomes a fail-closed development shim that
  executes an explicitly selected, release, or debug Rust binary and otherwise
  explains how to build it;
- `./uni-edit-reference` and the Python console script
  `uni-edit-reference` invoke the maintainer oracle;
- the Python wheel no longer installs a `uni-edit` console script;
- differential tests name the reference executable directly.

The development shim never invokes Cargo automatically and never searches for a
Python fallback. The installed executable contains no reference-dispatch path.
The Python package and source remain available for at least the observation
period required by ADR-0039, but product documentation describes them only as
maintainer diagnostics.

### Make cutover the final auditable commit

S4.7 lands in bounded commits:

1. accept this distribution and runtime-boundary decision;
2. implement and certify the native hook engine without changing the default
   launcher;
3. add deterministic archives, Python-free installers, rollback, and artifact
   smoke;
4. add the four-target native release matrix and checksum assembly gate;
5. switch hooks, repository launcher, Python console name, and user guidance in
   one cutover commit;
6. close A55 only after complete local regression and the release workflow
   statically proves every target is required.

Before step 5, Python remains the supported default. After step 5, Rust is the
only supported default. There is no interval in which two executables silently
compete for the `uni-edit` name inside newly produced artifacts.

## Consequences

- A fresh user can install the complete CLI and enforcing adapters without a
  Python runtime.
- Four native artifacts cost more CI time, but every advertised architecture has
  real installation evidence instead of compile-only confidence.
- Versioned payloads use additional disk space in exchange for offline,
  deterministic rollback.
- Windows uses atomic file replacement instead of symlink switching; tests must
  prove the stable binary and share tree are refreshed as one installer action
  and that any failure is explicit.
- Python remains valuable as an independent oracle without occupying the public
  command name.
- Hidden hook transport is an adapter ABI, not a general user surface; changes
  require hook integration tests even though root help does not advertise it.

## Acceptance criteria

- The four target archives have deterministic validated contents and exact
  entries in `SHA256SUMS`.
- Each matching native host installs its archive and runs version, help,
  managed read/write, doctor, and hook smoke with no usable Python on child PATH.
- Install, same-version reinstall, upgrade, list, and explicit rollback preserve
  a complete binary/share pairing; malformed or colliding destinations fail.
- Claude pre-tool and post-tool safety cases pass against the Rust decision
  engine, including mixed commands, heredocs, redirects, substitutions, absent
  paths, corrupt files, unmanaged rules, and warning deduplication.
- The Python distribution publishes `uni-edit-reference` and does not publish
  `uni-edit`.
- Root `./uni-edit`, installed `uni-edit`, hooks, and adapter smoke contain no
  Python fallback or runtime dispatch.
- Full Rust/Python corpus, unit/integration, fmt, clippy, Ruff, Mypy,
  documentation, release, archive, and YAML checks pass before A55 closes.

## Implementation outcome

Completed (2026-07-27).

The decision landed through the planned auditable boundaries:

- 3fa5e87 accepted the native distribution and cutover contract;
- 47b9c55 moved hook decisions into the Rust executable;
- b336a0b added deterministic archives, installers, rollback, and artifact smoke;
- bdea992 made all four native targets and exact checksum assembly mandatory;
- af37df9 switched the default launcher, hooks, package entry point, and guidance.

Final local certification passed locked Rust fmt, denied-warning clippy, all
Rust tests and release build; all 80 cross-core corpus cases; 252 Python tests
with four platform skips; Ruff, strict Mypy, documentation, release, YAML, shell,
wheel, source-install, adapter, and hook gates. The installed archive smoke ran
managed read/write, all five adapters, and the real hook wrapper with Python
absent from child PATH. The release workflow independently requires matching
native-host build, corpus, archive, install, adapter, and hook evidence for each
supported target before exact four-entry SHA256SUMS assembly.

## Alternatives considered

### Ship one universal source installer that builds with Cargo

Rejected. It would require a Rust toolchain and network at install time, would
not prove the bytes users execute, and would make rollback depend on rebuilding.

### Keep Python hooks while making only CLI commands native

Rejected. It would make the product's strongest enforcement disappear on the
same Python-free systems the native distribution is intended to support.

### Let Rust fall back to the Python console script for field compatibility

Rejected. It would retain the deployment dependency, obscure the failing
implementation, and invalidate native-only release evidence.

### Overwrite one unversioned prefix on every upgrade

Rejected. A packaging mistake or interrupted copy would destroy the immediate
rollback source and could pair one binary with another version's adapter assets.

### Advertise every Tier-1 Rust architecture immediately

Rejected. A Rust target being compilable is weaker than this product's native
corpus, filesystem, installer, and hook evidence. Additional targets enter only
when they can pass the same gate.

## Related decisions

- ADR-0022 (reproducible versioned release pipeline)
- ADR-0039 (complete Rust core and native default)
- ADR-0043 (native doctor and install layout evidence)
- ADR-0050 (native release certification gate)
- `docs/rust-full-core-roadmap.md`

## Amendment (2026-12-05, A97)

Reinstalling on the machine of the 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md)) showed
two defects in the Windows installer. Neither was covered by the installer
tests: the unit tests ran `install.ps1` only under PowerShell 7 (`pwsh`), the
archive smoke prefers `pwsh`, and both install into a prefix that no process
is using.

- **An upgrade under a running host reported failure after it had
  succeeded.** An MCP host keeps `bin\uni-edit-mcp.exe` running. Windows lets
  the installer rename a running executable but not delete it. The switch
  published the new binary, typed server, adapter bundle and `CURRENT`, and
  the cleanup that followed failed on the renamed copy. The installer exited
  1 with an access-denied error, never printed that the new payload was
  selected, and left a second copy of the adapter bundle in `share`.
- **The installer did not run under Windows PowerShell 5.1.** It called
  `[IO.Path]::IsPathFullyQualified`, which .NET Framework does not have, and
  stopped before doing anything. The README's bootstrap line and manual
  instructions use `powershell`, the only PowerShell on a stock Windows.

Decision:

- A switch is complete once the stable binary, typed server, adapter bundle
  and `CURRENT` are published. Scratch and backup paths are then removed
  where possible. A path that is still in use stays in place, is named in a
  warning on stderr, and is removed by the next install or rollback. The
  exit code is 0. When the typed server's copy is the one in use, the
  installer adds that running MCP hosts keep the previous build until they
  restart their uni-edit server.
- A failed switch still restores the previous stable entry and exits
  non-zero with the original error. Cleanup can no longer replace that error
  with its own.
- `install.ps1` supports Windows PowerShell 5.1 and PowerShell 7. The
  absolute-prefix check uses the .NET method where it exists and the
  equivalent drive, UNC or device-path test otherwise.
- Operator notes are plain stderr lines. Windows PowerShell 5.1 localizes
  and word-wraps `Write-Warning`, which split the leftover path across
  lines.

Evidence on Windows x86_64 with PowerShell 7.7.0 and Windows PowerShell 5.1:
`tests/test_native_package.py` runs every PowerShell installer test under
each installed shell. The tests cover install, upgrade and rollback; an
upgrade while the stable typed server is a running process, followed by a
run that removes its copy once the process has exited; and rejection of a
relative prefix. Without the change every 5.1 run fails at the missing
method, and the running-server upgrade exits 1 under PowerShell 7. The same
sequence was repeated with a real archive and the real `uni-edit-mcp.exe`.

Not covered:

- `bootstrap.ps1` parses under Windows PowerShell 5.1, but its download path
  was not run there because it needs a published release.
- An archive whose `<version>-<target>` identifier is already installed is
  selected as installed without comparing its bytes with the archive
  ("reinstalling the same payload is idempotent"). A rebuilt archive with an
  unchanged version therefore does not replace the installed payload. Both
  installers behave this way and neither was changed.

## Amendment (2026-12-05, ADR-0080)

The archive layout gains `THIRD-PARTY-LICENSES.txt` next to `LICENSE`: the
license notices of the crates the binaries link. The installers leave it in
the extracted archive, as they do `LICENSE` and `README.md`.

## Amendment (2026-12-05, A101)

`packaging/bootstrap.sh` and `packaging/bootstrap.ps1` are the install
commands the README gives. They resolve the latest release, download the
archive for the host and its `.sha256` sidecar, verify the checksum and run
the installer inside the archive. Only the bootstrap contacts the network.
Neither script had a test, and no decision recorded them.

Running the README command on hosted runners after v0.1.0 was published
showed a defect in `bootstrap.sh`. It asked the PATH question whenever
`/dev/tty` passed the `-r` and `-w` tests. The device node passes them
without a controlling terminal, and opening it then fails, so in a
non-interactive shell whose PATH lacks the bin directory the script
installed the archive and then exited non-zero.

- `bootstrap.sh` asks the PATH question only when it can open `/dev/tty`.
  Otherwise it prints the PATH line and leaves the profile alone, as
  `--no-modify-path` does.
- `tests/test_native_package.py` runs `bootstrap.sh` against a `file://`
  mirror in a session without a terminal, with `--yes` twice, and with an
  archive that fails its checksum. The archive name comes from
  `package_native`, so the test also fails when the script asks for a name
  that packaging does not produce.

`bootstrap.ps1` still has no automated test.

## Amendment (2026-12-06, A104 and ADR-0081)

**Targets.** ADR-0081 replaces `x86_64-unknown-linux-gnu` with the static
targets `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`. The
rule that every target is certified on a matching native host is unchanged.

**`bootstrap.ps1`.** Running the README command for Windows on hosted
runners, and then through the smoke described below, showed three defects.

- Under `powershell -NonInteractive` the script installed the archive and
  then exited 1, because `Read-Host` throws there. A prompt that cannot be
  shown, or that ends without an answer, now means "do not modify PATH"; the
  script prints the directory to add, as `bootstrap.sh` does without a
  terminal.
- A Windows PowerShell 5.1 process that is started below PowerShell 7 through
  another program inherits PowerShell 7's module path, where the commands
  that Windows PowerShell defines as script functions are not found. The
  script failed there with `The term 'Get-FileHash' is not recognized`. An
  agent host started from a PowerShell 7 terminal runs the README command in
  that position. The script now computes the SHA-256 and extracts the zip
  with .NET calls. The inner `install.ps1` uses compiled cmdlets only.
- The script had no counterpart of `UNI_EDIT_BASE_URL`. It now accepts the
  variable with the meaning it has in `bootstrap.sh`: the archives are taken
  from that directory, a version must be given, and GitHub is not contacted.

Downloads also pass `-UseBasicParsing`. Windows PowerShell 5.1 otherwise
needs the Internet Explorer engine, which is not initialized on a machine
where Internet Explorer has never been started. That failure was not
reproduced here; the flag has no effect on PowerShell 7.

**Bootstrap smoke.** `scripts/bootstrap_smoke.py` serves the packaged
archive, its checksum sidecar and the host's bootstrap script from a local
mirror. It fetches the script and pipes it into the shell without a terminal,
the way the README commands do, with `UNI_EDIT_BASE_URL`, `UNI_EDIT_VERSION`
and `UNI_EDIT_PREFIX` set, and then starts both installed binaries. It fails
when the command exits non-zero, when a shell profile or the user PATH was
changed without a question, or when an installed binary does not report the
packaged version. Every native-product job runs it after the archive
certification. On Windows it runs under Windows PowerShell and PowerShell 7,
each with and without `-NonInteractive`.

An interactive answer to the PATH question is still untested.
