# ADR-0010: Harden trust and workflow cost before feature expansion

## Status

Accepted (2026-07-23)

## Context

A deep audit found that the core byte-preserving edit path is useful, but several surrounding promises are stronger than the implementation:

- current-state `verify` cannot detect every external byte-profile conversion under `auto/preserve`;
- managed scope can fail open when a file is undecodable;
- the Bash guard is heuristic and has common bypasses;
- config typos and documented recursive globs can silently misbehave;
- post-write verification can fail after bytes are already replaced;
- the four-command workflow and full skill injection add avoidable latency and model context.

The project also has deferred work for MCP, more encodings, and broader adapter support. Expanding those surfaces now would duplicate or freeze unstable policy semantics.

The complete evidence and acceptance criteria are recorded in `docs/findings/2026-07-23-deep-audit-and-roadmap.md`.

## Decision

Adopt two mandatory stages before feature expansion:

1. **Trustworthy write boundary**: strict schemas, path-based managed scope, root confinement, baseline-aware verification, byte-safe Git paths, preflight candidate validation, final compare-and-swap, and hardened/documented hooks.
2. **Low-noise product workflow**: two-call agent edits, compact outputs, minimal always-on context, onboarding/doctor/explain commands, semantic diff/preview, and explicit-risk defaults.

Every completed step must include:

- a focused ADR or an amendment when a material decision is made;
- regression tests;
- relevant documentation updates;
- a dedicated Git commit.

MCP, new encodings, AST-aware operations, additional adapters, and enterprise features remain deferred until both stages meet their exit criteria.

## Outcome (2026-07-24)

Stage 1 and Stage 2 passed their exit criteria under ADR-0011 through ADR-0019.
The conditional expansion gate in this ADR is satisfied. ADR-0020 then
established the S3.0 productization baseline before any capability expansion;
completing either gate makes deferred capabilities eligible for prioritization,
not automatically approved.

## Consequences

Positive:

- safety claims become testable and aligned with implementation;
- new APIs build on one policy/revision model;
- the safe workflow becomes cheaper in calls, output, and tokens;
- project progress is reviewable as small, reversible commits.

Costs:

- some 0.1 behavior and templates may change;
- explicit policy may be required where `auto/preserve` was previously accepted;
- feature breadth grows more slowly during hardening.

## Rejected alternatives

### Implement MCP first

Rejected because typed transport would improve invocation but would preserve the same verification and scope defects.

### Add more encoding detectors first

Rejected because detection breadth does not fix policy ambiguity, fail-open scope, or unsafe commit semantics.

### Treat hooks as the primary security boundary

Rejected because arbitrary shell behavior cannot be completely classified with a small regex guard. Hooks remain useful guardrails, while root confinement, revision proof, preflight validation, and baseline verification provide the enforceable core.

## References

- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `docs/implementation-plan.md`
- ADR-0002, ADR-0004, ADR-0006, ADR-0008, ADR-0009
