# ADR-0053: Treat Windows paths and process lookup as native product contracts

## Status

Accepted (2026-08-04)

## Context

The native product advertises Windows as a fully certified host, but review of
continuation, doctor, tests, installation guidance, and installed-binary smoke
found POSIX assumptions at several boundaries:

- Rust emits canonical Windows continuation paths such as `\\?\C:\...` but its
  decoder accepts only slash-rooted POSIX text, so a token can reject itself;
- doctor stores the host environment in a case-sensitive `BTreeMap`, while
  Windows environment names such as `Path` and `PATHEXT` are case-insensitive;
- the standalone and shipped-archive native smoke harnesses restrict child
  `PATH` to the installed bin directory and invoke only `uni-edit.exe`; Python's
  Windows process creation does not provide the same executable search semantics
  as POSIX in this setup;
- integration tests hardcode `/repo` or `/claude`, and one Git-path test creates a
  newline-bearing filename that Windows forbids;
- manual Windows installation guidance runs `uni-edit.exe` immediately even
  though the installer deliberately does not modify `PATH`.

These failures undermine release evidence even when the product implementation
is otherwise correct. Path syntax, environment lookup, process launch, and test
fixture applicability are therefore part of the platform contract, not test
incidental details.

## Decision

### Validate continuation paths with host-native lexical rules

Continuation decoding accepts only an absolute path whose host-native
`PathBuf` round-trips exactly to the token text and whose components contain no
`.` or `..`. POSIX retains its explicit rejection of double-slash roots. Windows
accepts canonical drive and verbatim-drive paths produced by `canonicalize`, but
rejects relative, rooted-without-prefix, parent-traversing, and non-round-tripping
forms.

The token remains bound to `resolve_lexical(path) == path`, the raw revision, the
policy fingerprint, range, limits, and budget scope. No token authority is
weakened.

### Look up Windows environment variables case-insensitively

Doctor uses one platform-aware environment accessor. On Windows it compares
names with ASCII case folding; elsewhere it preserves exact-key lookup.
`PATH`, `PATHEXT`, adapter variables, repository-root variables, `HOME`, and
`USERPROFILE` all use that accessor. Executable suffix matching also treats the
Windows filesystem and `PATHEXT` convention case-insensitively.

### Separate executable isolation from executable discovery in certification

The standalone and shipped-archive installed-native harnesses continue to give
child processes a `PATH` containing only the temporary installed bin directory
and required adapter tools, while removing Python/runtime markers. Both launch
the installed binary by absolute path on every host. This proves the copied
artifact itself is under test and avoids relying on platform-specific
parent-process search behavior. Product subcommands still observe the restricted
child environment.

### Make integration fixtures host-valid without shrinking product coverage

Tests that exercise argument vectors or resolution use temporary host-native
absolute paths and compare against the same resolved fixture. Tests for Git's
NUL-delimited non-ASCII path handling keep non-ASCII coverage on Windows but use
a legal filename; newline-bearing filename coverage remains enabled on hosts
that support it.

A platform skip is allowed only for an impossible filename capability, never for
the whole Git verification behavior.

### Make manual Windows verification explicit

Documentation states that `install.ps1` does not edit `PATH`. The immediate
verification command invokes the stable binary by its default absolute install
location, followed by optional instructions for adding the bin directory to
`PATH` in the user's preferred environment.

## Consequences

- A continuation token generated on Windows can be consumed on the same host and
  remains fail-closed against path drift.
- Doctor reports Git and Bash from ordinary mixed-case Windows environments.
- Native smoke certifies the exact installed file instead of accidentally testing
  parent process search semantics.
- Windows test failures represent product regressions rather than invalid POSIX
  fixtures.
- POSIX path validation, environment lookup, and executable behavior remain
  unchanged behind conditional platform code.

## Acceptance criteria

- A real Windows `read --agent` truncation can resume via its emitted token.
- Malformed relative, traversal, and non-canonical continuation paths still fail.
- Doctor finds an executable when the supplied environment contains `Path` and a
  mixed-case `PATHEXT` key/value.
- Standalone and shipped-archive installed-native smoke launch the absolute
  copied binary with child `PATH` restricted to the copied bin directory and
  required adapter tools, with no Python runtime markers.
- All Rust integration tests pass on Windows; POSIX-only illegal-filename
  assertions remain covered conditionally on Unix.
- Windows manual-install documentation gives a command that works without a
  pre-existing `PATH` change.

## Outcome

Implemented and verified on 2026-08-04. Native continuation consumes its own
Windows paths, doctor resolves mixed-case environment names, integration and
corpus fixtures use host-valid paths and launch rules, and both standalone and
shipped-archive certification execute the absolute installed binary while
preserving child-environment isolation.

The complete Windows Rust/Python/corpus/release gates, deterministic native
archive install, five adapter doctors, native and wrapper hook smoke, Python
artifact double-build checks, and direct release CLI workflow passed. POSIX path,
environment, and product execution semantics remain in their existing branches.

## Alternatives considered

### Normalize all token paths to forward-slash URI text

Rejected. It would introduce a new cross-platform path serialization layer and
migration concern for no product benefit. Tokens are same-host resumptions and
can safely bind the canonical native text already emitted by the core.

### Uppercase every environment key at collection time

Rejected. It would change observable host evidence and non-Windows semantics.
A single platform-aware accessor is narrower and handles supplied test maps as
well as the real process environment.

### Keep filename-only smoke invocation and extend `PATH`

Rejected. Adding system directories would weaken runtime isolation, while
retaining filename-only invocation would keep certification dependent on parent
language search behavior rather than the installed artifact.

### Skip failing Windows integration suites

Rejected. Only an impossible filename case may be host-conditional. Path,
continuation, doctor, Git, and installed-write behavior are advertised Windows
product capabilities.

## Related decisions

- ADR-0013
- ADR-0030
- ADR-0041
- ADR-0043
- ADR-0050
- ADR-0051
