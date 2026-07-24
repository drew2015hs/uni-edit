# ADR-0028: Apply revision-bound unified patches without fuzz or path authority

## Status

Accepted (2026-07-24)

## Context

The safe existing-file workflow already binds a write to the revision returned
by a focused read, validates the complete candidate, and verifies the result.
Its edit transports still create avoidable friction:

- `replace` needs shell-safe literal values or temporary old/new fragment
  files;
- `apply` needs a tool-specific JSON schema, repeated path/hash fields, and
  JSON escaping; and
- a known-position multi-line edit therefore spends tokens and tool calls on
  transport rather than intent.

Unified diff is a compact format that agents already produce. Delegating it to
`patch(1)` or `git apply` would, however, reintroduce unsafe behavior:
filesystem targets selected by headers, offset/fuzz search, unsupported
create/delete or metadata operations, and newline handling outside the
configured byte-preserving boundary.

## Decision

Add:

```text
uni-edit patch FILE PATCH_SOURCE --expect-hash REVISION --agent
```

`PATCH_SOURCE` is a UTF-8 file path or `-` for raw stdin. Standard unified
input with one optional `---` / `+++` header pair is accepted. Hunk-only input
beginning with `@@` is also a first-class form; it removes redundant labels,
repeated paths, JSON fields and escaping, and temporary fragment files.
An optional `diff --git OLD NEW` plus `index` prelude is accepted for ordinary
Git output, but those labels remain diagnostic.

### Target and revision authority

The resolved CLI `FILE` is the only filesystem target. Header labels are
diagnostic text: they are never resolved, opened, joined to a directory, or
used to redirect the write. A patch cannot create a second target by choosing a
different header.

Every patch call is bound to `--expect-hash` from the immediately preceding
`read FILE ... --agent`. The hash is checked before candidate construction and
the existing optimistic snapshot comparison remains in force immediately
before atomic replacement. Stale revisions and concurrent changes fail rather
than being rebased.

The CLI rejects a missing `--expect-hash` before opening `PATCH_SOURCE` or
waiting on stdin. This keeps the mandatory-revision error deterministic and
avoids consuming a potentially blocking source for a call that cannot proceed.

### Accepted grammar and rejected operations

The project owns a small typed parser instead of invoking `patch(1)` or
`git apply`. It accepts one textual file section and one or more unified hunks.
For every hunk it validates:

- old and new starts and counts;
- body counts, hunk order, and non-overlap;
- exact case-sensitive context and removed text at the declared old
  coordinate;
- exact new-coordinate accounting; and
- placement and meaning of `\ No newline at end of file`.

There is no nearby-line search, offset, whitespace tolerance, automatic count
repair, or fuzz. A hunk must contain an addition or removal.
Addition and removal records may occur in either order; exact source/output
cursors and declared counts provide determinism without imposing a
remove-before-add formatting subset. Decimal coordinate/count fields are
limited to 18 digits and malformed or oversized values become structured
`invalid_patch` errors.

The parser rejects malformed input, a second file section, `/dev/null`
create/delete, rename/copy metadata, file-mode changes, binary patches, a
leading BOM, NUL content, and inputs beyond the bounded patch byte/line limits.
The optional Git prelude uses a project-owned linear scanner that stops after a
fifth token, avoiding regex or generic-shell-parser amplification on adversarial
single-line input.
Deleting all text from an existing file or adding text to an existing empty
file is a content edit and remains supported; it does not create or unlink the
directory entry.

After exact application, a candidate whose decoded text equals the loaded
target fails with `patch_no_change` before newline migration or any write path.

### Encoding, newline, and EOF behavior

Patch transport is UTF-8 and is independent of the target encoding. The target
continues to use its effective ASCII, UTF-8, GBK, UTF-16, or BOM rule.
Unencodable additions fail candidate preflight without writing.

The decoded target is split only on CRLF, LF, and CR into logical line bodies
plus exact terminators:

- unchanged and context lines reuse their original terminators;
- removed lines discard their original bodies and terminators;
- added lines use the effective target newline; and
- a no-final-newline marker gives the preceding old or new record an empty
  terminator.

An old-side marker must agree with the actual source EOF state, and the absence
of a marker means that source record has a terminator. A record without a
terminator cannot be followed by another logical output line. These rules
prevent a visually plausible patch from silently joining lines or changing
trailing-newline state.

