# ADR-0029: Locate literal anchors with bounded revision-bearing reads

## Status

Accepted (2026-07-24)

Amended by ADR-0035 (2026-07-25): the default `--context` is now four
complete lines per side.

## Context

The normal existing-file workflow is intentionally two calls: read the smallest
view that proves the edit, then bind one verified write to that read's full-file
revision. When an agent knew only a keyword, however, the first half was
actually two separate operations:

1. run `rg -n` against repository bytes;
2. translate its result into a line range; and
3. call `read --lines` to obtain encoding-aware text, exact terminators, and the
   revision.

This was inconvenient and semantically weaker than the rest of the workflow.
External search can observe a different snapshot, does not share `uni-edit`'s
decoded view, and encourages agents to copy display text instead of exact
anchor lines. Reading the whole file only to avoid that translation wastes
tokens.

The search response must remain bounded. A repeated literal must not create an
unbounded list of positions, and a content budget must never consume preceding
context while silently omitting the actual matched line.

## Decision

Extend the existing read surface:

```text
uni-edit read FILE --find LITERAL [--context N] [--occurrence N] --agent
```

`--find` and `--lines` are mutually exclusive. `--context` and `--occurrence`
are valid only with `--find`.

### Literal and occurrence semantics

Search is exact, case-sensitive literal matching over the decoded text view. It
does not interpret regular expressions or backslash escapes and does not apply
case folding, Unicode normalization, whitespace normalization, fuzzy matching,
or newline normalization.

The literal must be non-empty, contain no NUL, and encode to at most 16 KiB of
UTF-8, inclusive. The exact 16 KiB boundary is valid; one byte more is rejected.
This first release intentionally accepts the literal only through `argv`. It
does not provide `--find-file` or stdin literal input: either would introduce a
second transport, encoding, and lifetime contract for anchors already bounded
to 16 KiB and would add another transfer to the common two-call workflow.

A literal beginning with `-` must use attached argument syntax such as
`--find=-literal`; the separated form is parsed as another CLI option.

Occurrences are counted from left to right, starting at one, using
non-overlapping substring matches. This deliberately matches the existing
`replace --occurrence` contract: searching `aaa` for `aa` produces one match,
not two. A later write can therefore reuse the same occurrence number without a
semantic conversion.

The outcomes are deterministic:

- zero matches fail with `target_not_found`;
- one match succeeds when no occurrence is supplied;
- multiple matches without an occurrence fail with `ambiguous_match`;
- a valid explicit occurrence selects that match; and
- an invalid occurrence fails with `occurrence_out_of_range`.

No path writes occur on any read outcome.

### Revision and bounded diagnostics

Every successful search-read returns the SHA-256 revision of the complete raw
file bytes, not a hash of the decoded context window. Once the file has been
loaded successfully, expected search errors also carry that revision and the
total non-overlapping match count.

Multiple-match diagnostics return at most the first eight start locations.
They set `locations_truncated` when more exist. The implementation uses
`str.count` plus bounded position scans rather than retaining every match, so a
highly repetitive file cannot make response memory proportional to the match
count.

Locations use 1-based logical line and Unicode code-point columns. A selected
match includes its start and inclusive end line/column plus its occurrence.
The literal itself is not echoed in compact output.

### Logical lines and context

Read and patch now share one logical-line splitter that recognizes only CRLF,
LF, and CR. Unicode separators such as U+2028, NEL, vertical tab, and form feed
remain ordinary content. This prevents search-read line coordinates from
disagreeing with zero-fuzz patch coordinates.

`--context` requests the same number of complete logical lines before and after
the complete match span. It defaults to two and accepts values from zero
through fifty. File boundaries naturally reduce the returned sides.

Line text retains its exact decoded terminator, including mixed CRLF/LF/CR and
the absence of a final newline. A literal may cross logical lines; if it ends in
a terminator, its inclusive end location remains on the terminated line rather
than inventing a following line.

### Budget behavior

A38 continues to use ADR-0025's decoded-content byte and deterministic token
heuristics. A40, not this decision, will account for the final serialized JSON
envelope, escaping, metadata, and trailing stdout newline.

The complete logical-line span touched by the selected match is mandatory. If
that span alone exceeds either limit, the read fails with
`read_budget_exceeded`, the revision, selected location, required content
metrics, active limits, and the limits that were exceeded. It never reports a
successful result with a partial or missing anchor.

