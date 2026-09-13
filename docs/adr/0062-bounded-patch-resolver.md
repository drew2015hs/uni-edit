# ADR-0062: Bounded patch resolver with a strict committer

## Status

Accepted (2026-09-13)

## Context

E2–E5 keep `patch` zero-fuzz (ADR-0048): coordinates and removed/context text
must match the current snapshot exactly. Agents often hold a slightly stale
unified-diff proposal whose intended hunk only shifted because unrelated lines
were inserted nearby. Softening `apply_unified_patch` would break the strict
committer contract. Roadmap stage E6 therefore needs a **separate** resolver
that searches within a fixed window for exact context and emits either a
current strict patch, bounded structural candidates, or a fail-closed result.

E0 contract limits already reserve `resolver_window_lines: 10` and
`resolver_window_bytes: 8192`. The line limit is a radius: the search window
spans up to ten lines on either side of the proposed position (plus the
needle span for byte accounting), not a ten-line total window. Candidate tokens (`uect1`) remain E7 work; this
ADR's first slice returns structural locations for ambiguity.

## Decision

### Destination (full E6)

Add typed `uni_edit_resolve_patch` that accepts absolute `file`, a unified-diff
`diff` proposal, optional `expect_hash` binding the loaded revision, and
optional `config`. The resolver:

1. parses the proposal with the existing strict unified-diff grammar;
2. for each hunk, searches within the E0 line/byte window around the proposed
   location for a complete exact match of removed/context text;
3. never ignores whitespace, normalizes Unicode/newlines, discards context, or
   auto-picks among repeated candidates;
4. on a unique relocation, returns a current strict `resolved_diff` plus
   evidence (`proposed` vs `resolved` coordinates and window);
5. on multiple complete matches, returns capped structural candidates (≤8)
   without writing;
6. on none / partial / oversized-window / stale revision, fails closed.

`unified_diff::apply_unified_patch` and `uni_edit_patch` remain byte-for-byte
unchanged. Resolve-and-commit in one request is allowed only when both phases
use the same immutable snapshot and the normal publication barrier still
passes (E6.1).

### E6.0 slice

Land resolve-only: core resolver + typed tool + evidence + structural
multi-match output. No write path. No `uect1` minting.

### E6.1 slice

Same-snapshot resolve→preview/commit using the existing strict patch /
transactional `{patch}` committer, plus adversarial ambiguity tests.

## Consequences

- Slightly stale unique hunks become current strict patches without fuzzing
  commit.
- Ambiguous or inexact proposals never silently write.
- E7 can later replace structural candidates with `uect1` tokens.

## Acceptance criteria

- A hunk shifted only by unrelated inserted lines resolves uniquely with exact
  context.
- Repeated, partial, whitespace-different, newline-different, oversized-window,
  and stale-after-resolution cases fail or return candidates without writing.
- Existing `patch` semantics stay unchanged.
- Resolver evidence is bounded and auditable.

## Outcome

E6.0 landed 2026-09-12 as resolve-only under A77 / ADR-0062: core
`patch_resolver` plus typed `uni_edit_resolve_patch` return a current strict
`resolved_diff` with evidence, capped structural multi-match locations, or
fail-closed errors, without writing and without minting `uect1`.
`apply_unified_patch` / `uni_edit_patch` remain zero-fuzz.

E6.1 landed 2026-09-13 under the same ADR/issue: optional `commit` / `dry_run`
on `uni_edit_resolve_patch` reuse the same immutable `LoadedFile` snapshot for
resolve and strict patch preview/publication; ambiguity, zero-match, oversized
window, and stale-hash cases still never write; adversarial multi-match tests
cover identical blocks in-window. Destination E6.0–E6.1 is complete and A77 is
done. Candidate tokens (`uect1`) remain E7.

## Amendment (2026-09-13, ADR-0064)

Pure-insertion hunks (no old-side context) require `expect_hash` bound to the
current revision or exact context lines; unbound proposals fail closed with
`patch_resolve_failed` in every mode. A committing resolve on a managed path
requires the current revision like the strict patch path. Before success the
whole re-located diff is re-parsed and strictly applied in its returned order
(order, overlap, accumulated new coordinates, EOF). `resolver_window_bytes`
measures UTF-8 line text plus terminators. Candidate entries carry bounded
exact-text previews with explicit truncation flags.

## Alternatives considered

### Add fuzz offsets to `patch`

Rejected: ADR-0048 and the roadmap require a separate resolver and a strict
committer.

### Mint candidate tokens in E6.0

Deferred to E7 so tokens are defined once with find+resolver emission and
replace/apply consumption.
