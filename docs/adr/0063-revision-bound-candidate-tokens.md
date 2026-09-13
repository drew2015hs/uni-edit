# ADR-0063: Revision-bound candidate tokens

## Status

Accepted (2026-09-13)

## Context

E6 returns capped structural locations for ambiguous find and patch-resolver
matches (`occurrence`, `line`, `column`). Agents still copy occurrence numbers
(and often revision / old text) into a follow-up replace. That is error-prone
and reintroduces the manual binding E2/`uest1` already removed for unique
selections. Roadmap stage E7 therefore needs revision-bound opaque candidate
tokens so a caller can select one exact observed match without guessing.

E0 contract limits already reserve `candidate_token_max_bytes: 1024` and
`max_candidates_per_match: 8`. Narrowing selectors and a
`TxEdit::CandidateToken` apply variant remain later E7 work; this ADR's first
slice defines the token, mints it on ambiguity, and consumes it on replace.

## Decision

### Destination (full E7)

Add `uect1` candidate tokens to the core and wire them through the typed
surface.

1. Envelope prefix `uect1`, max 1024 bytes, parallel to `uest1` (path, policy
   digest, revision, span / selected-byte digest, encoding/newline profile,
   integrity checksum).
2. Mint from exact-find and bounded-patch-resolver ambiguity (≤8 candidates).
3. Typed replace (and later apply) consumes an exclusive `{candidate_token,
   text}` binding validated against the loaded snapshot; never auto-picks.
4. Exact narrowing constraints (line range, before/after anchors, enclosing
   text, context before/after) and transactional `TxEdit::CandidateToken` land
   in a later slice so tokens are defined once before sugar.

### E7.0 slice

Land mint/validate module; find + resolver emit candidate tokens alongside
compatibility `locations`; typed `uni_edit_replace` consumes exclusive
`{candidate_token, text}`. No narrowing selectors yet. No
`TxEdit::CandidateToken` yet. Occurrence-number paths stay available.

If minting a token would exceed 1024 bytes, fail closed for that candidate:
omit the token field and report truncation/guidance (`candidates_truncated` /
note) rather than minting truncated authority.

### E7.1 slice (landed)

Exact find-side narrowing selectors plus transactional apply consumption of
`CandidateToken`. A78 closes when destination E7 completes with this slice.

## Consequences

- Ambiguous matches become selectable without copying occurrence numbers.
- Tokens expire on path, policy, revision, or byte-profile drift; they never
  authorize guessing among candidates.
- Zero-fuzz `patch` and existing occurrence replace remain unchanged.
- E7.1 added exact narrowing and `TxEdit::CandidateToken` on the stable `uect1` foundation.

## Acceptance criteria

- Find and resolver `ambiguous_match` results include capped candidates with
  `uect1` tokens (≤8, each ≤1024 bytes) or explicit truncation notes.
- Replace with a valid token changes only that candidate's exact bound bytes.
- Stale, cross-path, oversized, and conflicting exclusive-mode inputs fail
  without writing.
- Occurrence-number and zero-fuzz patch behavior remain available and
  unchanged.

## Outcome

E7.0 landed 2026-09-13 under A78 / ADR-0063: `uect1` mint/emit from find and
resolver `ambiguous_match`, exclusive typed replace `{candidate_token,text}`,
fail-closed oversized mint, compatibility `locations` retained. E7.1 landed
2026-09-13 under the same ADR: exact find-side narrowing
(`within_lines`/`after_anchor`/`before_anchor`/`enclosing`/`context_before`/
`context_after`) filters candidates without auto-picking, and
`TxEdit::CandidateToken` is consumed by transactional apply/preview. Destination
E7 complete; A78 done. Residual backlog remains A30 / S3.2 only; no E8.

## Amendment (2026-09-13, ADR-0064)

`line_column_at` floors to UTF-8 char boundaries so multi-byte spans validate
without panicking; narrowing contexts compare raw bytes, and `within_lines`
uses the core CR/LF/CRLF line model with full match-span containment. Find and
resolver candidates return bounded exact-text previews (`preview`,
`preview_truncated`) for explicit selection without extra read authority.

## Alternatives considered

### Soften ambiguous_match into auto-pick

Rejected: the roadmap and E0 contract require explicit candidate selection,
never automatic choice among repeated matches.

### Reuse `uest1` for partial-line / multi-match candidates

Rejected: selection tokens bind complete observed line ranges from unique
reads; candidate tokens bind one exact match span among many and have a
stricter 1024-byte budget.

### Mint truncated tokens when over budget

Rejected: truncated authority is worse than omitting the token and reporting
`candidates_truncated` / guidance so the caller can narrow.
