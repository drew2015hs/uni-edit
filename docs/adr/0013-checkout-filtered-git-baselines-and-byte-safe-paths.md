# ADR-0013: Compare managed changes with checkout-filtered Git baselines

## Status

Accepted (2026-07-23)

## Context

Current-state verification proves that bytes round-trip and satisfy the current
rule, but it cannot prove that a profile was preserved. Under
`encoding = "auto"` and `newline = "preserve"`, a direct GBK-to-UTF-8
conversion or CRLF-to-LF rewrite can be internally valid both before and after
the conversion.

The changed-file implementation also consumed newline-delimited, UTF-8 Git
output. Legal filenames containing newlines, non-ASCII bytes, or quoting
characters could be split, decoded incorrectly, or skipped. Finally, scanning
every changed generated or binary path made the default command noisy and
allowed unrelated files to fail a managed-text check.

Raw Git blobs are not sufficient as worktree baselines. Git attributes and
configuration may deliberately transform checkout bytes through `eol`,
`working-tree-encoding`, or a configured filter. Comparing a raw LF/UTF-8 blob
with its intended CRLF/legacy-encoded worktree form would create false
positives.

## Decision

`verify --changed` now establishes a historical profile baseline as follows:

1. Prefer the HEAD object so already-staged corruption does not become trusted.
2. For a staged rename or copy, map the destination back to its HEAD source
   path using NUL-delimited `--name-status -M` output.
3. If the destination has no HEAD object, use its index object. This supports a
   newly staged path and detects later worktree drift.
4. Treat an untracked, unstaged path as having no historical baseline.
5. Materialize the selected object through `git cat-file --filters` using the
   current destination path, so the comparison models intended checkout bytes.

The baseline and current bytes are decoded with the same effective uni-edit
rule. Verification rejects changes to:

- encoding;
- BOM;
- newline profile;
- dominant newline when both profiles are mixed;
- trailing-newline style;
- text versus binary/control classification.

The JSON evidence names the baseline source, original relative path, and full
baseline profile.

Git path collection uses `-z` for worktree, index, rename/copy, and untracked
results. Internal paths are decoded with the operating system filesystem
codec. Display paths escape undecodable bytes instead of failing JSON or
terminal output.

The default changed-file scope is path-policy `managed` files. Policy errors
remain failures. Paths marked `managed = false` are counted and skipped unless
the operator passes `--all-files`. The result reports `changed_count`,
`count`, `skipped_unmanaged`, `baseline_count`, and `all_files`.

## Consequences

Positive:

- direct encoding, BOM, newline, trailing-newline, and content-classification
  changes are visible even when the resulting file is internally valid;
- staged content is checked against HEAD rather than being trusted as its own
  baseline;
- staged renames retain their original HEAD history;
- new staged files use the index without pretending untracked files have
  history;
- `.gitattributes` checkout behavior does not cause newline or
  working-tree-encoding false positives;
- filenames with newlines and non-ASCII content are collected without
  line-oriented parsing;
- generated/binary exclusions reduce noise while `--all-files` preserves an
  explicit diagnostic path.

Costs and limits:

- changed verification performs extra Git object/filter calls per managed
  baseline;
- checkout materialization may invoke filter commands configured in the local
  Git repository; local Git configuration is therefore part of the trust
  environment;
- a purely unstaged filesystem rename appears as an untracked destination and
  has no Git rename origin until it is represented in the index;
- successful JSON still includes full profiles. Compact agent output remains
  S2.1 and audit item A14 stays `in_progress` for that half;
- ignored files are not returned by Git's `--exclude-standard` untracked
  query; `--all-files` means all collected changed paths, not ignored
  filesystem contents.

## Rejected alternatives

### Verify only the current profile

Rejected because independently valid before/after states do not prove
preservation.

### Use the index as the first baseline

Rejected because a direct rewrite can be staged before verification, making
the corrupted bytes self-validating. HEAD must win when it exists.

### Compare raw HEAD blobs

Rejected because Git may intentionally store canonical LF/UTF-8 while checking
out CRLF or another working-tree encoding.

### Infer scope from current bytes

Rejected because decode failure or binary-looking content must not redefine
project policy. Managed scope remains a path-only decision from ADR-0012.

### Keep line-delimited Git output

Rejected because no quoting convention makes a newline-delimited parser safe
for every legal filename. NUL is the Git-supported record boundary.

## References

- Audit findings A01, A13, and A14
- ADR-0012
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
- `README.md`
