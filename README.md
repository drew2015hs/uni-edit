# uni-edit

`uni-edit` is a byte-preserving editing tool for AI agents working in repositories that mix encodings, BOMs, and line endings.

It exists to stop this failure mode:

1. the agent changes one line,
2. its native edit tool rewrites the whole file,
3. the save path silently changes `gbk` to `utf-8`, drops BOMs, or normalizes `CRLF` to `LF`.

`uni-edit` separates those concerns:

- agents see a UTF-8 text view,
- the tool keeps the file's original byte profile,
- writeback happens through one controlled CLI.

## What is in this repo

- `src/uni_edit/`: Python implementation
- `uni-edit`: local runner so agents can call `./uni-edit ...` without installation
- `skills/using-uni-edit/`: sub-1KB shared bootstrap plus detailed on-demand skill
- `hooks/`: session-start hook for Claude-style plugin systems
- `.opencode/plugins/uni-edit.js`: OpenCode adapter
- `docs/architecture.md`: design document
- `docs/README.md`: documentation map and lifecycle
- `docs/implementation-plan.md`: execution mirror of the active roadmap

## Quick start

The normal agent path is two calls: one focused read, then one verified write.
Use the `revision` returned by the read as `expect_hash`:

```bash
./uni-edit read path/to/file --lines 10-20 --agent
./uni-edit apply - --agent <<'EOF'
{"file":"path/to/file","expect_hash":"REVISION_FROM_READ","edits":[{"type":"replace","old":"before\n","new":"after\n"}]}
EOF
```

When the line is unknown, search the managed decoded view and receive exact
context plus the same full-file revision in one call:

```bash
./uni-edit read path/to/file --find 'literal anchor' --context 2 --agent
```

Search is exact and case-sensitive. Zero matches fail; repeated matches report
bounded locations and require `--occurrence N` rather than silently choosing
the first.

For a known-position edit, `patch` avoids JSON escaping and temporary old/new
fragments. The patch source is a UTF-8 file or `-` for stdin; hunk-only input
keeps the second call compact:

```bash
./uni-edit patch path/to/file - --expect-hash REVISION_FROM_READ --agent <<'PATCH'
@@ -10 +10 @@
-before
+after
PATCH
```

For a new path, do not create a native placeholder. Create and verify it in one
exclusive call:

```bash
./uni-edit create path/to/new.txt --content-file - --agent <<'EOF'
new content
EOF
```

`--agent` emits compact one-line JSON. Use detailed diagnostics only when a
risk flag, error, or audit requires them:

```bash
./uni-edit inspect path/to/file --json
./uni-edit verify path/to/file --json
./uni-edit verify --changed --json
./uni-edit verify --changed --agent
```

Or install it as a CLI:

```bash
python3 -m pip install .
uni-edit --version
uni-edit read path/to/file --lines 1-20 --agent
```

Python 3.12 or newer is required. Contributors can use an editable install with
the pinned quality and release tools:

```bash
python3 -m pip install -e ".[quality,release]"
```

For a new repository, generate a review-only narrow proposal, validate it,
then explicitly activate the reviewed policy:

```bash
uni-edit init --scan
uni-edit config check --config .uni-edit.proposed.toml
uni-edit doctor --adapter claude --agent
```

`init --scan` never overwrites an existing proposal or activates policy. It
creates exact rules only for detected risky text files; ambiguous and binary
files stay in commented manual-review notes.

## Commands

### `inspect`

Returns the current file profile:

- sha256
- encoding and encoding candidates
- encoding confidence, explicit-rule requirement, and detection evidence
- BOM
- newline distribution and trailing-newline style
- text-like and ambiguous-encoding flags
- config path and matched rule

### `read`

Returns a UTF-8 text view of the file. `--agent` returns only `revision`,
material `risks`, and either selected `lines` or full `text`; unlike detailed
`--json`, a focused read does not duplicate selected content.

Use `--lines START-END` when coordinates are known. Use
`--find LITERAL [--context N] [--occurrence N]` when only exact anchor text is
known. Literal search is case-sensitive, performs no regex, Unicode, or newline
normalization, and counts non-overlapping occurrences like `replace`.
The literal must be non-empty, contain no NUL, and encode to at most 16 KiB of
UTF-8. For a literal whose first character is `-`, attach the value to the
option, for example `--find=--dry-run`; the separated form
`--find '--dry-run'` is parsed as another option by the CLI.
`--context` defaults to four complete lines on each side and is limited to 50.
The compact result adds the total `matches`, selected 1-based line/column span,
actual context, exact complete `lines`, and the raw full-file `revision`.

