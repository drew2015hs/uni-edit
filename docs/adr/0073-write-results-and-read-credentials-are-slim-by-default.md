# ADR-0073: Write results and read credentials are slim by default

## Status

Accepted (2026-12-05) - implemented (A87, A88; amended the same day for
A92); amends ADR-0057 (read selection tokens) and ADR-0059 (successor-proof
emission)

## Context

The 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md))
measured two costs that bought nothing:

- A verified write echoed its produced span through `changed_range.text`.
  For a multi-edit candidate the span is the hull from the first to the
  last edit, so typed `uni_edit_apply` with two edits about 300 lines apart
  was refused with `response_too_large` and never written. A single large
  replacement was refused the same way. The pre-write estimate also
  measured the full publication payload (matched old text, file profile)
  instead of the projection a typed response carries.
- Every `uni_edit_read` minted a selection token of about 640 bytes. Across
  230 reads on five hosts none was consumed; tokens were 9.8% of all
  response bytes and doubled in legacy-text mode.

## Decision

### The echo is capped

`changed_range.text` is returned only when the produced span is at most
`MAX_CHANGED_RANGE_ECHO_BYTES` (2048). Above the cap the result carries
`changed_range.line_start` / `line_end` with `text_omitted: true`, and for a
multi-edit candidate `changed_ranges` lists the line range of every edit.
Without echoed text there is no observed evidence for a successor scope, so
the proof is omitted with reason `changed_range_not_echoed`; the returned
`revision` continues the chain through `expect_hash`.

Small edits are unchanged byte for byte: `changed_ranges` appears only when
the echo is omitted.

### The budget estimate measures the typed projection

`typed_result_estimate_bytes` projects the simulated payload through
`agent_write_view` before measuring. The duplication factor stays
conservative; with the echo capped a write response is bounded by the cap,
the proof envelope and the paths.

### Selection tokens are minted on request

`uni_edit_read` returns a `selection_token` only when called with
`mint_token: true`. `insert_before` still mints, because a caret token is
the purpose of that call. The revision returned by every read remains the
default credential.

## Consequences

- Scattered multi-edit `uni_edit_apply` and large replacements are legal
  typed writes with small responses. The two tests that pinned the old
  refusal were rewritten; a new typed test covers both shapes.
- A typical read response shrinks by about 640 bytes.
- Callers that used read tokens must pass `mint_token: true`; token
  validation and consumption are unchanged.
- The pre-write budget guard remains as defense in depth.

## Amendment (2026-12-05, A92)

Deriving these result fields must never fail a write that has already been
published. `locate_replace_spans` assumed one contiguous replacement; a CLI
or legacy-spec `apply` with several edits passed only its last `old`, the
derived offsets could land inside a multi-byte character of the new text,
and the slice panicked after the file was written (exit 101, no response).
The comparison now uses checked slicing and reports the mismatch as drift,
so such a write returns `ok: true` with its revision and no changed range,
as it already did for ASCII text.
