# ADR-0060: Transactional single-file typed apply

## Status

Accepted (2026-09-12)

## Context

E1–E3 landed a typed MCP transport, revision-bound selection tokens (`uest1`),
and successor proofs (`uesp1`) for single-replace write-then-write. Agents can
read once and replace an observed span, then continue inside the produced scope
without a mechanical middle read. What remains awkward is several related
edits in one already-observed file: the natural path is still a chain of
replaces, or an opaque legacy apply JSON string that cannot consume selection
tokens or successor proofs.

Legacy apply already supports one-file multi-edit and one-candidate
publication, but it applies edits **sequentially** on mutating text
(ADR-0011). Later staged edits can depend on earlier transforms, line shifts
are not compiled away, and there is no overlap or mixed-revision preflight for
token-bearing ops. Roadmap stage E4 requires one typed read followed by one
multi-edit commit against an immutable snapshot, with preview parity and a
single publish/verify barrier. Cross-file batch atomicity (ADR-0032 version 2)
stays separate.

## Decision

### Destination (full E4)

Add a typed single-file transactional apply path that may combine:

- selection-token replacements;
- exact unique replacements bound to the current read proof;
- strict hunk operations;
- insertion or deletion represented by observed zero-width or exact selections;
- successor-proof-scoped edits from earlier verified results.

The core must preflight every edit against **one immutable snapshot**, reject
invalid or overlapping ranges, define deterministic edit ordering, compile all
operations to snapshot byte ranges before candidate construction, publish once,
and verify once. Preview and commit must share the same compiler so candidate
bytes match when revision and policy are unchanged. Absolute MCP paths
(ADR-0058) remain mandatory. Legacy apply-spec v1/v2 sequential semantics are
not silently redefined.

Fail-closed outcomes include overlap, duplicate range, stale token, mixed
revision, and invalid ordering, all before any write. Successful agent/typed
results emit additive `changed_range` and `successor_proof` with
`prior_scope` as the union of authoring selection scopes (and produced spans),
reusing the E3 envelope.

### First slice (E4.0)

Land a narrow first slice that hits the exit-gate story without waiting for
every edit variant:

1. One loaded snapshot (`file` + shared revision/policy).
2. N **non-overlapping** edits of:
   - `{ selection_token, text }`
   - optionally `{ old, new [, occurrence] }` bound to the same snapshot
     revision / read proof
3. Snapshot-range compilation, overlap/mixed-revision preflight, one
   `PreparedCandidate`, one publish, one verify.
4. Typed apply/preview accept this structured request beside the legacy
   opaque `spec` string; agent projection surfaces successor fields.

