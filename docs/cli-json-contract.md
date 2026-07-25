# uni-edit CLI JSON contract

<!-- docs-status: archived -->

Contract version: 1 (2026-07-25). This document freezes the cross-language
CLI surface that ADR-0034 Stage B fixtures record and every core
implementation must honor. The golden corpus under `corpus/` is the
byte-exact authority; this page is the human-readable index.

## Invocation surface

- One executable, subcommand-style argv; no environment variables required.
- `--agent` emits exactly one compact JSON line on the success stream
  (stdout) or the error stream (stderr), UTF-8, `ensure_ascii=false`,
  separators `,`/`:`, one trailing LF.
- `--json` emits indented detailed JSON for humans and diagnostics.
- Exit code 0 for success, 1 for structured errors, 2 for usage errors.

## Success envelopes (compact)

- `read --lines`: `revision`, `risks`, `lines[{number,text}]`.
- `read` (full): `revision`, `risks`, `text`, plus when limited:
  `truncated`, `returned`, `total`, `limited_by`, `limits`, `next_line`,
  `continuation`, `next_action` (ADR-0030/0031).
- `read --find`: adds `matches`, `selected{occurrence,line,column,
  end_line,end_column}`, `context{requested,before,after}` (ADR-0029).
- `replace` / `patch` / `apply`: `ok`, `changed`, `revision`, and
  `matches` (replace/apply) or `hunks` (patch).
- `create`: `ok`, `created`, `revision`, `encoding`, `bom`, `newline`.

## Error envelope

Structured errors set `ok:false`, an `error` code, `message`, and an
actionable `next_action`; selected codes attach evidence such as
`revision`, `matches`, `locations`, `required`, or `limited_by`. Error
codes are part of the contract; the corpus records at least:
`hash_mismatch`, `hash_required`, `ambiguous_match`, `target_not_found`,
`patch_context_mismatch`, `read_budget_exceeded`, `parent_not_found`,
`path_exists`, `ambiguous_encoding`, `file_not_found`.

## Determinism boundaries

- `revision` is the SHA-256 of the raw file bytes; fixtures chain it via
  `{stepN.revision}` instead of hardcoding.
- `continuation` tokens are opaque and machine-dependent in length only;
  fixtures match them with `__ANY__` and replay them via `{stepN.continuation}`.
- Absolute workspace paths are masked as `__WS__` in fixtures.
- The token estimate is the deterministic ADR-0035 blend; its numbers are
  contract values, not model tokenizer output.

## Change policy

Any change to field names, error codes, exit codes, or numeric semantics
requires regenerating the corpus (`python3 corpus/generate.py --cli
./uni-edit`), reviewing the diff case by case, and recording the decision
in an ADR. A silent contract change that the corpus catches is a release
blocker (ADR-0034).
