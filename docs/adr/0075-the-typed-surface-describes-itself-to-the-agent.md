# ADR-0075: The typed surface describes itself to the agent

## Status

Accepted (2026-12-05) - implemented (A90, A91); builds on ADR-0065 (typed
`next_action` wording) and ADR-0066 (array `items` in tool schemas)

## Context

The 2026-12-04 field audit
([findings](../findings/2026-12-04-field-session-audit-devin-kiro.md))
found that agents could not learn the typed surface from the surface itself:

- **The listing was cut before the tool that mattered.** One host shows
  about the first 9,700 characters of the pretty-printed `tools/list`. The
  listing was 14,537 characters and `uni_edit_batch`, which the workflow
  guidance told agents to prefer, came last. The same host returned only a
  pointer for the 22 KB skill, so the agent had neither.
- **The text was written for maintainers.** Descriptions carried work-item
  labels (`E4.3`, `E7.1`, `ADR-0058`, `uect1`), one path sentence appeared
  23 times, and `lines`, `find`, `old`, `new`, `diff`, `occurrence` had no
  description. `steps` and `edits` items were bare objects: one agent wrote
  `patch` for `diff`, another `old_string` for `old`.
- **Errors named no next step.** `successor_proof_*`, `response_too_large`,
  `decode_failed` and `encode_failed` fell through to "no automatic recovery
  applies". Unknown-field errors did not say which fields exist.

## Decision

### Server instructions carry the workflow

`initialize` returns `instructions`: one paragraph (691 bytes, capped at
1,000 by test) stating what the server is for, that paths are absolute, and
the read, write, create, batch and continuation workflow. Hosts that surface
server instructions show it in every session, with no skill and no listing.

### The listing is ordered and written for the reader

- Order: `uni_edit_read`, `uni_edit_replace`, `uni_edit_patch`,
  `uni_edit_apply`, `uni_edit_batch`, `uni_edit_create`, then preview,
  resolve, diff, verify, explain, doctor. A test pins the six edit-path
  tools within the first 9,000 characters of the pretty-printed listing.
- Internal labels are removed; a test rejects them.
- Every parameter of the edit-path tools is explained by its own
  description or named in the tool description (tested). `file` says
  "Absolute path" once per tool instead of a repeated sentence.
- `steps` spells out each step shape, field names included, in its
  description; `edits` declares `old`, `new`, `occurrence` in `items`. A
  nested schema per verb was rejected: in a pretty-printed listing every
  nested property costs three lines, and the edit path would not fit.
- The `uni_edit_read` description states the output format of the active
  content mode (ADR-0074).

The listing is 13,125 characters pretty-printed (was 14,537) and 7,797 bytes
on the wire (was 9,448); the six edit-path tools end at 8,893.

### Errors say what to do and what is accepted

Typed `next_action` gains wording for the successor-proof, selection-token
and candidate-token failures (read again, continue with `expect_hash`),
`response_too_large`, `decode_failed`, `encoding_detection_failed`,
`encode_failed`, `unsupported_encoding` and `file_not_found`. CLI wording is
unchanged; it is frozen by the golden corpus.

Unknown arguments, unknown batch step fields and unknown apply edit fields
list the accepted names. A batch step that is not exactly one verb key
shows the expected shape and the keys that were found.

`successor_proof::locate_old_inside_scope` and the
`successor_proof_out_of_scope` code are removed: ADR-0072 left the batch as
their only caller and it no longer uses them.

## Consequences

- An agent on a host that cuts the listing still sees every tool of the
  edit path, and on a host that surfaces instructions it has the workflow
  before its first call.
- Tool descriptions are part of the tested contract: adding a parameter to
  an edit-path tool without explaining it fails the suite.
- Hosts that cache tool schemas need one server restart to pick up the new
  listing (the ADR-0066 lesson).
