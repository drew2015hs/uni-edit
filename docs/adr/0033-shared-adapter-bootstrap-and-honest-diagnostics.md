# ADR-0033: Share a compact adapter bootstrap and report proven capabilities

## Status

Accepted (2026-07-24; amended 2026-12-05 for A99, the SessionStart limits
count the resolved CLI path at a nominal length)

## Context

The detailed `using-uni-edit` skill is 21,074 UTF-8 bytes. OpenCode injected
that entire document on every session even though routine edits need only the
managed-file rule and the normal two-call workflow. Claude/Cursor already used
a separate short literal in `hooks/session-start`, while Gemini imported the
full skill. Those copies could drift and charged different token costs for the
same policy.

The adapter branch of `doctor` had a separate correctness problem: every host
was checked against the Claude hook bundle. An OpenCode, Gemini, Codex, or
standalone result could therefore say `hooks_available=true` merely because
unrelated Claude files existed. It did not prove what that host could load or
block.

## Decision

Add `skills/using-uni-edit/BOOTSTRAP.md` as the single compact routine-workflow
source. Its encoded size has a hard regression budget below 1,000 bytes.

- Claude and Cursor SessionStart read this file and may append only the
  resolved CLI hint before wrapping it as host JSON.
- OpenCode registers the full skill directory for on-demand discovery but
  injects only the shared bootstrap through its system transform.
- Gemini imports the shared bootstrap instead of the full skill.
- Codex keeps `AGENTS.md` as its repository-policy transport because that host
  has no portable Markdown include contract; the shared bootstrap and detailed
  skill remain installed/discoverable guidance artifacts.
- `SKILL.md` remains the detailed on-demand source for setup, quoting,
  continuation, batch recovery, risky encodings, and troubleshooting.

Redesign adapter diagnosis around an explicit per-host artifact and capability
matrix:

| Adapter | Required transport | Hook layer | Proven write guard | Enforcement |
|---------|--------------------|------------|--------------------|-------------|
| Claude | plugin manifest, shared guidance, full hook bundle, Bash | Session/Pre/Post | yes, when every check passes | `hard_guardrail` |
| Cursor | plugin manifest, shared guidance, SessionStart hook, Bash | SessionStart only | no | `guidance_only` |
| OpenCode | plugin module and shared guidance | none proven by this bundle | no | `guidance_only` |
| Gemini | instruction import and shared guidance | none | no | `guidance_only` |
| Codex | `AGENTS.md` and shared guidance | none | no | `guidance_only` |
| Standalone | CLI only | none | no | `guidance_only` |

Missing required artifacts or a required Bash runtime makes that host
`unavailable`. Unrelated hook files cannot upgrade another adapter. Doctor
retains compatibility fields, adds structured artifact evidence and explicit
bootstrap/skill/hook/write-guard/post-verify capabilities, and exposes the same
essential evidence in compact `--agent` output.

`hard_guardrail` means only that the current Claude integration proves its
configured interception and verification hooks are present and executable. It
does not turn the heuristic shell guard into a security sandbox and does not
claim capabilities for another host.

## Acceptance criteria

- `BOOTSTRAP.md` is below 1,000 UTF-8 bytes.
- Claude/Cursor SessionStart output and OpenCode injected context are each
  below 1,000 UTF-8 bytes, contain the exact shared bootstrap, and do not
  contain the full skill heading.
- OpenCode still registers `skills/`, and Gemini imports `BOOTSTRAP.md`.
- A missing OpenCode bootstrap fails visibly instead of silently omitting policy.
- The full `SKILL.md` remains present and the bootstrap points to
  `using-uni-edit` on demand.
- A capability-matrix test covers all six adapter modes.
- Removing one host-specific artifact makes only that host unavailable and
  reports the exact path.
- Missing Bash disables only the hook-based Claude/Cursor integrations.
- Only complete Claude reports write guard, post-write verification, and
  `hard_guardrail`; every other complete adapter remains `guidance_only`.
- CLI agent output includes the capability evidence without the full artifact
  inventory on successful runs.

## Consequences

- OpenCode startup policy shrinks from a 21,074-byte detailed skill to a
  706-byte wrapped context in the current tree.
- Claude, Cursor, OpenCode, and Gemini cannot drift between separate routine
  policy copies.
- Detailed help remains available without taxing every routine session.
- Diagnostics become slightly more verbose internally, but successful compact
  output stays small and failures identify the exact missing adapter artifact.
- Adding a new adapter now requires an explicit artifact/capability entry and
  tests; it cannot inherit Claude enforcement accidentally.

## Alternatives considered

### Keep separate short literals in every adapter

Rejected. Their behavior and token budgets would drift independently.

### Inject the full skill everywhere for consistency

Rejected. Consistency does not justify paying roughly 21 KB of repeated
startup context for routine two-call edits.

### Infer hard enforcement from any hook files in the bundle

Rejected. Files belonging to one host do not prove that another host loads or
executes them.

### Mark every non-Claude host unavailable

Rejected. Their instruction transports are valid guidance integrations; they
must be described honestly as `guidance_only`, not treated as absent.

## References

- ADR-0017
- ADR-0018
- ADR-0026
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md` (A42)
- `skills/using-uni-edit/BOOTSTRAP.md`

## Amendment (2026-12-05, A99)

The SessionStart limits count the resolved CLI path as 64 bytes, whatever its
real length. The path is the one part of the output that the install location
decides. Counted as emitted, the acceptance test depended on where the
repository was checked out: on 2026-12-05 it measured 1,006 and 1,049 bytes
in two Windows checkouts and failed, and it passed on the hosted Linux
runner, with the same bootstrap and wrapper in all three.

With the path counted as 64 bytes, the Claude-shaped output measures 976
bytes and its context 892 bytes for the current 769-byte `BOOTSTRAP.md`. The
1,000-byte limits and the `BOOTSTRAP.md` limit are unchanged.
