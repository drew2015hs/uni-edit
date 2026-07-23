# ADR-0016: Add an explicit compact agent format and make writes self-verifying

## Status

Accepted (2026-07-23)

## Context

The required agent workflow was `inspect -> read -> write -> verify`. A focused
read already loaded the full byte profile and returned a revision, while JSON
writes already had enough information to verify their result. The extra calls
added latency, permission prompts, and model context without strengthening the
normal successful path.

Detailed JSON also repeated data:

- focused reads emitted selected content in both `text` and `lines[].text`;
- writes echoed the matched fragment and a complete profile;
- successful changed-file verification emitted a full profile for every file.

Changing the existing `--json` schema in place would save tokens but break
scripts and tests that depend on its diagnostic fields.

## Decision

Add `--agent` as an explicit, mutually exclusive presentation mode on every
CLI command. It emits compact one-line JSON while detailed `--json` remains
backward compatible.

The normal managed-file workflow is:

1. `read FILE --lines START-END --agent`, or a full agent read only when wider
   context is required;
2. `replace` or `apply --agent` with `expect_hash` set to the returned
   `revision`.

`revision` is the SHA-256 byte revision. Focused agent reads return only:

- `revision`;
- stable material `risks`;
- `lines[]` with exact text and line numbers.

Full agent reads return `text` instead of `lines[]`. They do not duplicate
content. Risk flags identify material properties such as non-UTF-8/ASCII
encoding, BOM, CR/CRLF or mixed newlines, missing trailing newline, ambiguous
encoding, binary-like content, and unmanaged scope.

Every CLI `replace` and `apply` performs post-write verification regardless of
plain, detailed JSON, or agent presentation. A compact write result contains
`ok`, `changed`, the new `revision`, and the match count; issues are included
only when present. Explicit `inspect` and `verify` become diagnostic/audit
commands rather than routine steps.

`verify --changed --agent` returns a summary plus failures only. Successful
per-file profiles remain available through detailed `--json`.

## Consequences

Positive:

- the normal one-file edit uses two agent tool calls;
- read proof, optimistic comparison, candidate preflight, and post-write
  verification remain intact;
- selected text is emitted once;
- the focused read plus one-line write regression fixture stays below 1,000
  output bytes;
- existing detailed JSON consumers keep their schema.

Costs and limits:

- there are now two structured presentation modes;
- callers must distinguish `revision` in agent output from `sha256` in
  detailed JSON;
- risk flags are concise indicators, not a replacement for `inspect --json`
  when full evidence is needed;
- staging fragment files can still add tool calls, so stdin apply or safely
  quoted short replacements are preferred.

## Rejected alternatives

### Replace detailed `--json` with the compact schema

Rejected because it would silently break existing automation and remove useful
diagnostic evidence.

### Keep explicit inspect and verify in every workflow

Rejected because the focused read already returns the current byte revision
and every write now verifies independently of presentation.

### Skip verification in plain output mode

Rejected because safety behavior must not depend on how results are rendered.

### Make compact output the implicit default

Rejected for this stage because explicit `--agent` is easier to discover,
test, and roll out without changing human-oriented output.

## References

- Audit findings A14, A17, and A18
- ADR-0009
- ADR-0014
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `skills/using-uni-edit/SKILL.md`
