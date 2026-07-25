# ADR-0025: Bound agent reads with line-aligned continuation metadata

## Status

Accepted (2026-07-24)

Amended by ADR-0035 (2026-07-25): the token heuristic is now
`max(1, ceil((3 * UTF-8 bytes - code points) / 8))`.

## Context

Audit item A32 found that a full `read --agent` could put an arbitrarily large
file into an agent context. Focused reads were already recommended, but the CLI
had no enforcement when an agent requested the whole file or selected an
unexpectedly large range.

A hard file-size rejection would withhold useful context and force callers to
guess ranges. Cutting at a byte offset could return half a logical line, which
is unsafe because agent workflows copy exact returned lines into replacement
anchors. Making every read bounded would also break library, plain-output, and
detailed-JSON consumers that depend on the existing full-text behavior.

Model tokenizers differ and are not available as a stable, dependency-free
library primitive. The tool therefore needs a deterministic context-size
signal, not a claim of exact model billing.

## Decision

Add optional `max_bytes` and `max_tokens` parameters to `read_file`. Both
default to `None`, preserving existing library behavior. Plain CLI reads and
detailed JSON also remain unbounded unless a caller explicitly supplies a
limit.

Apply default limits only to `read --agent`:

- 64 KiB of returned UTF-8 content;
- 8192 estimated content tokens.

Expose `--max-bytes` and `--max-tokens` as positive integer overrides.
Explicit limits require `--agent` or `--json`; plain output rejects them rather
than silently displaying incomplete text.

Estimate tokens as
`max(character_count, ceil(UTF-8_byte_count / 4))`. This heuristic is stable
across platforms and requires no model dependency. It is explicitly not an
exact tokenizer count. Byte and token measurements cover returned UTF-8
content, not JSON escaping or protocol metadata.

Select complete lines in order until adding the next line would exceed either
budget. Never return a partial line. If the first selected line exceeds a
budget, return no content for that line and explain which limit the caller must
deliberately raise.

Only a truncated result gains limit metadata:

- `returned` and `total` byte, estimated-token, and line counts;
- `limits` and `limited_by`;
- `next_line`;
- `next_action` with a focused continuation range or oversized-line advice.

The `revision` always identifies the complete source file. Small agent reads
keep their existing compact shape and pay no additional token cost.

## Consequences

- Accidental full agent reads no longer flood context without an explicit
  override.
- Every returned focused line remains safe to copy as an exact anchor.
- Agents can continue deterministically from `next_line` without rereading
  already returned content.
- Detailed JSON consumers can opt into the same mechanism while existing
  defaults remain compatible.
- The token value is a budgeting heuristic and must not be presented as model
  usage or billing data.

## Alternatives considered

### Reject files above a fixed size

Rejected. The caller usually needs some context, and a bounded prefix plus a
focused continuation is more useful than a hard failure.

### Cut at the exact byte or character boundary

Rejected. Partial lines are poor human output and unsafe replacement anchors.

### Use a model-specific tokenizer

Rejected. It would add dependencies, couple the CLI to a changing model family,
and still fail to represent every consuming agent.

### Bound every presentation mode by default

Rejected for compatibility. Agent output is the context-sensitive surface;
library, plain, and detailed diagnostic behavior remains unchanged unless a
limit is requested.

## References

- Audit finding A32
- ADR-0016
- ADR-0018
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `tests/test_cli.py`
- `tests/test_cli_entry.py`
