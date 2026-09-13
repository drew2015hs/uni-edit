# ADR-0057: Revision-bound selection tokens for typed edits

## Status

Accepted (2026-09-11)

## Context

E2 in the ergonomics roadmap replaces the manual copy of old text, line
coordinates, and trailing-newline state between a focused read and its
write. The continuation-token precedent (ADR-0030) already establishes a
versioned, integrity-bound, size-capped token envelope in the core. The
typed transport from ADR-0056 is the emission and consumption surface.

## Decision

Add `uest1` selection tokens to the core and wire them through the typed
surface.

### Token contents and envelope

A selection token is `uest1.<base64url payload>.<base64url sha256>` with a
canonical JSON payload binding: token format version, canonical target
path, read policy fingerprint, exact revision, the 1-based inclusive line
range of the selection, the sha256 digest of the exact decoded selection
text (line terminators included, as they exist in the decoded view), and
the effective encoding, BOM, and newline evidence. The envelope, size
limits (4,096 bytes), canonical JSON encoding, checksum, and strict
malformed/stale rejection mirror the `uec2` continuation precedent. Tokens
are integrity-bound state carriers, never bearer authorization.

Selections are bound as complete line ranges rather than raw byte offsets:
re-decoding under the bound revision reproduces identical lines, so a line
range plus digest pins the exact bytes without encoding-dependent offset
math. Partial-line selections never receive tokens. Empty selection text is
reserved for the E4.3 observed zero-width caret form (`line_start ==
line_end` anchors the caret before that line, or `line_count+1` for EOF;
digest = sha256 of empty string); see ADR-0060.

### Emission

Typed `uni_edit_read` results (lines, find, full, and continuation reads)
add an additive `selection_token` field covering the complete selection
that was actually returned: the requested line span when fully returned,
the returned complete lines of a truncated read, the complete matched line
span of a find, or the full file for a complete full read. CLI output is
unchanged; emission on the CLI surface can be added additively later.

### Consumption

A typed `uni_edit_replace` accepting `selection_token` plus new UTF-8 text
revalidates, in order: envelope and checksum, canonical path identity,
current policy fingerprint, current revision, selection digest against the
re-decoded lines, and a non-empty selection. It then compiles the edit as
the nth non-overlapping literal replacement at the selection's position and
publishes through the same candidate and publication pipeline as strict
replace. Stale revisions, policy or config drift, path replacement,
tampered digests, replay after a successful write (the revision no longer
matches), malformed, oversized, and cross-path tokens fail closed without
writing.

## Consequences

The normal typed edit becomes two calls (read with token, replace with
token) with no copied text, coordinates, or trailing-newline state, meeting
the E2 budget of two calls. Optimistic concurrency is unchanged: the
revision check remains mandatory. E3 successor proofs landed in ADR-0059;
a selection token still does not authorize edits outside its bound lines or
after the bound revision changes.

## Acceptance criteria

- Token replacement produces the same exact bytes as strict replace for
  UTF-8, BOM, GBK, UTF-16, CR/LF/CRLF, and EOF fixtures.
- Malformed, oversized, cross-path, stale, replayed-after-write, and
  policy-drift tokens fail without writing.
- A selected line containing quotes, backslashes, non-ASCII text, CRLF, or
  no trailing newline needs no escaping or old-text reconstruction.
- Existing read and replace CLI output remains byte-identical.

## Outcome

Landed on 2026-09-11: the core `selection_token` module mints and strictly
decodes `uest1` tokens, typed reads emit them for complete line and find
selections, and the typed replace consumes a token plus new text through the
strict replace pipeline. The fault matrix (tampered payload, truncated
token, cross-path, replay after write, and policy drift) fails closed
without writing in the conformance tests, and existing CLI read and replace
output stayed byte-identical.

Amended for E4.3 (ADR-0060/A74): empty selection text is allowed only for an
explicit observed zero-width caret token; partial-line selections still never
receive tokens, and typed read never invents a caret from a truncated or
empty-file observation.

## Amendment (2026-09-13, ADR-0064)

Token replacements splice the validated snapshot byte span directly instead of
re-deriving an occurrence by full-text search, which cannot address selections
that overlap their own earlier non-overlapping matches.

## Alternatives considered

### Bind raw byte offsets

Rejected for E2. Raw offsets require encoding-dependent alignment (UTF-16
code units, GBK lead bytes) for every slice; line ranges under a pinned
revision pin the same bytes with less hazard. A byte-range binding can be
added as a versioned token format later if evidence demands it.

### Discrete operation_family / limits / trailing_newline fields

Deferred. E2 intentionally binds path, policy fingerprint (which includes
the config root), revision, inclusive line range, selection digest,
encoding, BOM, and newline. Digest coverage of the exact decoded selection
already pins trailing-newline / EOF shape without a separate field. Discrete
`operation_family`, output/search limit, raw byte-range, and explicit
`trailing_newline` bindings remain for a versioned token successor (E3 or a
later token format) if evidence shows the current envelope is insufficient.

### Emit tokens from the CLI too

Deferred. The typed surface is the normal agent path; CLI emission is an
additive follow-up that must not change existing output shape.

### Uncapped tokens carrying full text

Rejected. Tokens must stay bounded and integrity-checked; carrying text
would duplicate the read result and exceed the E0 result budget.

## References

- ADR-0030
- ADR-0054
- ADR-0056
- docs/agent-ergonomics-roadmap.md
