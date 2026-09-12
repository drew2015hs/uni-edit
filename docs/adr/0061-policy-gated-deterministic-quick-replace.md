# ADR-0061: Policy-gated deterministic quick replace

## Status

Accepted (2026-09-13)

## Context

E1–E4 landed typed transport, selection tokens, successor proofs, and
transactional single-file apply. Ordinary typed replace still requires an
agent-supplied `expect_hash` (or a selection/successor proof) even when the
edit is fully specified as an exact unique `old`→`new` substitution—for
example a version bump in an opted-in UTF-8 config file. The ergonomics
roadmap stage E5 requires a one-call quick-replace path that relaxes only the
explicit agent read-proof requirement, not byte identity, concurrency, or
profile safety.

`--no-require-hash` is the wrong escape hatch: it applies only to unmanaged
paths and does not express policy opt-in. There is no `quick_replace` policy
key today; `Rule` carries only `glob` / `encoding` / `newline` / `managed`.

## Decision

### Policy

Add boolean `quick_replace` to `[defaults]` and each `[[rules]]` entry, default
**false** when omitted, with the same inheritance pattern as `managed`.
Unknown-key allowlists gain `quick_replace` beside the existing fields.

### Eligibility

Typed quick replace is allowed only when all of the following hold:

1. the resolved rule has `quick_replace = true`;
2. effective encoding is an explicit low-risk value (`utf-8` or `ascii`), not
   `auto` or a legacy codec;
3. newline policy is not mixed/ambiguous in a way that excludes the path;
4. `old` and `new` are non-empty UTF-8 text;
5. `old` matches exactly once in the loaded snapshot (no `occurrence`).

Otherwise the call fails closed with `quick_replace_not_allowed` (or existing
uniqueness codes) and points the caller at the normal read-proof workflow.

### Typed surface

Overload `uni_edit_replace` with a fourth mode: `file` + `old` + `new` without
`expect_hash`, `selection_token`, `successor_proof`, or `occurrence`. Do not
add a separate tool. When `expect_hash` is present, existing managed hash
semantics remain unchanged.

### Internals

Quick replace still loads and snapshots the file, proves path/policy scope,
finds one exact match, constructs and validates the candidate, rechecks the
snapshot at the publication barrier, publishes, reloads, and verifies exact
bytes. Successful agent results may still emit additive `changed_range` and
`successor_proof` when in budget.

### Explain

`explain` reports `effective.quick_replace` and whether quick replace is
currently available for the path (flag plus profile eligibility), with an
actionable recommendation when the flag is set but the profile blocks it.

## Consequences

- Opted-in exact unique version bumps complete in one typed call.
- Non-opted-in and risky profiles keep requiring read proofs.
- Policy TOML and `explain` make availability visible.
- E6/E7 remain separate promotions under later ADRs.

## Acceptance criteria

- An opted-in exact unique replacement succeeds without `expect_hash`.
- Zero or repeated matches fail without writing.
- Stale publication races and path/config changes still fail closed.
- Non-opted-in and risky profiles return `quick_replace_not_allowed` (or
  equivalent actionable guidance).
- `explain` reports flag and availability/why-blocked.
- Managed replace with `expect_hash` remains byte-compatible.

## Outcome

Landed 2026-09-13 as E5 / A76: `quick_replace` policy (default false),
typed `uni_edit_replace` fourth mode without `expect_hash` for opted-in
low-risk UTF-8/ASCII unique exact matches, `explain` availability reporting,
and fail-closed `quick_replace_not_allowed` when policy or profile blocks.

## Alternatives considered

### New `uni_edit_quick_replace` tool

Rejected for the first land: the E0 contract already budgets a one-call
version-bump on the replace family; a fourth mode on `uni_edit_replace` keeps
the tool surface additive without a new family.

### Reuse `--no-require-hash`

Rejected: unmanaged-only semantics and no policy opt-in or profile gate.
