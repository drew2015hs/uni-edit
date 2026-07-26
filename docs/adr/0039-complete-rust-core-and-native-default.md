# ADR-0039: Complete the Rust core before making it the user-side default

## Status

Accepted (2026-07-27)

## Context

ADR-0034 established a language-independent corpus and a parallel Rust core,
while ADR-0037 and ADR-0038 delivered and hardened the read-only increment.
The current Rust binary implements read, inspect, policy, and config check. It
passes 27 read-only corpus cases, including Python-strict GBK behavior, on the
pinned three-platform release gate.

The product decision has now changed from proving a parallel read-only core to
shipping a complete user-side Rust executable that does not require Python.
The integration boundary makes this possible: adapters invoke a CLI and depend
on arguments, exit codes, stdout, stderr, and resulting filesystem state rather
than on Python imports.

A code and fixture audit found that the existing write corpus is a useful seed
but not a sufficient release contract. Of 53 cases, 24 invoke a mutating
command; 16 return success, but only 13 actually change bytes or create a path
after dry-runs and a no-op are excluded. The runner compares only named final
file bytes. It cannot currently describe file modes, links, extended
attributes, complete workspace contents, concurrent actors, or injected I/O
failures. A non-atomic implementation could therefore pass the recorded write
slice while violating the product's safety boundary.

The Python test suite contains the missing behavior, including metadata
preservation, hard-link rejection, optimistic concurrency, exclusive creation,
post-write cleanup, patch grammar rejection, batch preflight, conditional
rollback, and partial recovery. Many of those tests import Python internals or
mock Python functions, so they are evidence to translate, not tests that can
directly certify Rust.

## Decision

### Make user-side pure Rust the product outcome

The supported installed uni-edit command will become a native Rust executable.
It must implement every command advertised by the public CLI and must not
silently delegate unsupported commands to Python.

Python remains the executable reference and differential oracle during the
migration. It is not a runtime dependency of the final installed product.
Removing the Python reference from the repository is a later decision that
requires complete Rust parity, a stability observation period, and a separate
ADR.

This decision supersedes only the long-term disposition in ADR-0034 that kept
retirement or default selection out of scope. ADR-0034's corpus-first,
command-by-command differential method remains authoritative.

### Define complete by the public contract

Rust is complete only when it implements:

- policy, inspect, read, and config check;
- explain, verify, diff, doctor, and all presentation forms;
- create, replace, patch, apply, and preview;
- init scanning and proposal creation;
- root and subcommand help, version reporting, structured argument failures,
  and plain, detailed JSON, and compact agent output;
- the documented Git baseline, configuration, encoding, newline, revision,
  path-confinement, metadata, atomic-write, rollback, and recovery semantics.

Adapters, skills, hooks, and project policy remain outside the core language
migration. They continue to call the stable CLI ABI.

### Use three complementary test layers

The migration uses three test layers because no single harness can prove every
write guarantee.

1. The subprocess corpus records public behavior: input filesystem state, argv,
   raw stdin, exit status, stdout, stderr, final bytes, metadata, link topology,
   and absence of unexpected artifacts. It must remain usable with any
   executable path and must not import either core.
2. Portable algorithm vectors record pure transformations and rejection rules
   for encoding, newline handling, edit application, and unified diff parsing.
   Both implementations may consume the same data without sharing code.
3. Implementation-local fault tests inject failures at open, write, sync,
   close, snapshot barrier, replace, reload, verification, and rollback
   boundaries. Rust will expose internal filesystem and process abstractions to
   tests; production CLI behavior will not contain a hidden fault-control
   environment variable.

Publicly reproducible safety cases belong in the corpus. Failures that require
mocking a language runtime or forcing an operating-system call to fail belong
in implementation-local tests. Cross-platform integration tests cover the real
filesystem behavior on Linux, macOS, and Windows.

### Build a library core and a thin CLI

The Rust crate will be refactored from a monolithic binary into a library plus
a thin executable. The target module boundaries are:

- configuration and path policy;
- byte profile, codec, newline, and semantic-safety analysis;
- read and continuation;
- candidate construction and verification;
- filesystem snapshots, metadata, staging, atomic replacement, and exclusive
  creation;
