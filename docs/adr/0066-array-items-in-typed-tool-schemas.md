# ADR-0066: Array-typed tool parameters must declare items

## Status

Accepted (2026-09-23)

## Context

Field incident (2026-09-18..19, VS Code 1.104 with Copilot Chat): enabling
the uni-edit stdio server in the VS Code user `mcp.json` broke every chat
request before any tool was invoked. The per-server log showed a healthy
server (`Discovered 11 tools`), and a later `Process exited with code 1`
line was only the window close killing the process, so the visible evidence
pointed away from the real fault. The actual error surfaced in the Copilot
Chat extension log about a second after startup:

    Error: tool parameters array type must have items

`uni_edit_apply` and `uni_edit_preview` declared their `edits` parameter as
`{"type": "array"}` with no `items`. JSON Schema leaves `items` optional,
and ZCode accepted the listing, but VS Code compiles tool input schemas
strictly; one invalid array aborts the whole tools/list conversion, which
makes every request fail while the server itself stays green. Dogfooding
through a lenient host cannot catch this class of defect, and the user
impact is total (checking the server checkbox disables chat entirely) for a
defect that no server-side log names.

## Decision

- Every array-typed parameter in `tools/list` schemas must declare `items`.
  The two `edits` parameters now declare `"items": {"type": "object"}`.
- `items` stays a loose object on purpose: edit entries are heterogeneous
  E4-E7.1 shapes (selection_token+text, candidate_token+text,
  successor_proof+text, patch, old+new[,occurrence]) that the CLI compiler
  validates fail-closed at runtime. Enumerating the shapes in JSON Schema
  would duplicate that validation and drift from it.
- The conformance suite grows `tools_list_array_schemas_declare_items`,
  which walks every published inputSchema recursively (nested properties
  and items included) and fails on any array without `items`, so future
  array parameters cannot reintroduce the outage.
- Schema-only change: no runtime behavior, framing, or budget changes. The
  frozen typed result budgets cover call responses, not the tools/list
  listing, so no corpus baseline moved.

## Alternatives considered

- **Enumerate edit shapes as `anyOf` under `items`.** Rejected: duplicates
  the fail-closed CLI validation, invites schema/implementation drift, and
  strict hosts differ in union support; a loose object is valid everywhere.
- **Change `edits` to an object shape.** Rejected: it is semantically a
  list of edits; the defect was the missing `items`, not the array.
- **Surface the failure more clearly from the server.** Rejected: the host
  aborts during tool-list conversion; the server never sees a request, so
  only schema validity can prevent the outage.

## Verification

- `cargo test -p uni-edit-typed` passes, including the new guard.
- The rebuilt release binary was reinstalled to the user-level bin
  directory; a live handshake plus `tools/list` shows `items` on both
  `edits` parameters, and the full listing passes an independent strict
  lint (types, required-vs-properties, property-name pattern, description
  lengths, unknown keywords).
