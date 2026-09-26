# ADR-0043: Report native doctor and install-layout evidence honestly

## Status

Accepted (2026-07-27; amended by ADR-0071 on 2026-09-26)

## Context

`uni-edit doctor` is both an onboarding command and a safety claim. The Python
reference reports its own Python version, wrapper discovery, configuration,
Git repository, policy scope, and host-adapter artifacts. Copying its first two
checks literally into the native product would make Rust appear to depend on
Python and could report the wrapper as healthy while the executing binary is a
different or stale build.

The complete-product migration also introduces several legitimate layouts: a
source checkout, an agent-plugin bundle selected by the host, and an installed
binary with shared adapter assets. Doctor must locate those assets without
executing them, and it must not turn optional integration guidance into a false
hard-enforcement claim.

## Decision

Implement doctor as native Rust library logic with an injectable host-evidence
boundary and a thin CLI renderer. It never invokes Python and never falls back
to the reference implementation.

Keep the established detailed, agent, and plain output envelopes, check order,
exit status, adapter schema, and warning/failure meanings. The runtime-specific
checks intentionally report the implementation actually running:

- `runtime` reports the Rust package version and target architecture/OS;
- `cli` validates the current executable and reports any independently found
  `uni-edit` on `PATH` for shadowing diagnosis;
- configuration and policy checks reuse the native config parser;
- Git repository discovery uses the exact-argv process boundary from ADR-0041;
- adapter checks inspect files and executable permission bits but never import,
  source, or execute an adapter artifact.

Warnings are non-fatal. A broad or absent managed policy and a guidance-only
adapter remain warnings. Missing configuration, an unusable current executable,
missing Git, or a selected adapter that cannot run are failures. An ordinary
non-Git directory remains a warning because single-file operations still work.

For `--adapter auto`, preserve the host detection priority: Claude, Cursor,
OpenCode, Gemini, Codex, then standalone. Explicit selection always wins.
Environment inspection is captured once so tests and one invocation cannot
observe internally inconsistent host state.

Resolve the adapter bundle root in this order:

1. non-empty `CLAUDE_PLUGIN_ROOT` or `UNI_EDIT_REPO_ROOT`;
2. an ancestor of the current executable containing the shared skill;
3. `../share/uni-edit` relative to the executable prefix;
4. the Cargo manifest parent only when it still contains the shared skill;
5. the current executable's directory as an evidence-only fallback.

This layout becomes the packaging contract for the later native installer.
Host evidence records the resolved current executable, PATH lookup, Bash lookup,
bundle root, and adapter-detection variables. Tests inject it rather than
mutating process-global environment variables.

## Consequences

- A healthy native installation does not require Python and doctor says so
  explicitly.
- Detailed output differs from the Python maintainer oracle only where runtime
  identity and executable location are inherently implementation-specific.
- Adapter capability claims remain conservative: only the complete Claude hook
  set with Bash is `hard_guardrail`; Cursor and instruction-based adapters are
  `guidance_only`; incomplete selected adapters are `unavailable`.
- The future installer must place shared adapter assets at the documented
  prefix-relative location or set `UNI_EDIT_REPO_ROOT`.
- Because artifact inspection is passive, doctor cannot prove that a host has
  loaded an adapter; it proves only that the selected transport is locally
  available and states the resulting enforcement level.

## Acceptance criteria

- Rust doctor covers all adapter types, missing artifacts, missing executable
  bits, missing Bash, auto detection, config states, Git states, and all three
  output presentations.
- Rust output contains a passing `runtime` check and no Python requirement.
- The running binary remains healthy when invoked directly even if no separate
  PATH entry exists, while still showing PATH shadowing evidence.
- CLI help and invalid-argument behavior remain Python-compatible.
- Formatting, warnings-as-errors clippy, unit/integration tests, locked release
  build, Python regression tests, and the executable corpus remain green.

## Alternatives considered

### Preserve the Python check in native doctor

Rejected. It would report an obsolete dependency and could fail a complete
native installation for an irrelevant host condition.

### Treat every installed instruction file as hard enforcement

Rejected. Repository guidance, skill injection, and session bootstrap do not
prevent a host from writing through another tool.

### Execute hook artifacts as a doctor probe

Rejected. Health inspection should be passive and deterministic; executing
host hooks creates side effects and expands the trust boundary.

### Use only a compile-time repository path for assets

Rejected. Relocated release binaries would depend on the build machine and
produce misleading results after installation.

## Amendment (2026-09-26, ADR-0071)

Missing configuration is now a warning, not a failure: without a config every
path resolves unmanaged, so single-file operations still work - the same test
that keeps an ordinary non-Git directory a warning. A config that exists or is
named with `--config` but cannot load stays a failure. The `--agent`
projection also carries the inspected `root` and `findings`, every non-pass
check with its message and action.

## References

- ADR-0033 (shared adapter bootstrap and honest diagnostics)
- ADR-0039 (complete native product and no fallback)
- ADR-0041 (native library and exact-argv Git boundary)
- ADR-0071 (missing configuration warns; projection findings)
- `docs/rust-full-core-roadmap.md`
