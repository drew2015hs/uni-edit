# ADR-0064: Cross-platform hardening and conformance repair for the typed surface

## Status

Accepted (2026-09-13)

## Context

A full repair and cross-platform acceptance pass over E0–E7 (A68–A78, commits
58914a3..c0154c3) found fifteen defects (F01–F15) plus contract-completion
gaps: the non-Windows build failed on cfg-visibility; transactional old/new
edits bypassed revision validation; token/proof replacements re-located their
targets by full-text search and corrupted overlapping repeated spans;
successor proofs widened over unobserved content; the transactional patch
compiler dropped strict new-coordinate and EOF checks; multi-byte text panicked
the typed server; the resolver guessed locations for pure inserts and returned
non-applicable resolved diffs; proof overflow mislabeled verified writes as
recovery; minting dropped explicit config bindings; the frozen typed result
budget was not enforced; quick replace inherited newline-normalized fallback;
`within_lines` used an LF-only line model; continuation reads minted no token;
and ownership checks missed reference-path execution. Each defect has a
regression test named after its F-number; this ADR records the durable
decisions.

## Decision

### Snapshot-span replacement replaces occurrence re-location (F03/F06/F12)

Selection-token, candidate-token, and successor-proof replacements splice the
validated snapshot byte span directly (`EditSpan` on `PreparedCandidate`).
They never re-derive a match occurrence by full-text search, which cannot
address spans that overlap their own earlier non-overlapping matches.
`line_column_at` floors to UTF-8 char boundaries; narrowing contexts compare
raw bytes and the `within_lines` model uses the core CR/LF/CRLF line spans with
full match-span containment.

### Successor scope is mapped, not unioned (F04/F08/F09)

`attach_successor_fields` maps digest-verified authoring scopes through the
exact compiled edit spans onto the post-write revision; pre-write line numbers
are never unioned with post-write produced line numbers. The produced span is
returned in full via `changed_range`, so its containing lines are observed
evidence. A pure deletion reports the boundary with empty text and mints no
proof. Emission that overflows the 512-byte envelope or is not one contiguous
observed line range is omitted explicitly via `successor_proof_omitted` with a
machine-readable reason; a verified write is never reclassified as
committed-unverified or recovery. Minting reuses the caller's explicit config
binding instead of re-discovering policy.

### Revision binding and strict compilation (F02/F05)

Transactional `{old,new}` edits require the top-level `expect_hash` of the
establishing read and validate missing, mistyped, empty, and stale values;
any explicitly provided hash is validated even for token/proof-only edits
(`mixed_revision` on conflict). `compile_hunk_spans` carries the full
`apply_unified_patch` strictness — accumulated-output new-coordinate proof,
hunk order/overlap/insert/delete/context, and no-newline-at-EOF — so there is
no weaker second compiler. Materialization applies the wider span first at an
identical start, so a zero-width caret composes deterministically
(snapshot-faithful `X\nZ\nB\n`).

### Resolver evidence requirements (F07/F14)

Pure-insertion hunks have no old-side context and require `expect_hash` bound
to the current revision (or exact context lines in the proposal); unbound
proposals fail closed with `patch_resolve_failed`. A committing resolve on a
managed path requires the current revision like the strict patch path. Before
success, the whole re-located diff is re-parsed and strictly applied in its
returned order; per-hunk uniqueness never implies whole-diff applicability.
`resolver_window_bytes` measures UTF-8 line text plus terminators.

### Frozen typed result budget (F10)

The E0 `typed_result_max_bytes` (65,536) is enforced on the full JSON-RPC
response. Typed write paths simulate the publication payload, project the
additive agent view, count the content/structuredContent duplication, and
refuse the write pre-write with `response_too_large`; read/preview results are
rejected by a post-build backstop. Nothing is ever written and then reported
as an unrepresentable response.

### Exact-only quick replace (F11)

Quick replace requires a complete, unique, verbatim match of decoded snapshot
bytes; it never inherits the newline-normalization fallback of the structured
replace path. `new` keeps the approved write-policy handling.

### Continuation tokens (F13)

