# ADR-0018: Use proposal-first onboarding and explicit diagnostics

## Status

Accepted (2026-07-23)

## Context

The trustworthy write boundary from Stage 1 and the low-noise agent workflow
from S2.1-S2.2 made configured repositories safer, but repository onboarding
still required people to copy a broad template and infer why a path was or was
not managed.

The audit identified five connected gaps:

- expected parser, fragment-file, and filesystem failures could escape as
  tracebacks instead of the CLI's structured error protocol;
- ASCII under `encoding = "auto"` could not accept non-ASCII replacement text,
  but the remedy was not explained;
- relative paths in file-backed edit specs depended on the caller's current
  working directory;
- there was no bounded policy discovery, config health check, path explanation,
  or environment diagnosis;
- adapter documentation distinguished enforcement levels, but no command
  reported whether the required runtime pieces were actually available.

An onboarding command that immediately activates broad policy would trade
setup convenience for unexpected workflow cost and unsafe encoding guesses.
Diagnostics therefore need to explain evidence and proposed action without
silently changing policy or bytes.

## Decision

### Proposal-first initialization

`uni-edit init --scan` performs a bounded repository scan and exclusively
creates `.uni-edit.proposed.toml`.

- The proposal starts with `managed = false`.
- Active rules use exact relative paths and are generated only for text that
  has a detected encoding, BOM, or newline risk.
- Ambiguous and binary-like files remain commented manual-review items; the
  command does not guess their policy.
- The scan skips common generated/VCS directories, symlinks, oversized files,
  and files beyond the configured count limit.
- The proposal must stay inside the scan root and is never overwritten.
- Generating a proposal does not activate `.uni-edit.toml`; a human reviews and
  explicitly promotes it.

### Explicit diagnostic surfaces

`config check` applies the strict config schema and additionally reports
first-match rules that an earlier rule makes unreachable.

`explain FILE` reports the config root, matched rule, managed decision, byte
profile, risk flags, and recommended action. ASCII under automatic encoding
gets a recommendation to configure UTF-8 before inserting non-ASCII text.
`explain` never converts the file.

`doctor` checks the Python runtime, CLI import, configuration, policy scope,
Git, and a selected host adapter. Adapter capability is reported as one of:

- `hard_guardrail`: the host-specific executable enforcement bundle is present;
- `guidance_only`: instructions are available without equivalent enforcement;
- `unavailable`: required runtime components are missing.

For Claude Code, the complete hook manifest, runner, shared `lib.sh`, and
executable entry scripts must be present before `hard_guardrail` is reported.
Missing or non-executable components are listed in diagnostic details. On
Windows, a Bash runtime is also required.

### Stable CLI errors and path bases

Argument parsing, missing or unreadable fragment/spec files, and expected
filesystem failures use the same structured nonzero error protocol as core
editing failures when `--agent` or `--json` is requested.

A relative target in a file-backed `apply` spec resolves from the spec file's
directory. A relative target in `apply -` resolves from the current working
directory because stdin has no stable filesystem location.

## Consequences

Positive:

- a new repository can discover risk without activating a wide policy;
- policy owners can validate rule reachability before enforcement;
- users and agents can see why a decision was made and what action is safe;
- ASCII behavior is actionable without an implicit encoding migration;
- adapter guarantees are observable instead of inferred from documentation;
- file-backed specs are portable across caller working directories;
- expected command failures remain machine-readable and do not leak
  tracebacks.

Costs and limits:

- scan output is a conservative proposal, not a complete repository
  classification;
- exact rules may be verbose and require later human consolidation;
- static first-match reachability checks cannot prove every possible glob
  interaction;
- `doctor` validates local components, not whether a host has enabled or
  granted every hook permission;
- no command in this decision performs policy activation or byte migration;
- newline migration and decoded edit preview remain S2.4 work.

## Rejected alternatives

### Write or overwrite `.uni-edit.toml` directly

Rejected because discovery is not authorization. It could unexpectedly block
native tools across a repository and destroy an existing policy.

### Generate a catch-all managed rule

Rejected because broad defaults recreate the workflow and token cost that
Stage 2 is intended to remove.

### Automatically select an ambiguous encoding

Rejected because a plausible decode is not evidence that a future write can
preserve the author's intended bytes.

### Automatically convert ASCII to UTF-8

Rejected because diagnostics should not mutate source files and some projects
require an explicit encoding policy review.

### Resolve every spec relative path from the process CWD

Rejected because a saved spec is a portable artifact with a natural base
directory. Stdin remains CWD-relative because it has no artifact location.

## References

- Audit findings A20, A21, A24, A26, and A29
- ADR-0012
- ADR-0016
- ADR-0017
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `src/uni_edit/diagnostics.py`
- `tests/test_cli_entry.py`
