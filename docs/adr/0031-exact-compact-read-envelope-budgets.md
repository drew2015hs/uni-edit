# ADR-0031: Enforce agent read budgets on the exact compact stdout envelope

## Status

Accepted (2026-07-24)

Amended by ADR-0035 (2026-07-25): the token heuristic is now
`max(1, ceil((3 * UTF-8 bytes - code points) / 8))`; envelope semantics are unchanged.

## Context

ADR-0025 bounded decoded read content, and ADR-0030 added continuation tokens.
The advertised `--agent` limits still excluded JSON keys, line-number objects,
escaping, risk and encoding evidence, continuation metadata, the token itself,
and stdout's final newline. Consequently a successful compact response could be
substantially larger than its stated byte or token budget.

A40 must make the limit truthful without changing plain output, the detailed
JSON compatibility contract, small compact schemas, the deterministic token
heuristic, or complete-line anchor safety.

## Decision

For `read --agent`, `--max-bytes` and `--max-tokens` apply to the exact final
compact stdout envelope:

```text
UTF-8(json.dumps(agent_payload,
                 ensure_ascii=False,
                 separators=(",", ":"),
                 allow_nan=False)) + LF
```

One renderer is used both to measure and to write output. Compact stdout is
written as canonical UTF-8 bytes with exactly one `0x0A`, bypassing platform
text newline conversion. The stable token heuristic remains:

```text
max(Unicode code-point count, ceil(UTF-8 byte count / 4))
```

It is a deterministic context guard, not a model tokenizer or billing value.
Error JSON on stderr is outside the successful-stdout promise.

Plain reads and library calls without an envelope meter remain unchanged.
Detailed `--json --max-*` keeps ADR-0025's decoded-content semantics for
compatibility. Existing `returned` and `total` fields also remain content
metrics; only the meaning of agent limits and `limited_by` changes to final
stdout.

Because those two modes assign different meanings to the same numeric limits,
continuation tokens are upgraded from `uec1` to `uec2` and bind
`budget_scope` as either `content` or `compact`. `read --continue` must use the
same output mode that created the token; a mismatch fails with
`continuation_scope_mismatch` before any file read. Old `uec1` tokens are
reported as an unsupported continuation version instead of being
reinterpreted.

### Core/CLI boundary

Core read functions accept an optional pure result meter:

```text
meter(detailed_read_payload) -> (final_stdout_bytes, final_stdout_tokens)
```

The CLI meter converts the detailed candidate through the existing compact
agent projection and the same renderer used for output. Core therefore remains
presentation-independent while retaining authority over line selection,
`next_line`, search windows, and ADR-0030 token construction. Every candidate
rebuilds its continuation token from the candidate's actual next line; the CLI
never trims text after token creation.

### Linear selection

The complete untruncated candidate is measured independently first. This is
necessary because its schema omits truncation metadata and can be smaller than
the final truncated candidate.

If it does not fit:

1. the existing decoded-content limiter supplies a safe upper bound;
2. complete-line truncated candidates with one or more returned lines use a
   binary search for the largest fitting prefix;
3. the zero-line candidate is measured separately because it has no
   continuation token and uses different guidance.

The untruncated, positive truncated, and zero-line shapes are not treated as one
monotonic sequence. A first read may return a fitting zero-line response without
a token. A continuation that cannot fit any positive complete line fails with
`read_budget_exceeded` so replaying the same token cannot loop. If even the
zero-line compact envelope cannot fit, the first read also fails explicitly.

### Literal search

The complete requested search context is measured first. When it does not fit,
the complete matched logical-line span plus all search metadata is mandatory.
If that candidate does not fit, `read_budget_exceeded` reports both content and
final-output requirements. Otherwise optional context is added in ADR-0029's
deterministic near-before/near-after order only while each complete candidate
fits. Search never returns a partial match and still does not issue a linear
continuation token.

## Acceptance criteria

- Measured bytes equal captured stdout bytes exactly, including UTF-8,
  JSON escaping, metadata, continuation tokens, and one final LF.
- Exact byte/token fits succeed; reducing either active limit by one truncates
  at a complete-line boundary or fails explicitly.
- Every successful compact full, focused, continuation, and search read is
  within both active final-output limits.
- A returned linear prefix is maximal: adding its next complete line would
  violate at least one limit.
- Multi-page continuation has no gaps or duplicates and every token starts at
  the envelope-selected next line; the final page has no truncation fields.
- `uec2` tokens bind the budget scope; agent/JSON cross-mode continuation and
  old `uec1` tokens fail closed.
- Fixed-envelope and mandatory-search-span failures are explicit and never
  write the target.
- Quotes, backslashes, control characters, CR/LF, non-ASCII text, risk flags,
  line numbers, and long target/config paths are covered.
- Small untruncated agent response keys and deterministic bytes remain
  unchanged. Detailed JSON content-budget tests remain unchanged.
- Full tests, Ruff, strict Mypy, documentation/release checks, diff checks, and
  changed-file byte verification pass.

## Consequences

- Default 64 KiB / 8192 agent limits now describe what a caller actually
  receives, so prompt-size planning is reliable.
- The continuation token and safety metadata consume part of the budget. Very
  small limits can fit no useful line and now fail or return an explicit
  no-progress page instead of silently exceeding the contract.
- A40 intentionally invalidates pre-A40 `uec1` continuation tokens. Callers
  start one fresh read to obtain a scope-bound `uec2` token.
- Candidate serialization adds bounded CPU cost. Linear reads first use the
  content upper bound and then binary search; search context is capped at 50
  lines per side, so exact measurement remains bounded.
- Default limit values are not changed in A40. Tuning them requires separate
  measured product evidence.

## Alternatives considered

### Subtract a fixed metadata allowance

Rejected. Escaping, paths, risks, line numbers, and continuation tokens are
variable; a constant reserve cannot prove the final envelope.

### Trim the compact result in the CLI

Rejected. It would make `next_line`, metrics, search windows, and continuation
tokens describe a different prefix than the bytes actually emitted.

### Apply final-envelope semantics to detailed JSON

Rejected for A40. It would change an existing diagnostic/library compatibility
surface and its substantially larger profile payload.

### Permit agent/JSON continuation mode switching

Rejected. A JSON-origin token can omit agent defaults or carry much larger
content limits; interpreting it as compact-envelope state could bypass the
64 KiB / 8192 agent contract. The reverse direction silently changes the
meaning of the same numeric values.

### Use a model tokenizer

Rejected. Model-specific dependencies would make limits unstable and would
misrepresent billing accuracy. The project heuristic stays explicit and
deterministic.
