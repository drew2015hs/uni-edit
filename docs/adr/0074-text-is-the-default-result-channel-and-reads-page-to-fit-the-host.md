# ADR-0074: Text is the default result channel and reads page to fit the host

## Status

Accepted (2026-12-05) - implemented (A89); amends ADR-0065 section "Typed
content becomes a one-line summary" and applies the ADR-0031 budget to the
typed result

## Context

The 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md))
found three ways a typed read failed to reach the model:

- **The default channel carried no data on most hosts.** ADR-0065 reduced
  `content[0].text` to a one-line summary on the assumption that hosts
  forward `structuredContent`. Kiro did not (verified 2026-11-30: the model
  saw `ok revision=61cc52ef30f4 ... lines=4` and no text), so every host on
  the audited machine had been switched to `UNI_EDIT_TYPED_LEGACY_TEXT=1`.
  Public reports of two-marker probes from 2026-08 to 2026-10, not
  reproduced here, describe the same split: Cursor and OpenCode forward
  only `content`, Claude Code forwards only `structuredContent` when it is
  present, and Codex forwards both. No single channel reaches every host
  while both are populated, and populating both doubles the response.
- **One host cuts results near 10,000 characters.** Devin showed the model
  the first part of a one-line JSON result and spilled the rest to a file.
  The cut landed mid-value and dropped the truncation metadata that followed
  the lines; 19 of 66 reads were cut and one session ran 13 extra shell
  commands to unpack them. JSON line entries cost 1.8-2.2 times the raw
  text, and `max_bytes: 9500` returned 10,124 characters because the
  resolved path and token were added after budgeting.
- **A read could fail instead of paging.** In full-copy mode a 29-32 KB read
  fit the read budget and then failed the 65,536-byte result budget with
  `response_too_large`.

## Decision

### Three content modes; `text` is the default

`UNI_EDIT_TYPED_CONTENT` selects how results are carried:

| Mode | `content[0].text` | `structuredContent` |
|---|---|---|
| `text` (default) | complete, model-oriented | not sent |
| `json` | complete compact JSON | complete payload |
| `summary` | one-line summary (ADR-0065) | complete payload |

`text` sends one channel, once. A host that reads only `content` receives
everything, and a host that prefers `structuredContent` falls back to
`content` because none is sent. No tool declares an `outputSchema`, so
`structuredContent` is optional under MCP. `UNI_EDIT_TYPED_LEGACY_TEXT=1`
keeps selecting `json`; an explicit `UNI_EDIT_TYPED_CONTENT` wins.

In `text` mode a successful read is one JSON metadata line followed by
`NUMBER|text` lines. The metadata line carries every field of the payload
except the line text, plus `lines` (the shown range), `newline` (the shared
terminator), and `final_newline: false` when the last shown line has no
terminator. Every other result, and every error, is the compact JSON
payload.

The plain rendering is used only when it loses nothing. If a returned line
contains a control character other than TAB, a Unicode line or paragraph
separator, or a BOM, or if terminators differ within the returned range,
the read falls back to the exact JSON payload.

### A read is budgeted by what is returned and pages to fit

The core read limiter accepts an output-shape meter (`ReadArgs.meter`) and a
byte ceiling (`ReadArgs.max_bytes_ceiling`). The CLI leaves both unset and
keeps metering its compact `--agent` line (ADR-0031). The typed surface
meters each candidate through the same function that builds the final
result, so:

- `max_bytes` bounds the serialized tool result, including the resolved
  path, the continuation, and a requested selection token;
- `max_tokens` bounds the model-facing text (`content` text, or the
  structured payload in `summary` mode);
- the byte limit never exceeds the frozen result budget less the JSON-RPC
  wrapper, nor `UNI_EDIT_TYPED_MAX_CONTENT_BYTES` when the host cap is set
  (floor 2048). The ceiling also applies to the limit embedded in a
  continuation token.

A selection larger than the limit returns fewer lines with `truncated` and
a `continuation`. A read no longer returns `response_too_large`.

### Typed presentation of read results

Truncation metadata, `next_action`, and `resolved_path` precede the line
text in every mode. `next_action` for a truncated linear read names
`uni_edit_read` and its arguments instead of CLI flags. `uni_edit_doctor`
reports `result_channel` (`content`, `max_content_bytes`) so a setup check
can confirm the host configuration.

## Consequences

- With no configuration every audited host receives file text. On the
  audit fixture (GBK, CRLF, 1,200 lines) the default returns 375 lines per
  call in 31 KB; with an 8,000-byte host cap it returns about 80 lines per
  page in 16 clean pages, each with its continuation on the first line.
  The same cap in `json` mode yields 29 lines per page, so `text` is the
  mode to use on capped hosts.
- `text` mode is a contract change for programmatic consumers of
  `structuredContent`: they select `json` or `summary`, or parse the first
  line of `content[0].text`, which is always a JSON object. The typed test
  suites pin `summary`; `scripts/native_smoke.py` accepts every mode.
- `max_bytes` on a typed read now counts the whole result. A caller that
  passed a small limit and asked for a selection token gets fewer lines
  than before, or `read_budget_exceeded` when nothing fits.
- Hosts that already set `UNI_EDIT_TYPED_LEGACY_TEXT=1` keep `json` mode
  and gain paging; removing the variable switches them to `text`.
- The 65,536-byte result budget and every token and proof format are
  unchanged.
