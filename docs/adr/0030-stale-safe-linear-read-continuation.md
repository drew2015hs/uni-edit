# ADR-0030: Continue bounded linear reads with stale-safe opaque tokens

## Status

Accepted (2026-07-24)

## Context

ADR-0025 made agent reads line-aligned and bounded, but a truncated caller still
has to reconstruct the target path, selected range, revision, configuration
choice, and budgets from response metadata. That reconstruction is repetitive,
easy to get wrong, and consumes tool calls and prompt tokens.

ADR-0026 approved a stateless continuation convenience for A39. It must not
weaken path policy, allow stale pages to be joined to new bytes, silently switch
encoding/newline policy, or become an authorization mechanism.

Literal search reads from ADR-0029 are different from linear reads: a successful
search always contains the complete match span, and only optional context on
both sides may be omitted. A single forward range cannot represent that
two-sided remainder without inventing a new ordering and output shape.

## Decision

Add:

```text
uni-edit read --continue TOKEN --agent
uni-edit read --continue TOKEN --json
```

`--continue` takes no `FILE`. It is mutually exclusive with `--config`,
`--lines`, `--find`, `--context`, `--occurrence`, `--max-bytes`, and
`--max-tokens`; the token is the complete continuation state. Plain-text
continuation is rejected. Normal reads keep their existing syntax and output.

Only a full or `--lines` read that returns at least one complete line and still
has a linear suffix receives a token. Exact-fit, untruncated, empty,
out-of-range, and zero-progress oversized-line responses do not. Search-read
context clipping keeps ADR-0029's higher-budget guidance and does not issue a
token in A39.

### Token format

Version one is:

```text
uec1.BASE64URL(CANONICAL_JSON).BASE64URL(SHA256(CANONICAL_JSON))
```

Both Base64URL fields omit padding. Canonical JSON uses UTF-8,
`ensure_ascii=False`, sorted keys, compact separators, and no non-finite
numbers. The exact payload schema is:

```json
{
  "config": null,
  "limits": {"max_bytes": 65536, "max_tokens": 8192},
  "path": "/absolute/resolved/file",
  "policy": "64 lowercase hexadecimal characters",
  "range": [42, 900],
  "revision": "64 lowercase hexadecimal characters"
}
```

`config` is `null` for discovery and the canonical explicit selector otherwise.
`range` is the remaining actual inclusive range, capped at the file's observed
end rather than the caller's possibly larger requested end. At least one limit
is present. Line, limit, and CLI integer values are restricted to
`1..2^63-1`.

The complete token is limited to 16 KiB and the decoded payload to 12 KiB.
Decoding rejects padding, non-ASCII or non-Base64URL characters, unsupported
versions, a bad checksum, non-UTF-8 or non-canonical JSON, duplicate/unknown/
missing keys, bool-as-int values, invalid digests, non-canonical paths, invalid
ranges, and invalid limits. Errors never echo the token.

The checksum detects copying damage and alternate encodings; it is deliberately
not a signature. Tokens are local read conveniences, not secrets, capabilities,
or authorization credentials. They are stateless and replayable while all
bound evidence is unchanged. A future daemon, MCP transport, or cross-trust
protocol must define separate authenticated semantics.

### Bound evidence and validation order

The policy fingerprint is SHA-256 over canonical semantic evidence containing:

- evidence version and canonical target path;
- explicit, discovered, or no-config mode;
- resolved config path and root;
- target path relative to that root when configured; and
- the effective rule's glob, encoding, newline, and managed values.

This detects a newly discovered, removed, moved, or differently effective
configuration without invalidating a token for comments or unrelated rules
that do not change the target's effective policy.

Continuation validates in this order:

1. CLI shape and bounded canonical token decoding.
2. The stored target is still its own canonical resolved path.
3. The original explicit selector is reused, or discovery is rerun; the
   semantic policy fingerprint must match before target bytes are decoded.
4. A stable raw snapshot is read and its complete byte SHA-256 must equal the
   stored revision.
5. Only then is the snapshot decoded with the validated rule and the remaining
   line range rendered under the stored limits.

Policy drift reports `continuation_policy_mismatch`. A missing/non-regular
target or raw revision drift reports `stale_continuation`; a race during the
snapshot keeps `concurrent_modification`. Malformed data reports
`invalid_continuation`, an unsupported prefix reports
`unsupported_continuation_version`, and an over-limit token reports
`continuation_too_large`. A canonical path that now resolves elsewhere reports
`continuation_path_mismatch`.

Every continuing page preserves `next_line` and the existing limit metrics,
adds `continuation`, and uses the placeholder action:

```text
Continue with read --continue CONTINUATION --agent.
```

The token is not duplicated inside `next_action`. The final page omits
`truncated`, `continuation`, and `next_action`. Detailed JSON stores the token
inside `read_limit`; compact agent JSON promotes it to the top level.

## Acceptance criteria

- A multi-page full or focused read advances without gaps, duplicates, or
  exceeding the originally observed range; the final page has no token.
- Limits, raw revision, explicit/discovered configuration semantics, and
  canonical path survive continuation and a working-directory change.
- Raw-byte drift, target deletion/replacement, effective-policy drift, and a
  newly discovered nearer config fail closed before decoding or returning text.
- Malformed, non-canonical, unsupported, oversized, and checksum-invalid tokens
  fail in bounded time without filesystem writes.
- Zero-progress truncation never issues a replay loop; exact-fit and search
  context clipping do not acquire new fields.
- Existing small read shapes and A32 `next_line` metadata remain compatible.
- Shell hooks classify quoted `read --continue` as read-only while still
  rejecting real redirection and command substitution.
- Focused tests, full unit tests, Ruff, strict Mypy, documentation checks,
  release checks, diff checks, and changed-file verification pass.

## Consequences

- The common large-file path becomes one initial read followed by token-only
  calls, reducing repeated arguments and caller state.
- Tokens can be longer than manual ranges. A40 must include the token, all JSON
  escaping and metadata, and the final newline in its exact stdout budget.
- Search context remains deliberately asymmetric: the complete anchor is
  already safe to edit, while obtaining omitted optional context requires an
  explicitly larger read budget.

## Alternatives considered

### Sign or encrypt tokens

Rejected. The local CLI already accepts the represented read inputs, so a
secret adds lifecycle risk without adding authority protection.

### Permit callers to override path, config, range, or budgets

Rejected. Overrides make the token partial state again and weaken its stale-safe
contract. An oversized first line requires a fresh explicit bounded read.

### Continue clipped literal-search context

Deferred. Its two disjoint sides require range queues and a new page-ordering
contract, while ADR-0029 already returns the complete mandatory anchor.

### Store only `next_line`

Rejected. That preserves the reconstruction burden and cannot bind revision,
policy, observed range end, or limits.
