# ADR-0023: Enforce one active documentation register and explicit history

## Status

Accepted (2026-07-24)

## Context

Audit item A35 found multiple kinds of documentation drift:

- current terminology still claimed that `apply` required a staged file after
  stdin support had shipped;
- the original conditional MCP gate was described as unresolved after the
  plugin had been dogfooded and its feedback addressed;
- a 2026-06-19 findings file, an implementation plan, and the 2026-07-23 audit
  register could each be read as the active backlog;
- ADR-0008's wide consumer default conflicted with ADR-0019's later narrow
  proposal-first policy;
- three early ADRs had no explicit status, and local Markdown references were
  not checked automatically.

Editing historical documents until they read as if written today would erase
useful decision context. Leaving every dated statement operational would make
it impossible for users and agents to know which instructions are current.

## Decision

Use `docs/findings/2026-07-23-deep-audit-and-roadmap.md` as the only active
canonical register for issue status, priority, acceptance evidence, and open
work. `docs/implementation-plan.md` is an execution mirror, not an independent
source of demand.

Adopt explicit lifecycle classes documented in `docs/README.md`:

- the active register carries one machine-readable active marker;
- the implementation plan carries an execution-mirror marker;
- older dated findings and checkpoints carry archive markers and preserve
  time-bound statements as historical evidence;
- ADRs carry a `## Status` section and use outcomes, amendments, and
  supersession to reconcile later decisions;
- backup snapshots remain frozen and are excluded from current checks.

Reconcile the known material decisions:

- ADR-0002 is superseded because its validation condition is satisfied; MCP is
  eligible for a separate proposal but is neither approved nor active work;
- ADR-0008 still requires explicit consumer configuration, while ADR-0019
  supersedes its wide default with narrow, reviewed opt-in rules;
- ADR-0010 records that Stage 1 and Stage 2 passed;
- ADR-0004 records that compact output and minimal context resolved routine UX
  noise without requiring MCP.

Add `scripts/docs_checks.py` as a standard-library gate. It validates:

- contiguous ADR numbering, explicit allowed statuses, and resolvable ADR
  references;
- exactly one active register plus required archive and execution markers;
- local Markdown links outside frozen backups;
- A33-A35 completion, A30-A32 as the only open issues, and matching S3.0
  execution checkboxes;
- absence of known superseded wording in current operational documents.

Run the checker directly in CI and cover its missing-status and broken-link
failure modes with unit tests.

## Consequences

- Users and agents have one place to answer "what remains?".
- Historical evidence stays reviewable without silently competing with current
  policy.
- Future ADR, link, issue-status, and stale-wording drift fails locally and in
  CI.
- The checker intentionally validates structural invariants, not prose quality
  or every possible semantic contradiction.
- Adding a new active register or changing the canonical open issue set requires
  an explicit checker and documentation update.

## Alternatives considered

### Delete old findings and checkpoints

Rejected. They explain why earlier workflow and permission decisions were made
and remain useful audit evidence.

### Rewrite all historical statements into present tense

Rejected. It would obscure chronology and make old session evidence appear to
describe behavior that did not exist at the time.

### Keep multiple backlogs and cross-link them

Rejected. Cross-links do not resolve conflicting ownership or make status drift
machine-detectable.

### Use a full Markdown parser

Deferred. The repository needs deterministic local-link and lifecycle checks,
not rendering or CommonMark conformance, and the standard-library checker keeps
the quality gate dependency-free.

## Amendment (2026-12-05, publication)

Before publication the repository dropped, from the tree and from history:

- `docs/checkpoints/` and the 2026-06-19 agent-workflow friction findings,
  which recorded sessions in private consumer repositories;
- `docs/backups/`, frozen copies of superseded agent guidance;
- the 2026-09-23 commit audit, which nothing referenced.

This reverses "Delete old findings and checkpoints" for those files only. The
decisions that followed from them remain recorded in ADR-0003 through ADR-0009.

What changes for the rest of the documentation set:

- The lifecycle classes are the active register, the implementation plan,
  dated findings, and ADRs. There is no checkpoint or backup class, and
  `scripts/docs_checks.py` no longer looks for those directories.
- Consumer repositories and agent sessions named in the remaining documents
  are placeholders: `consumer-repo-a`, `consumer-repo-b`, and `session-a` to
  `session-d`.
- References to the removed findings name the finding numbers instead of a
  file path.
- Commit hashes cited in documents refer to the published history.