When the mandatory span fits but all requested context does not, context is
added outward from the match, checking the nearer preceding line before the
equally distant following line. A side stops growing after its next complete
line cannot fit. The response remains successful because the complete match is
present, sets `truncated`, reports requested and returned windows and metrics,
and explains that higher limits are needed only if omitted optional context is
material.

The successful path locates the selected character span, then scans logical-line
boundaries without first splitting the decoded file into an all-lines list. It
retains only span metadata and bounded metrics for the mandatory span plus
optional context, and materializes decoded line strings only after budget
selection. Auxiliary line memory therefore scales with the selected span and
context cap, not the file's total logical-line count.

### Output and hook behavior

Compact success adds `matches`, `selected`, `context`, and one `lines` array to
the existing `revision` and `risks`. It does not duplicate selected content in
`text`. Plain output uses the existing numbered-line renderer; detailed JSON
keeps the full profile plus `text` and `lines`.

Expected compact errors are one-line JSON on stderr with no traceback. Search
errors loaded from a real file retain the revision so diagnostics are tied to a
specific snapshot.

Hooks classify every `read --find` form as read-only. Shell safety checks now
detect output redirection in the original quote-aware command rather than by
searching quote-stripped token contents. Literals such as `'a > b; c | d'` and
even `'>'` remain data, while an actual unquoted redirect or active command
substitution still fails closed.

## Acceptance criteria

- one `read --find --agent` locates a unique unknown anchor and returns enough
  exact context plus the full-file revision for the verified write;
- a representative large-file search-read followed by hunk-only patch remains
  two calls, needs no fragment/spec file, and keeps combined compact output
  below 700 bytes;
- on successful search in a large many-line file, retained line structures are
  bounded by the complete mandatory span and requested context cap; test
  instrumentation proves no whole-file line split occurs before budget checks;
- zero, unique, repeated, selected, and out-of-range cases have stable exit
  codes, bounded structured payloads, no traceback, and no file mutation;
- exact matching covers regex/shell metacharacters, composed/decomposed Unicode,
  case differences, multiline literals, terminator-ending literals, and the
  documented non-overlap rule;
- a leading-dash literal succeeds via `--find=-literal`, while help and examples
  never recommend the separated form;
- a literal whose UTF-8 encoding is exactly 16 KiB is accepted; one byte over,
  empty, and NUL literals fail as `invalid_arguments`;
- start/end coordinates and returned lines are correct at BOF, EOF, without a
  final newline, and across CRLF, LF, CR, mixed, and Unicode-separator content;
- UTF-8, decoded GBK, and UTF-16 LE/BE BOM read paths retain raw-byte
  revisions and exact decoded terminators;
- byte and deterministic token budgets are exercised independently at exact-fit
  and one-unit-over boundaries; optional context is clipped only at complete-line
  boundaries, the full match span is always present on success, and an oversized
  mandatory span fails with the limits and required metrics;
- invalid context/occurrence values, `--find` with `--lines`, and search-only
  options without `--find` fail as `invalid_arguments`;
- existing full and `--lines` read schemas and all zero-fuzz patch behavior
  remain compatible; and
- hook tests prove quoted metacharacters are data, real redirect/substitution
  syntax is rejected, and search-read does not trigger changed-file verify.

## Consequences

- The common unknown-anchor workflow returns to the intended two calls without
  weakening revision or encoding guarantees.
- Agents can copy exact line text and patch coordinates from one authoritative
  decoded snapshot.
- Repeated anchors remain explicit rather than silently selecting the first.
- Compact output grows only by bounded search metadata and requested context.
- A39 can add revision- and policy-bound continuation without inheriting an
  ad-hoc search token.
- A40 must still enforce budgets on the final serialized compact envelope.

## Alternatives considered

### Add a separate `search` command

Rejected. It would duplicate read's path policy, decoding, risk, revision, line,
and budget semantics.

### Keep `rg -n` as the recommended path

Rejected. It adds a call and line translation and does not prove that search
and focused read observed the same decoded revision.

### Return only matching line numbers

Rejected. The caller would still need a second read before the write.

### Return every matching window

Rejected. Output and memory would be controlled by file repetition rather than
an explicit bound.

### Automatically select the first match

Rejected. Convenience cannot override deterministic target selection.

### Add regex, fuzzy, or case-insensitive search

Rejected for this stage. Their proof cannot be reused directly as an exact
write anchor, and each substantially expands matching and escaping semantics.

## References

- ADR-0009
- ADR-0014
- ADR-0025
- ADR-0026
- ADR-0028
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `docs/implementation-plan.md`
