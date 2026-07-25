# ADR-0035: ASCII-aware token estimate and wider default find context

## Status

Accepted (2026-07-25)

## Context

ADR-0034 Stage A requires fixing the confirmed ergonomic findings of the
2026-07-25 usability review before the fixture corpus freezes behavior.

Finding G1: the ADR-0025/0031 token heuristic
`max(code points, ceil(UTF-8 bytes / 4))` charges ASCII text one token per
character, roughly four times a realistic tokenizer. Because the default
agent budget is 8,192 tokens against 64 KiB, the token limit always bound
first and each page carried about 7 KB; a 184 KB ASCII file needed 33
continuation calls. The byte budget was effectively unreachable.

Finding G3: `read --find` returned two context lines per side by default,
which was frequently too little to confirm a match, forcing a second read.

Two call sites in the linear read selector also inlined the old formula
instead of calling the shared estimator, so any heuristic change risked
silent divergence.

## Decision

Replace the token heuristic with the deterministic blend

```text
max(1, ceil((3 * UTF-8_byte_count - code_point_count) / 8))
```

for non-empty text, and 0 for empty text. For pure ASCII this equals
approximately bytes/4; for three-byte scripts such as CJK it stays
approximately one token per code point, matching the previous behavior
where the old heuristic was already realistic. The estimate still depends
only on the existing (bytes, code points) pair, so ADR-0031 envelope
metering, continuation tokens, and detailed-JSON compatibility semantics
are unchanged. The inlined copies of the formula are replaced by calls to
the single shared estimator.

Raise `DEFAULT_FIND_CONTEXT_LINES` from two to four. The limit of fifty and
all clipping rules are unchanged.

ADR-0025, ADR-0029, and ADR-0031 record these amendments in place.

## Acceptance criteria

- A 184 KB ASCII file completes a full linear agent read in single-digit
  continuation calls under default budgets (observed: 8, previously 33).
- CJK-heavy compact reads keep page sizes within the same order as before.
- The formula appears exactly once in the implementation.
- `read --find` without `--context` returns four lines per side, bounded by
  file edges and budgets.
- The full unittest suite passes with updated expected metrics.

## Consequences

- Default ASCII page size grows to roughly 32 KB of compact stdout; the
  64 KiB byte ceiling becomes reachable and meaningful again.
- Wider default context slightly increases focused-read output; explicit
  `--context 0`..`50` remains available in both directions.
- Frozen Stage B fixtures will capture the corrected values instead of
  porting the old bias into the Rust core.

## Alternatives considered

### Raise the default token budget instead of fixing the estimator

Rejected. It would keep charging ASCII four times its cost and desynchronize
the byte and token budgets further.

### Count ASCII and non-ASCII characters separately

Rejected. It adds a third input to every metering call site and continuation
token for accuracy the blend already provides.

### Model-specific tokenizer

Rejected again as in ADR-0025: the guard must stay deterministic and
dependency-free.

## References

- ADR-0025
- ADR-0029
- ADR-0031
- ADR-0034
- `docs/findings/2026-07-25-usability-review.md`
