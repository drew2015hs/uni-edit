# ADR-0019: Separate newline intent and provide bounded semantic review

## Status

Accepted (2026-07-23)

## Context

Stage 1 made writes fail safely and S2.1-S2.3 made the normal edit path compact
and explainable. Three related product gaps remained:

- `newline = "lf"` or `"crlf"` required a compliant candidate, but users could
  reasonably read it as permission to migrate a mixed or differently styled
  file during a local edit;
- legacy-encoded changes were difficult to review because raw `git diff` could
  mis-decode bytes, while no structured edit preview exercised the real
  candidate checks without writing;
- the consumer template used `managed = true`, making ordinary UTF-8 files pay
  the legacy workflow cost before a repository owner had identified risk.

Review features can also recreate the token problem Stage 2 is intended to
solve if they emit an unbounded file or diff on every edit. They must remain
explicit diagnostics and must share the write path's semantics.

## Decision

### Newline policy has three explicit modes

Configuration accepts:

- `preserve`: normalize only inserted/replaced fragments to the current
  dominant style and leave untouched text unchanged;
- `require-lf`, `require-crlf`, or `require-cr`: require the complete existing
  file and candidate to use the target style, but never migrate untouched text;
- `migrate-lf`, `migrate-crlf`, or `migrate-cr`: normalize the complete
  candidate to the target style before candidate validation.

The historical values `lf`, `crlf`, and `cr` remain compatible aliases for
`require-lf`, `require-crlf`, and `require-cr`. They do not authorize a
whole-file migration. `fix-*` is accepted as an input alias for `migrate-*`,
while diagnostics expose the canonical `migrate-*` name.

A noncompliant file under `require-*` fails verification and a local write.
Under `migrate-*`, verification reports a pending migration until a successful
write produces a compliant candidate. Migration uses the same preflight,
revision comparison, atomic replacement, and post-write verification as every
other write.

### Structured preview reuses the real candidate path

`uni-edit preview SPEC` and `uni-edit apply SPEC --dry-run`:

- apply the strict versioned spec schema and sequential edit semantics;
- require the current read revision for managed paths;
- resolve file-backed and stdin paths exactly as `apply` does;
- apply encoding, BOM, newline, text-safety, and round-trip candidate checks;
- return the candidate revision, profile changes, and decoded unified diff;
- stop before filesystem replacement and leave destination bytes unchanged.

Preview is recommended for broad edits, explicit newline migration, and
user-requested evidence. It is not inserted into the normal two-call edit path.
Hook command classification recognizes `preview`, `diff`, and the S2.3
diagnostics as read-only operations; `apply --dry-run` also skips redundant
post-write verification because it cannot change the worktree.

### Git diff is decoded, semantic, and bounded

`uni-edit diff FILE` compares the checkout-filtered HEAD baseline (or index
where applicable) with the current file after decoding both through the
effective policy. It rejects ambiguous or binary/control-like text rather than
guessing.

For display, both decoded texts are canonicalized to LF before unified diff
generation. Encoding, BOM, newline profile, dominant newline, trailing
newline, and text classification are reported separately as profile changes.
This avoids invisible CR characters and keeps a newline-only change observable
without presenting it as changed source text.

Preview and diff output at most 120 unified-diff lines by default. Results
include total/shown counts and `truncated`; callers may deliberately raise
`--max-diff-lines`.

### New repositories start narrow

The consumer template uses:

```toml
[defaults]
encoding = "utf-8"
newline = "preserve"
managed = false
```

Repositories opt in exact proposal rules or explicitly reviewed risky globs.
Wide `defaults.managed = true` remains supported but is documented as a
repository-owner decision. Existing repositories are not silently rewritten.

## Consequences

Positive:

- policy now says whether a newline mismatch must be preserved, rejected, or
  deliberately migrated;
- old short newline values keep their previous require behavior;
- agents and people can exercise the exact candidate pipeline without writing;
- GBK and other supported legacy text can be reviewed as UTF-8;
- profile-only byte changes remain visible without noisy pseudo-text diffs;
- bounded output provides useful evidence without an accidental full-file
  token dump;
- new integrations protect only paths whose risk has been reviewed.

Costs and limits:

- canonical semantic diff does not show the byte representation of each line
  ending; profile changes carry that evidence;
- the diff is line based, not AST- or word-aware;
- truncated output is not paginated automatically;
- `migrate-*` can intentionally create a large byte change and should be
  previewed;
- a narrow template provides no hook enforcement until at least one path is
  explicitly managed;
- repositories already using a wide policy keep it until their owner changes
  the config.

## Rejected alternatives

### Keep `lf` and `crlf` ambiguous

Rejected because a safety tool must distinguish compliance validation from
authorization to rewrite untouched lines.

### Make every required style migrate automatically

Rejected because a one-line semantic edit could silently become a whole-file
newline rewrite.

### Implement preview as a separate approximate edit engine

Rejected because a preview that does not share schema, revision, and candidate
validation can approve a result that the real write rejects.

### Use raw `git diff` output

Rejected because Git does not know the effective uni-edit encoding policy and
can render legacy bytes incorrectly.

### Emit complete diffs by default

Rejected because review is an exceptional diagnostic path and unbounded output
can consume more context than the edit itself.

### Keep the wide consumer template

Rejected because installation is not evidence that every text file needs
legacy-byte handling or native-tool interception.

## References

- Audit findings A22, A25, and A27
- ADR-0013
- ADR-0016
- ADR-0018
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `docs/consumer-uni-edit.toml`
- `tests/test_cli.py`
- `tests/test_cli_entry.py`
