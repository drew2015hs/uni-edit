# ADR-0027: Create managed files through exclusive verified writes

## Status

Accepted (2026-07-24)

## Context

Existing-file writes use read proof: an agent reads exact anchor text and binds
the write to that file revision. A new file has no revision, so the previous
workflow required a native empty placeholder before `uni-edit` could take over.
That bypassed the byte-preserving boundary at the most important moment and
cost an extra tool call.

Creation must remove the placeholder without turning into an overwrite command,
an implicit policy override, or a second implementation of candidate safety.

## Decision

Add `create FILE` for absent text paths.

Content comes from exactly one of `--content` or `--content-file FILE`;
`--content-file -` reads raw stdin bytes and decodes strict UTF-8. File-backed
content is also read as bytes before UTF-8 decoding so universal-newline
translation cannot alter CRLF, CR, mixed newlines, or trailing-newline state.
Logical input must not start with U+FEFF: BOM bytes are controlled only by the
output encoding policy, preventing accidental double BOMs.

Before touching the target, creation:

1. resolves the path, project root, config, and matched rule;
2. requires the parent directory to exist;
3. rejects any existing directory entry, including a directory or dangling
   symlink;
4. resolves encoding, BOM, and newline behavior;
5. encodes and reloads the complete in-memory candidate; and
6. applies the existing text-safety, round-trip, encoding, BOM, and newline
   verification rules.

An explicit configured encoding or newline policy cannot be overridden by a
conflicting CLI option. Under `encoding = "auto"`, `--encoding` selects the
candidate byte encoding and defaults to UTF-8, but is not a persistent policy
authorization. If the candidate is still ambiguous or uncertain when evaluated
under the real config, creation fails and requires an explicit config rule.
`--encoding auto` is invalid. `utf-8-sig` emits a UTF-8 BOM.

Under `newline = "preserve"`, input newline bytes and trailing-newline state are
preserved unless `--newline lf|crlf|cr` is supplied. A configured require or
migrate target controls a new file and rejects a conflicting CLI selection.
Normalization changes separators only; it does not add or remove a trailing
newline.

The final absence decision uses `O_CREAT | O_EXCL` in binary mode. `lexists`
provides an early diagnostic but is not the concurrency boundary. Parent
directories are never created automatically.

After writing and flushing, creation captures the opened file version, closes
the descriptor, reloads the target, compares exact bytes and version, and runs
normal verification. Compact success returns `ok`, `created`, `revision`,
`encoding`, `bom`, and `newline`.

Caught write or post-verification failure attempts cleanup only while the path
is still the same regular-file version and, for a completed candidate, the same
bytes. `lstat` checks prevent following a replacement symlink. If another
process changed the entry, cleanup does not overwrite or unlink it and the
caller receives `create_recovery_required` with an instruction to inspect the
path. A final pathname check and unlink cannot be made one portable atomic
filesystem operation, so a residual check/unlink race remains; cleanup is a
best-effort recovery step, not a rollback guarantee.

Hooks classify `create` as a write command and classify `create --help` as
read-only. Project-scoped host permissions include create; global permissions
do not.

## Acceptance criteria

- configured GBK/CRLF and UTF-8 BOM candidates produce exact bytes, and
  BOM-prefixed input is rejected rather than doubled;
- preserve mode retains LF, CRLF, CR, mixed newlines, and trailing-newline
  state from stdin and file-backed content;
- existing files, directories, dangling symlinks, and a competing creator are
  never overwritten;
- missing parents, path escape, policy conflict, ambiguous auto detection,
  invalid encoding, unencodable text, and unsafe controls fail before creation;
- caught descriptor/write/verify failures clean only an unchanged owned entry,
  while external content or symlink replacement is retained and reported;
- inline and stdin content work, compact stdout is one JSON line, and expected
  failures have structured errors without tracebacks;
- SessionStart and deny guidance give an executable one-call create path within
  their existing byte budgets; and
- full tests, static checks, documentation checks, release checks,
  changed-file verification, and diff hygiene pass.

## Consequences

- A new managed file needs one controlled call and no native placeholder.
- Creation uses absence proof rather than weakening read proof for existing
  files.
- Explicit policy remains necessary when automatic detection would leave future
  writes ambiguous.
- `create` does not offer `--force`, overwrite, append, automatic parent
  creation, special-file creation, or symlink creation.
- Exclusive creation prevents overwrite but does not promise crash recovery,
  durable publication, or invisibility to concurrent observers. A process
  crash or power loss may leave a partial file that requires inspection.

## Alternatives considered

### Treat an empty native file as the initial revision

Rejected. It preserves the unsafe placeholder and makes the wrong tool part of
the supported write path.

### Let `--encoding` permanently override automatic policy

Rejected. A one-shot argument would make the created bytes writable while later
reads still classify the same path as ambiguous.

### Add `--force` to create

Rejected. Overwrite already has revision-bound commands; combining the two
concurrency models would weaken both.

### Publish a temporary file with rename

Rejected for this stage. Portable rename APIs do not provide a uniform
no-replace guarantee across all supported platforms. `O_EXCL` directly encodes
the required absence condition.

## References

- ADR-0012
- ADR-0014
- ADR-0024
- ADR-0026
- `docs/findings/2026-07-23-deep-audit-and-roadmap.md`