Zero matches return `target_not_found`. Multiple matches without an occurrence
return `ambiguous_match` with at most eight candidate locations. For
`read --find --agent`, a selected match whose complete logical-line span plus
compact metadata cannot fit the final-output budget returns
`read_budget_exceeded`; optional context may be clipped, but a successful
search-read always contains the complete match span.

Agent reads default to at most 64 KiB and 8192 deterministic estimated tokens
for the exact compact UTF-8 stdout, including JSON escaping, metadata,
continuation tokens, and one final LF. Limits are applied at complete-line
boundaries. Detailed `--json` retains decoded-content budget semantics for
compatibility. A limited linear full/`--lines` response adds `truncated`,
`returned`, `total`, `limited_by`, `limits`, `next_line`, `continuation`, and
an actionable `next_action`; the revision still represents the complete file.
Continue directly without rebuilding any state:

```bash
uni-edit read --continue TOKEN --agent
```

The shell-safe opaque `uec2` token binds the canonical path, raw revision,
remaining actual range, effective policy, explicit/discovered config mode,
original limits, and their `compact` or `content` budget scope. It is stateless
and replayable, but not a secret or authorization credential. File,
effective-policy, or output-mode drift fails closed and requires a fresh
ordinary read. `--continue` accepts no `FILE`, selection, config, or limit
override and must use the same `--agent` or `--json` mode that created the
token. The final page has no token. Zero-progress oversized-line responses also
omit a token so they cannot loop; start a fresh focused read with deliberately
higher positive limits.

Explicit limits require `--agent` or `--json`, so plain output is never silently
cut. For `--find`, truncation metadata instead reports requested/returned
windows; the complete match remains mandatory and only optional two-sided
context is reduced, so A39 deliberately keeps its higher-budget guidance rather
than issuing a forward continuation token.

### `create`

Creates one text file only when the target has no directory entry. The parent
directory and reviewed project policy must already exist; files, directories,
and valid or dangling symlinks all cause `path_exists`. Content comes from
exactly one of `--content` or UTF-8 `--content-file` (`-` means stdin).

The complete candidate is encoded and verified before exclusive creation, then
reloaded and verified again. Effective config controls encoding, BOM, and
newline policy. When policy is `auto`, `--encoding` selects candidate bytes but
does not waive ambiguity checks: ambiguous output still requires an explicit
config rule. Input must not contain a leading BOM because output BOM is owned by
the encoding policy. Under `newline = "preserve"`, input line endings and
trailing newline state remain exact unless `--newline lf|crlf|cr` is supplied.

### `replace`

Safely replaces one text fragment. By default it fails if the target matches
more than once. Every presentation mode performs candidate validation and
post-write verification; `--agent` returns a compact verified result. A short
single-line fragment may be passed inline with `--old` / `--new`; use
`--old-file` / `--new-file` for multi-line or quoting-sensitive content.

### `patch`

Applies one strict unified diff to the existing file named on the command line:

```bash
uni-edit patch path/to/file - --expect-hash sha256-here --agent <<'PATCH'
@@ -10,2 +10,2 @@
 context
-before
+after
PATCH
```

`PATCH_SOURCE` is a UTF-8 file path or `-` for stdin. When Bash supplies stdin,
quote the heredoc delimiter as shown; the guard rejects unquoted heredocs
because shell expansion can change patch bytes. A normal `---` / `+++`
header pair is accepted, but hunk-only input is also valid and saves prompt,
shell, and JSON-escaping tokens. The CLI `FILE` is always authoritative; patch
headers are never resolved, opened, or used to redirect the write.

Patch application is deliberately stricter than `patch(1)` or `git apply`:
hunk coordinates, counts, order, context, removed text, and no-final-newline
markers must match exactly. There is no offset search, whitespace tolerance, or
fuzz. Multi-file, create/delete, rename/copy, mode-only, and binary patches are
rejected before writing.