A typed continuation read mints a selection token for its complete returned
line range, recovering path and config bindings from the continuation token
itself; callers never rebuild continuation parameters. Partial or unreturned
content gains no authority.

### Reference-path ownership boundary (F15)

`scripts/ownership_checks.py` flags, in product wiring, the reference
distribution name, any `reference/python` path literal on executable
(non-comment) lines, and Python imports of the reference `uni_edit` module;
provenance comments are prose, not wiring. `ci.yml` (role-distinct reference
builds) and `package_native.py` (archive exclusion) are the documented
enforcement exemptions. Packaging validates each product's own `--version`
banner. This remains a static wiring check, not a dynamic-execution sandbox.

### Corpus portability

Golden comparison masks path-bound token envelopes: the workspace path inside
decoded token payloads becomes `__WS__`, the host-specific policy fingerprint
becomes `__POLICY__`, and the payload signature becomes `__SIG__`, identically
at record and run time. Token binding validity is covered by core and typed
tests, not by raw golden bytes.

## Consequences

- E0–E7 surfaces compile and pass fmt/clippy/tests on all four supported
  targets, and the frozen call budgets are met over the real typed stdio
  transport (measured by `frozen_typed_call_budgets_are_met_by_the_eight_workflows`).
- Writes whose typed response cannot be represented are refused before any
  bytes change; CLI surfaces remain available for large observations.
- Proof emission degrades explicitly (omission + reason) instead of
  misreporting recovery; scope never exceeds observed-and-returned content.
- The corpus is host-portable; `tests/test_corpus.py` scopes the reference
  oracle to the shared legacy contract while native gates cover product-only
  fields.

## Follow-up verification round (R01-R10)

A second verification pass over the task specification found and closed ten
further gaps plus one clarification:

- R01: a zero-width caret's empty selection carries no line digest, so it
  contributes no observed scope; caret proofs cover only the inserted line
  (regression `r01_caret_insertion_never_unlocks_neighboring_lines`).
- R02: the typed result budget is measured from the actual escaped JSON
  serialization (payload carried twice), resolver commit estimates its
  response-only evidence via extras, and the typed `replace`/`patch` paths
  enforce the budget through budgeted CLI entry points.
- R04: the installed-archive smoke runs a real typed handshake against the
  installed `uni-edit-mcp` (initialize + tools/list); a missing or broken
  installed typed server fails the certification instead of passing silently.
- R05: the CLI agent write view projects `successor_proof_omitted` exactly
  like the typed view (null on proof-bearing success), keeping CLI and typed
  presentations at parity; the E0 baseline was refreshed accordingly.
- R06: the oversized-token coverage is split into a host-independent
  envelope-boundary test and a nested-path invariant test that keeps the
  fixture under the tightest supported PATH_MAX.
- R07: the POSIX-only `replace-preserves-posix-mode` golden was refreshed for
  the additive write fields; it was never re-recordable from a Windows host.
- R08: ownership checks flag dotted submodule imports (`from uni_edit.x`),
  and only exact `target`/`target-<suffix>` build directories are excluded
  from the scan (product dirs like `targets/` stay covered).
- R09: the eight-workflow budget test also asserts every real stdio response
  against the frozen `typed_result_max_bytes`.
- R10: JSON-RPC error responses echo the request id; the typed stdio suite
  asserts id correlation and failure-class separation.
- C01: ADR-0062 now states the resolver window is a radius around the
  proposed position, matching the implementation.
- Conformance test binary resolution interprets a relative `CARGO_TARGET_DIR`
  against workspace ancestors so tests cannot silently fall back to a stale
  locked binary in the default target directory.

## Alternatives considered

- **Fail writes pre-publication when a proof cannot fit.** Rejected: every
  write to a long-path file would be impossible through proof-emitting flows;
  explicit omission keeps the write truthful and actionable.
- **Extend typed result budget instead of enforcing it.** Rejected: the
  contract freezes 65,536 bytes and enlarging it would paper over the drift.
- **Reorder resolver hunks to make relocated diffs applicable.** Rejected by
  ADR-0062: interrelated hunks must fail closed, not be silently permuted.