Deferred beyond E4 (outside this ADR's destination): changing CLI apply-spec
v1/v2 wire semantics and cross-file atomicity expansion (ADR-0032). Consuming
`successor_proof` inside apply edits landed as the E4.1 slice below. Strict
hunk / patch fragments inside apply landed as the E4.2 slice below. Zero-width
insert/delete sugar landed as the E4.3 slice below. Full-file observation
reuse landed as the E4.4 slice below. Destination edit variants E4.0–E4.4 are
landed; CLI v1/v2 wire remains deliberately unchanged.

### E4.1 slice

Extend the typed transactional apply path so `edits` may include
non-overlapping whole-scope successor replacements:

1. `{ successor_proof, text }` replaces the entire ADR-0059-bound prior /
   produced scope with `text` (same semantics as typed `uni_edit_replace`
   successor consumption).
2. Proof edits compile against the same immutable snapshot as E4.0
   selection-token and exact-unique ops; they may mix with those shapes in
   one request when every edit binds the same path, policy, and revision and
   ranges do not overlap.
3. Path, policy, revision, profile, digest, and scope checks reuse ADR-0059
   fail-closed codes (`invalid_successor_proof`, `successor_proof_stale`,
   `successor_proof_replay`, `successor_proof_too_large`,
   `successor_proof_out_of_scope`) before any write.
4. Preview and commit continue to share one compiler; successful agent/typed
   apply still emits additive `changed_range` and `successor_proof` with a
   unioned `prior_scope`.

### E4.2 slice

Extend the typed transactional apply path so `edits` may include exclusive
strict unified-diff patch fragments compiled onto the same immutable snapshot:

1. `{ patch }` carries hunk-only or `---`/`+++` unified diff text (headers
   diagnostic only; ADR-0048). One edit may contain multiple hunks.
2. Each hunk compiles to a snapshot byte span (old line coords → range;
   new side → replacement text) and joins the existing overlap / duplicate /
   adjacent-ok / right-to-left materialize pipeline with E4.0/E4.1 shapes.
3. Patch edits bind revision through top-level typed `expect_hash` equal to
   the loaded snapshot; mixed requests must agree (`mixed_revision`). Stale
   hash, invalid patch grammar, and overlapping spans fail closed before any
   write.
4. Preview and commit share one compiler; preview does not mint successor
   fields; successful apply still emits additive `changed_range` and
   `successor_proof` with a unioned `prior_scope`.
5. Legacy `uni_edit_patch` and apply-spec v1/v2 remain unchanged.

### E4.3 slice

Extend selection tokens and the typed transactional apply path so observed
zero-width carets and exact-selection deletes are first-class sugar:

1. **Delete:** a non-empty observed selection token (or successor whole-scope)
   with empty `text` replaces the bound span with `""`.
2. **Insert:** an observed zero-width selection token (`byte_start ==
   byte_end`, empty `selection_text`, digest = sha256 of empty string) with
   non-empty `text` inserts at that caret. `uest1` mint/validate allow empty
   selection text only for this caret form (`line_start == line_end` anchors
   the caret before that line, or `line_count+1` for EOF); partial-line
   selections still never receive tokens (ADR-0057 amendment).
3. Typed read mints a zero-width token only for an explicit empty insertion
   point; it never turns a truncated or empty-file read into a silent caret.
4. Unique `{old,new}` continues to reject empty `old`. Caret and delete edits
   join the existing overlap / duplicate / right-to-left materialize pipeline
   with E4.0–E4.2 shapes.
5. Preview and commit share one compiler; preview does not mint successor
   fields; successful apply still emits additive `changed_range` and
   `successor_proof` with a unioned `prior_scope` when emission remains
   in-budget.

### E4.4 slice

Allow full-file observation reuse for selection tokens and successor proofs
when the establishing read (or produced change) truly covers the whole file,
without inventing authority from truncated observations:

1. A typed read may mint a full-file `uest1` selection token only when the
   returned observation is complete file content (not a truncated window).
2. Verified writes may emit a full-file `prior_scope` / `uesp1` successor
   proof when the union of authoring and produced scopes covers every line of
   the post-write file, still within the 512-byte envelope.
3. Oversized full-file proofs fail closed with `successor_proof_too_large`
   rather than truncating scope or silently omitting the proof fields.
4. Valid full-file proofs and tokens are consumable by typed replace and
   transactional apply like any other scope; no new edit shape is introduced.
5. Preview still does not mint successor proofs. CLI apply-spec v1/v2 wire
   semantics and cross-file atomicity remain outside E4.

## Consequences

- Three non-overlapping edits in one observed file become one typed read and
  one typed commit on the E4.0 path.
- Sequential legacy apply remains available for existing corpus and CLI
  callers; E4 does not weaken ADR-0011 for that wire format.
- E3 successor proofs become usable after a multi-edit commit via unioned
  prior/produced scope emission; E4.1 makes apply itself able to consume
  those proofs for continued same-file editing without a middle read.
- E5–E7 remain proposal-only until separately promoted.

## Acceptance criteria

- Three non-overlapping selection-token edits require one typed read and one
  typed commit on the E4.0 path.
- A verified apply (or replace) successor proof can drive a later typed
  transactional apply `{successor_proof, text}` edit without a middle read;
  stale, replay, oversized, invalid, and out-of-scope proofs fail before
  publication.
- Overlap, duplicate range, stale token, mixed revision, and invalid ordering
  fail before publication.
- One-file apply preserves exact byte profiles across the codec/newline
  matrix already covered by the product gates.
- Preview and commit candidate bytes are identical when revision and policy
  remain unchanged.
- Publication and verification occur once per successful request.
- Legacy v1/v2 apply corpus and CLI behavior stay byte-compatible.
- Successor emission after multi-edit uses a coherent unioned `prior_scope`.
- A typed transactional apply may include exclusive `{ patch }` edits that
  compile strict unified-diff hunks onto the same immutable snapshot as other
  E4 shapes; stale `expect_hash`, invalid patch grammar, and overlapping spans
  fail before publication; preview and commit candidate bytes match when
  revision and policy are unchanged.
- Observed zero-width caret tokens insert with non-empty `text`, and exact
  selections (or successor scopes) delete with empty `text`; bogus empty
  non-caret tokens and empty unique-`old` remain fail-closed; preview/commit
  candidate bytes match when revision and policy are unchanged.
- Full-file selection tokens and successor proofs are allowed only for true
  whole-file observations or produced scopes; truncated reads never invent
  full-file authority; oversized proofs fail with `successor_proof_too_large`
  rather than truncating or silently omitting emission.

## Outcome

Landed on 2026-09-12 as E4.0: `transactional_apply` compiles non-overlapping
`{selection_token, text}` and optional `{old, new}` edits against one immutable
snapshot into a single `PreparedCandidate`, then publishes and verifies once.
Typed `uni_edit_apply` / `uni_edit_preview` accept `file`+`edits` mutually
exclusive with legacy `spec`; overlap, duplicate range, and mixed revision fail
closed before any write; agent apply projects additive `changed_range` and
`successor_proof` with a unioned prior-scope envelope. Legacy v1/v2 sequential
apply remains intact.

Landed on 2026-09-12 as E4.1: the same compiler accepts exclusive
`{successor_proof, text}` whole-scope edits (alone or mixed with E4.0 shapes),
reusing ADR-0059 validation without publishing from the compiler; stale,
replay, overlap, and mixed shapes fail closed before any write; preview
compiles proof edits without minting successor fields.

Landed on 2026-09-12 as E4.2: the same compiler accepts exclusive `{patch}`
edits that compile strict unified-diff hunks onto the immutable snapshot
(alone or mixed with E4.0/E4.1 shapes); top-level typed `expect_hash` binds
patch revision; stale hash, invalid patch grammar, and overlapping spans fail
closed before any write; preview shares the compiler without minting successor
fields.

Landed on 2026-09-12 as E4.3: `uest1` mint/validate allow empty selection text
only for line-anchored zero-width carets; typed read mints carets only via
explicit `insert_before`; transactional apply accepts caret insert and
empty-`text` delete on exact selections/successor scopes; unique empty-`old`
and bogus empty non-caret tokens fail closed; preview shares the compiler
without minting successor fields.

Landed on 2026-09-12 as E4.4: typed reads mint full-file `uest1` only when the
observation truly covers the whole file (truncated text-path reads never invent
full-file authority); verified writes may emit full-file `prior_scope` /
`uesp1` within the 512-byte budget and fail closed with
`successor_proof_too_large` rather than truncating or silently omitting;
consumable by replace and transactional apply. Destination E4.0–E4.4 is
complete; CLI apply-spec v1/v2 wire remains deliberately unchanged; cross-file
atomicity remains ADR-0032, not E4.

## Amendment (2026-09-13, ADR-0064)

`{old,new}` edits now require and validate the top-level `expect_hash`
(missing, mistyped, empty, and stale hashes fail closed; explicit hashes are
validated for token/proof-only edits too). `compile_hunk_spans` carries the
full strict patch semantics (new-coordinate proof, EOF no-newline rules), so a
patch accepted transactionally applies identically through `uni_edit_patch`.
Materialization applies the wider span first at an identical start so
zero-width carets compose deterministically. Verified writes whose typed
response would exceed the frozen 65,536-byte budget are refused pre-write
(`response_too_large`).

## Alternatives

- **Overload legacy apply-spec v1 with token fields.** Rejected: unknown-field
  rejection and sequential semantics would either break corpus callers or
  silently mix snapshot and mutating models.
- **Land full E4 edit variants in one commit.** Rejected for this promotion's
  first implementation slice: too much surface area before the snapshot
  compiler and overlap preflight are proven.
- **Expand version 2 cross-file batch instead.** Rejected: roadmap and
  ADR-0032 keep cross-file atomicity separate from single-file transactional
  typed apply.