The patch transport is UTF-8, independently of the target encoding. Untouched
and context lines retain their exact LF, CRLF, or CR terminators; added lines
use the effective newline policy. `\ No newline at end of file` controls the
corresponding old or new EOF state. The complete candidate still passes normal
encoding, BOM, text-safety, newline-policy, atomic-write, and post-write
verification.

Use `--dry-run` to run the same revision, patch, and candidate checks without
writing. It returns a bounded decoded diff and candidate revision; adjust
`--max-diff-lines` only when the review needs more output.

### `apply`

Applies a structured JSON edit spec. Supported edit types are `replace`, `insert_before`, `insert_after`, `replace_span`, and `replace_bytes`:

Read spec from a file path or stdin (`apply -`):

```bash
uni-edit apply - --agent <<'EOF'
{"file":"path/to/file","expect_hash":"sha256-here","edits":[{"type":"replace","old":"before\n","new":"after\n"}]}
EOF
```


```json
{
  "file": "legacy/sample.txt",
  "expect_hash": "sha256-here",
  "edits": [
    {
      "type": "replace",
      "old": "before\n",
      "new": "after\n",
      "occurrence": 1
    },
    {
      "type": "insert_after",
      "anchor": "after\n",
      "text": "inserted\n"
    }
  ]
}
```

Use explicit version 2 for an existing-file batch:

```json
{
  "version": 2,
  "files": [
    {
      "file": "src/first.txt",
      "expect_hash": "sha256-from-read",
      "edits": [{"old": "before", "new": "after"}]
    },
    {
      "file": "legacy/second.txt",
      "expect_hash": "sha256-from-read",
      "edits": [{"old": "before", "new": "after"}]
    }
  ]
}
```

Every version 2 target must already exist under one real config root and carry
its own lowercase SHA-256 read proof. The config file itself, canonical
duplicates, hard links, cross-root targets, unsupported metadata, stale
revisions, and invalid candidates are rejected before the first replacement.
All candidates and rollback bytes are staged before a final original-snapshot
barrier.

Commit uses one atomic replacement per changed path in spec order; it is not a
cross-path atomic transaction. A caught mid-commit failure conditionally rolls
back replaced files in reverse order only while their observed bytes and file
version still match this batch's candidate. Results report `committed`,
`rolled_back`, or `partial_commit`; detected external changes are retained and
listed for recovery. Process crashes and the final userspace
compare-then-replace race are outside this first version's guarantees. See
[ADR-0032](docs/adr/0032-all-preflight-batch-apply.md).

For a file-backed spec, relative `file` paths resolve from the spec file's
directory. For `apply -`, they resolve from the current working directory.

Use `preview SPEC` or `apply SPEC --dry-run` to run the same schema, hash,
edit, encoding, and candidate checks without writing bytes. The result includes
a bounded decoded UTF-8 unified diff, candidate revision, and byte-profile
changes.

### `preview`

Validates a structured edit spec and builds its complete candidate in memory
without writing. Diff output defaults to at most 120 lines; raise
`--max-diff-lines` deliberately when more context is needed.

### `diff`

Compares the current file with its checkout-filtered Git HEAD/index baseline
after decoding both through the effective policy. Newline-only, BOM, or
encoding changes appear as profile changes even when canonical UTF-8 text is
unchanged. This is the safe review path for legacy encodings that normal
`git diff` may mis-decode.

### `init --scan`

Scans a repository with bounded file-count and file-size limits and writes
`.uni-edit.proposed.toml`. The proposal defaults to `managed = false` and adds
exact managed rules only for detected encoding, BOM, or newline risks. Review
and rename/copy it to `.uni-edit.toml`; the command deliberately refuses to
overwrite a previous proposal.

### `config check`

Strictly validates config schema and reports first-match rules made unreachable
by an earlier rule. Pass `--config .uni-edit.proposed.toml` to check a generated
proposal before activation.

### `explain`

Explains the effective project root, matched rule, managed decision, byte
profile, risks, and recommended action for one path. In particular, an ASCII
file under `encoding = "auto"` gets an explicit recommendation to configure
UTF-8 before inserting non-ASCII text; no conversion is automatic.

### `doctor`