- structured edits and batch planning;
- unified patch parsing and application;
- Git baselines, verify, and semantic diff;
- diagnostics and init proposal generation;
- CLI argument parsing and presentation.

Filesystem mutation and external process execution must be behind narrow
interfaces so deterministic fault and race tests can exercise the state
machines without weakening the production binary.

### Migrate in independently shippable increments

The canonical roadmap is the S4 program in the active register and its detailed
execution reference in docs/rust-full-core-roadmap.md. Each increment must:

- begin from recorded or portable contract evidence;
- implement one bounded dependency layer or command group;
- add Rust unit, integration, and differential coverage appropriate to risk;
- pass formatting, clippy with warnings denied, locked tests, the Python suite,
  documentation checks, release checks, and relevant corpus slices;
- update the active register and execution mirror;
- end in a dedicated commit.

An unsupported Rust command must fail explicitly until its increment is
complete. It must never fall back to Python at runtime.

### Cut over only after the complete gate

The installed command may switch to Rust only when:

- the expanded corpus passes in full against both implementations;
- every advertised command has plain, detailed JSON, compact agent, help, and
  structured-error coverage where applicable;
- real and fault-injected write tests pass on the supported platform matrix;
- release artifacts install and run without Python;
- adapters complete their existing smoke tests against the Rust executable;
- performance and output-size regressions are measured and accepted;
- the Python reference remains directly runnable for differential diagnosis.

The cutover commit must keep an explicit reference-CLI invocation for
maintainers. There is no automatic runtime fallback from Rust to Python.

## Acceptance criteria

- The write corpus can assert complete workspace state, raw stdin, modes, links,
  supported metadata, and artifact absence without importing uni-edit.
- Pure transformation vectors and Rust fault-injection tests cover the safety
  behavior that a subprocess fixture cannot deterministically induce.
- Every public command passes its differential slice before being marked done.
- Existing 53 cases remain compatible unless an intentional, reviewed contract
  correction is recorded.
- The complete Rust binary passes the full expanded corpus and three-platform
  release gate.
- The installed product runs without a Python interpreter.
- Documentation identifies Python as a development reference rather than the
  installed execution path after cutover.

## Consequences

- The migration costs more than translating functions because the write trust
  boundary is being made independently testable.
- Users gain a small, fast, cross-platform executable with no Python runtime
  requirement while adapters retain the same interaction model.
- Python and Rust coexist during implementation, increasing maintenance load
  temporarily.
- The corpus format becomes richer and more valuable to any future
  implementation.
- Fault-injection coverage becomes language-local by design; equivalence is
  established at public state transitions and outputs, not by forcing two
  runtimes to share mocks.
- Additional encodings, durable crash journals, AST-aware editing, MCP, and new
  adapter transports remain outside this migration.

## Alternatives considered

### Port commands first and add tests after parity looks close

Rejected. A byte-safety tool cannot use the implementation under construction
as the source of its own write contract.

### Put every failure into the subprocess corpus

Rejected. Deterministically forcing fsync, close, or a narrow replacement race
would require production test backdoors or platform-fragile orchestration.
Those invariants are better tested behind internal interfaces.

### Use a Rust dispatcher with Python fallback

Rejected. It would hide missing capability, retain the deployment dependency,
and allow release tests to pass through the reference implementation.

### Rewrite the adapters together with the core

Rejected. The CLI is already the stable ABI; changing both sides would enlarge
risk without product value.

### Delete Python as soon as the first Rust write succeeds

Rejected. The independent oracle is most valuable while the new write state
machine is young and must remain available through the cutover observation
period.

## References

- ADR-0014 (preflight, metadata, and optimistic write boundary)
- ADR-0024 (encoding evidence and write gates)
- ADR-0027 (exclusive verified creation)
- ADR-0028 (revision-bound zero-fuzz patch)
- ADR-0032 (all-preflight batch apply and conditional rollback)
- ADR-0034 (corpus-first parallel-core migration)
- ADR-0036 (recorded golden corpus)
- ADR-0037 (Rust read-only v1)
- ADR-0038 (Rust read-only hardening and release gate)
- docs/rust-full-core-roadmap.md
