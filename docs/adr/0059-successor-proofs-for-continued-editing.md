# ADR-0059: Successor proofs for safe continued editing

## Status

Accepted (2026-09-12)

## Context

After E2, a verified write still forces a mechanical re-read before the next
edit of the same observed span. Agents already hold the exact post-write text
uni-edit just published and verified, but the only reusable proof is a bare
revision hash (or a pre-write `uest1` selection token that becomes stale on
the new revision). The ergonomics roadmap stage E3 requires a stronger,
scoped successor proof so `read -> write -> write` can stay inside observed or
produced content without guessing or weakening optimistic concurrency.

`corpus/typed_contract.json` already names `successor_proof` in the proof
taxonomy and caps it at 512 bytes. ADR-0057 froze `uest1` and left successor
proofs as separate work.

## Decision

### Envelope

Introduce a versioned core envelope `uesp1.<base64url payload>.<base64url
sha256>` with a canonical JSON payload binding at least: format version,
canonical target path, policy fingerprint, the **new** post-write revision,
inclusive 1-based scope line range, digest of the exact scoped post-write
decoded text, and effective encoding / BOM / newline evidence. Maximum proof
size is 512 bytes. Unknown versions, non-canonical envelopes, and oversized
proofs fail closed.

Exact post-write text for the agent lives in an additive write-result
`changed_range` object (`line_start`, `line_end`, `text`), not inside the
512-byte proof blob.

### Emission

On a successful verified replace (typed MCP and CLI `--agent`), after
publication, reload, exact-byte comparison, and profile verification, emit
additive fields:

- `changed_range` — bounded exact post-write span
- `successor_proof` — opaque `uesp1` string for that new revision and scope

Initial scope is the **produced / changed line span** of that write, unioned
with any explicit prior selection span that authored the write when present.
Full-file observation reuse is out of scope for this ADR (roadmap: roll out
narrowly first). Bare `--json` may carry the same additive keys without
renaming existing fields. Plain CLI text output stays unchanged.

### Consumption

Typed `uni_edit_replace` may accept `successor_proof` plus new UTF-8 text as a
third mutually exclusive proof mode beside `selection_token` and
`expect_hash` + `old` / `new`. Validation order: envelope and checksum, path
identity, policy fingerprint, current revision, profile binding, scoped digest,
and **scope containment** of the requested edit. The edit compiles through the
existing strict replace / candidate / publication pipeline.

A bare revision from inspect, an arbitrary hash, or a pre-write selection
token must not substitute for a successor proof. Edits outside the bound scope
fail with an actionable out-of-scope error and do not write. External
modification, policy or config drift, path replacement, replay after a further
write, malformed proofs, and oversized proofs fail closed.

patch / create consumption remain deferred. Full-file observation reuse landed
as ADR-0060 E4.4. Typed apply consumption of successor proofs landed as
ADR-0060 E4.1. E4 transactional multi-edit destination E4.0–E4.4 is landed in
ADR-0060.

## Consequences

- Agents can continue editing inside the returned changed range without a
  mechanical re-read, meeting the E3 `write-then-write` intent for replace.
- `uest1` remains frozen; successor proofs are a separate envelope.
- Absolute-path MCP rules (ADR-0058) still apply to every typed call.
- E4 is specified in ADR-0060 and can reuse formally scoped proofs for
  multi-edit commits.

## Acceptance criteria

- `read -> replace -> replace` succeeds without an intermediate read when both
  writes remain inside the successor scope.
- An edit outside scope requires a new read and returns an actionable error.
- External modification, policy/config drift, path replacement, proof replay,
  and broken proof chains fail closed without writing.
- Proofs stay within 512 bytes; `changed_range` carries exact post-write text.
- A bare revision or inspect hash cannot authorize successor-scoped edits.
- Existing CLI non-agent output remains backward compatible; new fields are
  additive.

## Outcome

Landed on 2026-09-12: core `successor_proof` mints and strictly decodes
`uesp1` envelopes (config-root-relative path binding plus base64url digests so
the 512-byte budget survives Windows verbatim paths), verified replace emits
additive `changed_range` and `successor_proof`, and typed replace consumes
`successor_proof` plus new text for in-scope write-then-write without a middle
read. The fail-closed matrix (tampered/truncated, cross-path, external mutate,
replay, policy drift, oversized) is covered by core unit and typed conformance
tests. Patch/create consumption remain deferred; full-file observation reuse
landed as ADR-0060 E4.4; typed apply consumption landed as ADR-0060 E4.1.

## Amendment (2026-09-13, ADR-0064)

Emitted scopes map digest-verified authoring scopes through the exact compiled
edit spans onto the post-write revision; pre-write line numbers are never
unioned with post-write produced line numbers. Pure deletions report an empty
changed_range and mint no proof. Emission that overflows the envelope or is not
one contiguous observed line range is omitted explicitly via
`successor_proof_omitted` (reason + scope) instead of misclassifying a verified
write as recovery. Minting reuses the caller's explicit config binding.

## Alternatives considered

### Overload `uest1` after write

Rejected. Selection tokens bind a pre-write selection on a specific revision;
widening them silently would break ADR-0057 freeze guarantees and mix
selection authority with post-write continuation.

### Full-file reuse in the first land

Deferred from E3. The roadmap required narrow produced/observed scope first;
full-file observation reuse later landed as ADR-0060 E4.4.

### Emit only on typed MCP

Rejected for the land shape. Sharing the CLI `--agent` projector keeps typed
and agent CLI presentations aligned and avoids a second emission path.