Checks the runtime, CLI, config, policy scope, Git, and selected adapter. Its
adapter result is explicit: `hard_guardrail`, `guidance_only`, or
`unavailable`, with host-specific artifact issues and separate bootstrap,
skill, session-hook, native-write-guard, and post-write-verification evidence.
Only Claude can report `hard_guardrail`, and only when its own complete hook
bundle and Bash runtime pass. Files from one adapter never prove another
adapter's capabilities. See
[ADR-0033](docs/adr/0033-shared-adapter-bootstrap-and-honest-diagnostics.md).

### `verify`

Checks whether the current file still round-trips cleanly and still matches
configured expectations. `verify --changed` uses NUL-delimited Git paths,
checks managed changed/untracked files by default, and compares each file with
its checkout-filtered HEAD profile (or the index for a new staged path). It
reports encoding, BOM, newline-profile, trailing-newline, or text-classification
changes. `--all-files` also diagnoses changed paths marked `managed = false`.
`verify --changed --agent` keeps the summary and failures but omits successful
per-file profiles.

## Configuration

The default config file is `.uni-edit.toml`.

Example:

```toml
[defaults]
encoding = "utf-8"
newline = "preserve"
managed = false

[[rules]]
glob = "legacy/**/*.cpp"
encoding = "gbk"
newline = "require-crlf"
managed = true
```

Managed status is resolved from the path before bytes are decoded. Run
`uni-edit policy FILE --json` to see `managed`, `unmanaged`, or
`policy_error`, including the matched rule and project root. A configured path
cannot escape that root (including through a symlink), and `expect_hash`
cannot be disabled for managed paths.

New consumer policies are narrow by default. Repository owners can explicitly
choose `managed = true` for wide mode. Newline policy is also explicit:

- `preserve` changes only inserted/replaced fragments to the file's dominant
  style and keeps untouched line endings;
- `require-lf`, `require-crlf`, or `require-cr` requires the existing complete
  file to comply and rejects a local edit when it does not;
- `migrate-lf`, `migrate-crlf`, or `migrate-cr` deliberately normalizes the
  complete candidate during the next write.

Legacy values `lf`, `crlf`, and `cr` remain aliases for the corresponding
`require-*` policy; they never imply a whole-file migration.

## Agent integration

This repository includes multiple integration layers:

- `AGENTS.md`: generic repository policy for Codex and other repo-aware agents
- `CLAUDE.md`: Claude Code repository policy
- `GEMINI.md`: Gemini extension bootstrap
- `.codex/INSTALL.md`: Codex skill install notes
- `.opencode/INSTALL.md`: OpenCode plugin install notes
- `.claude/INSTALL.md`: Claude Code plugin first-time install
- `.claude-plugin/` and `.cursor-plugin/`: plugin metadata

### Claude Code: after you change this repo

Run this checklist whenever you change CLI, hooks, `BOOTSTRAP.md`, or
`skills/using-uni-edit/SKILL.md` and want agents to pick it up. First-time
install is in `.claude/INSTALL.md`.

```bash
# 1. Refresh the local marketplace (this repo is the source)
claude plugin marketplace update uni-edit-dev

# 2. Reinstall the plugin so cache picks up the new tree
claude plugin uninstall uni-edit@uni-edit-dev --scope project -y
claude plugin install uni-edit@uni-edit-dev --scope project

# 3. Point PATH uni-edit at the current CLI (required for agent Bash)
/path/to/uni_edit_tool/scripts/install-cli-path.sh /path/to/uni_edit_tool/uni-edit
```

Verify:

```bash
claude plugin details uni-edit@uni-edit-dev
which uni-edit && readlink "$(which uni-edit)"
uni-edit inspect . --json
```

In an **already open** Claude Code session, run `/reload-plugins` so SessionStart
picks up the shared bootstrap and skill directory. New sessions load
automatically; the full skill is discovered and loaded only when detailed
guidance is needed.

**Consumer repos** (for example `consumer-repo-a`): if the repo root has a `./uni-edit` wrapper that delegates to `PATH`, step 3 is enough; no wrapper edit needed. Re-copy `.uni-edit.toml` or permission templates only when those files change in `docs/`.

## Write safety boundary

Every `create`, `replace`, `patch`, and `apply` operation encodes and profiles the
complete candidate in memory before touching the destination. The candidate
must round-trip and satisfy text-safety, encoding, BOM, and newline policy.
Binary-like content, including any unsafe C0/DEL control character, is
rejected. A failed candidate returns a structured nonzero error without
overwriting an existing directory entry.