After hunk application, the normal `preserve`, `require-*`, or `migrate-*`
policy is applied to the complete candidate. Encoding/BOM round-trip,
text-safety, newline-policy, metadata, atomic replacement, reload, and built-in
verification remain shared core behavior.

### Dry-run and output

`--dry-run` performs the same path, revision, metadata, parse, exact-match,
newline, encoding, and candidate checks. It stops before atomic replacement and
post-write verification, returning the original revision, candidate revision,
hunk count, profile changes, and a bounded decoded diff. `--max-diff-lines`
controls review output only, never parsing or application.

Compact successful writes return `ok`, `changed`, the new `revision`, and
`hunks`. Compact dry-runs additionally identify `preview`, retain the input
`revision`, and report `candidate_revision`, profile changes, bounded diff
metadata, and truncation.
Plain and detailed JSON output use `hunk_count`; patch results do not expose
replace-specific `match_count` or `matched_text` fields.

Hooks classify normal `patch` as a write and classify `patch --dry-run` and
`patch --help` as read-only. Project permissions include patch; global
read-heavy permissions do not.
Only heredocs with an explicitly quoted delimiter are treated as literal safe
stdin; unquoted heredocs are rejected because the shell can expand their body.
Hook option recognition also stops at `--`, so a patch source literally named
`--dry-run` or `--help` remains classified as a write.

## Acceptance criteria

- a focused read followed by hunk-only stdin patch completes a known-position
  edit in two agent calls without JSON or temporary fragments, and a
  representative small edit keeps combined compact output below 500 bytes;
- standard one-file headers and hunk-only input produce the same candidate,
  while header labels can never redirect the CLI target;
- single and multiple hunks, omitted count defaults, empty-file insertion, and
  deletion to empty content apply at exact coordinates;
- malformed counts, wrong old/new coordinates, context mismatch, overlap,
  out-of-order hunks, missing/extra EOF markers, and append-after-unterminated
  input fail with all target bytes unchanged;
- multi-file, `/dev/null`, rename/copy, mode, binary, BOM/NUL, oversized, and
  no-change inputs fail before writing;
- UTF-8, configured GBK/CRLF, UTF-16 BOM, LF, CRLF, CR, mixed newline, and
  with/without-trailing-newline fixtures produce exact expected bytes;
- preserve keeps every untouched terminator, require rejects a noncompliant
  candidate, and migrate deliberately normalizes the complete candidate;
- unencodable additions, ambiguous automatic encoding, stale revision,
  unsupported metadata, and a final write race use existing structured
  failures without overwriting external bytes;
- dry-run returns the same candidate revision as a subsequent unchanged real
  patch and never calls the write path;
- stdin, file-backed, plain, detailed JSON, and compact agent modes have
  coverage; compact stdout is one JSON line and expected failures have no
  traceback;
- hook tests prove normal patch triggers changed-file verification while
  `--dry-run`, `--help`, and patch text that merely contains the string
  `--dry-run` are classified correctly; and
- full unit tests, strict Mypy, Ruff, documentation checks, release checks,
  changed-file verification, and diff hygiene pass.

## Consequences

- Known-position edits keep the two-call safety model while reducing transport
  tokens, shell quoting, and temporary-file operations.
- Patch has the same encoding, policy, candidate, concurrency, and verification
  boundary as other existing-file writes.
- The accepted language is intentionally smaller and more deterministic than
  general-purpose patch tools.
- Patch does not create, delete, rename, copy, chmod, or apply binary deltas.
  `create` remains the only absent-path operation.
- Hunk-only input is convenient but not self-identifying outside the command;
  audit records must retain the CLI target and revision alongside it.

## Alternatives considered

### Invoke `patch(1)` or `git apply`

Rejected. Their path, metadata, offset, fuzz, platform, and newline semantics do
not share the project's candidate verification boundary.

### Trust paths from `---` and `+++`

Rejected. A transport label must not gain filesystem authority or escape the
configured root.

### Permit fuzzy or whitespace-tolerant application

Rejected. The revision plus exact coordinates/context are the proof that the
agent is editing the bytes it reviewed.

### Translate hunks to fragment replacements

Rejected. Duplicate fragments, line coordinates, mixed terminators, and
no-final-newline markers would lose information or reintroduce ambiguity.

### Require full file headers

Rejected. The CLI already supplies the authoritative target. Requiring labels
adds tokens without safety value; hunk-only remains strict and single-target.

## References

- ADR-0014
- ADR-0016
- ADR-0019
- ADR-0024
- ADR-0026
- ADR-0027
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