`create` uses OS-exclusive creation as its concurrency decision and never
overwrites an entry. A caught write or post-verify failure removes the entry
only while it still matches the version created by this operation; an external
replacement is retained. This is overwrite safety, not crash recovery or
cross-process invisible publication.

Existing-file writes snapshot bytes plus file identity/version data when loading.
After the temporary file is flushed, they compare that snapshot again
immediately before atomic replacement and reload immediately afterward. An
observed change fails with `concurrent_modification`. This userspace
compare-then-replace sequence is not kernel compare-and-swap: it reduces and
detects races but cannot eliminate the narrow interval before replacement.

Atomic replacement preserves mode and attempts to preserve owner/group and
extended attributes when the Python runtime exposes the required APIs.
Hard-linked files and files with nonzero platform flags are rejected because
replacement would change their semantics. Replacement necessarily creates a
new inode and updates timestamps; ACL preservation is not guaranteed. Repos
that depend on inode identity, hardlink topology, ACLs, or unsupported metadata
should mark those paths unmanaged.

## Hook safety boundary

The Bash hook tokenizes quoted text, common shell separators, redirections, and
the destination operands of common file-writing commands. A `uni-edit`
invocation bypasses the generic write guard only when every executable segment
is an allowed `uni-edit` operation; mixed commands, output redirections, and
command/process substitutions are denied.

This hook is a defensive guardrail, not a shell parser or security sandbox.
Aliases, functions, arbitrary scripts/interpreters, dynamic expansions, and
other indirect effects can escape heuristic classification. Use least-privilege
tool permissions together with core candidate preflight and post-write/Git
verification; do not treat hook approval as proof that an untrusted command is
safe.

`skills/using-uni-edit/BOOTSTRAP.md` is the single routine-policy source for
Claude/Cursor SessionStart, OpenCode system injection, and Gemini import. The
source is 662 UTF-8 bytes; emitted SessionStart and OpenCode contexts have a
regression budget below 1,000 bytes. The full `using-uni-edit` skill stays
discoverable on demand. Successful hooks emit only `{}`; errors and denials
include a concise `next_action`. Each Pre/PostToolUse entry script starts one
Python decision process and calls the bundled core in-process when available.

Claude Code has the hard guardrail only when its hook runner can execute its
Session/Pre/Post scripts. On Windows, Git Bash is required; `run-hook.cmd`
exits nonzero with a visible error when Bash is unavailable. Cursor currently
has only SessionStart; OpenCode, Gemini, Codex, and standalone use guidance
transports. None of those paths by itself provides equivalent write blocking
or post-write verification.

## Current scope

The current implementation supports:

- `ascii`
- `utf-8`
- `utf-8` with BOM
- `utf-16-le`
- `utf-16-be`
- `gbk`

It also supports `utf-8-sig` configuration, ambiguity reporting for UTF-8/GBK
candidates, explicit preserve/require/migrate newline policy, structured
insertion/span edits, byte-span replacement, bounded decoded diff/preview,
exclusive verified creation, revision-bound zero-fuzz unified patching,
preflight-validated per-file atomic replacement, all-preflight same-root batch
apply with conditional rollback, and `verify --changed`. It does not yet
implement AST-aware edits, durable batch recovery, or an MCP server.

## Quality and releases

The standard local gates are:

```bash
python -m ruff check .
python -m mypy src
python scripts/docs_checks.py
python -m unittest discover -v
python scripts/release_checks.py
```

`src/uni_edit/__init__.py` is the authoritative version source. Python package
metadata reads it dynamically; `package.json` and the Claude/Cursor manifests
are required mirrors checked by `scripts/release_checks.py`.

The CI workflow installs the package on Linux, macOS, and Windows with Python
3.12. Its build job creates wheel and sdist artifacts twice with the same
`SOURCE_DATE_EPOCH`, normalizes sdist owner/time archive metadata, rejects byte
differences, validates package contents and metadata, then installs and smokes
both artifact types.

A release is created only for a pushed tag exactly matching
`v<authoritative-version>` and only after quality, platform smoke, and
reproducible-build jobs pass. The workflow attaches the wheel and sdist to the
repository release; it deliberately does not publish to a package registry.

The project is available under the [MIT License](LICENSE).
