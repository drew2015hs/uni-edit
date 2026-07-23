---
name: using-uni-edit
description: Use when reading or modifying files in repositories that mix encodings, BOMs, or line endings; route file access through the uni-edit CLI instead of native save paths
---

# Using uni-edit

`uni-edit` exists because many coding agents claim to edit one line while their native tool actually rewrites the full file on save.

That is unacceptable for repositories with mixed encodings or mixed line endings.

## Default decision table

Choose the narrowest path that gives a unique anchor and enough context.

| Situation | Workflow |
|-----------|----------|
| Known line or small range | `inspect` -> `read --lines START-END --json` -> `replace` or `apply` -> `verify FILE` |
| Only a keyword is known | `rg -n` to locate candidates -> `read --lines` around the chosen anchor -> write -> verify |
| Several related edits in one file | collect focused anchors with `read --lines`, then run one `apply -` or one spec file -> verify once |
| Context or anchor uniqueness is uncertain | full `read FILE --json` or multiple line windows -> write -> verify |

Escalate to full `read FILE --json` when anchor text may not be unique, the edit depends on wider structure, `inspect` reports encoding or newline risk, a prior edit shifted line numbers, or the task is a broad refactor. Do not full-read a large file only to fetch a hash.

## CLI command

Run `uni-edit` as a normal shell command. Claude Code Bash does **not** inherit `$CLAUDE_PLUGIN_ROOT`.

Resolution order for **agent Bash** (first match wins):

1. `uni-edit` on `PATH` (recommended: `scripts/install-cli-path.sh` from the plugin repo)
2. `./uni-edit` in the consumer project root (thin wrapper; ship this in consumer repos)
3. **Never** hardcode absolute paths such as `/Users/.../uni_edit_tool/uni-edit` or plugin-cache directories
4. **Never** search the filesystem for `uni-edit`

Hooks resolve `$CLAUDE_PLUGIN_ROOT/uni-edit` internally; agents should not depend on that variable.

After plugin install, run once:

```bash
/path/to/uni_edit_tool/scripts/install-cli-path.sh
```

Ensure `~/.local/bin` is on `PATH` in shells that Claude Code uses.

## Consumer repo setup

When the uni-edit plugin is active in a consumer repository, ship these at the **repo root**:

1. **`.uni-edit.toml`** - enables hooks to block native Edit/Write on managed text (strategy 1). Copy [`docs/consumer-uni-edit.toml`](../../docs/consumer-uni-edit.toml) from the plugin repo or use the same `[defaults]` block.
2. **`./uni-edit`** - thin wrapper to PATH `uni-edit` (see CLI command above).
3. **`.claude/settings.local.json`** - project allowlist for `replace`/`apply` (see permissions template in plugin `docs/`).

Without `.uni-edit.toml`, the skill is soft guidance only; hooks do not intercept native saves.

## SessionStart injection

When the uni-edit plugin is active, SessionStart already injects this skill. **Do not invoke the Skill tool for `uni-edit:using-uni-edit`** - it duplicates context and wastes a turn.

## Invocation shape (Phase 1)

Agents only have generic tools (`Bash`, `Write`, `Edit`). There is no native `uni-edit()` tool yet. Run **one** `uni-edit <subcommand> ... --json` per Bash call.

Do not combine file-staging redirects (`>`, `>>`, `cat > /tmp/...`) with a later `uni-edit` command in the same Bash call. The exception is a heredoc used as stdin for `uni-edit apply -`. Phase 2 MCP will expose typed tools (`inspect`, `read`, `replace`) without shell noise.

## Git and validation chains

Do **not** chain `node --check`, `git add`, `git commit`, and `git push` in one Bash call. Run each step in a **separate** Bash so project allowlist patterns (`Bash(node --check *)`, `Bash(git commit *)`, etc.) match.

```bash
node --check path/to/file.js
```

```bash
git add path/to/file.js && git commit -m "message"
```

```bash
git push origin main
```

`git add` + `git commit` in one Bash is acceptable when both are already allowlisted. Avoid prefixing that chain with `node --check &&` in the same command.

For userscripts and plain JS, use **`node --check path/to/file.js`** after edits. Do **not** stage DOM mock harnesses under `/tmp` (`cat > /tmp/test-*.js` + `node /tmp/...`). Syntax check is read-only and matches project allowlists; mock scripts add compound `cat` permission friction without reliable browser coverage.

## Workflow priority

When choosing how to pass edit content to uni-edit:

1. **Multi-edit `apply`**: `uni-edit apply -` with a heredoc (one Bash call).
2. **Single `replace`**: `uni-edit replace` with `--old-file` / `--new-file` (write fragments via Write in a prior tool call, or stdin if short).
3. **File fallback for apply**: Write `/tmp/edit-spec.json`, then a **separate** `uni-edit apply /tmp/edit-spec.json --json`.
4. **Forbidden**: `cat`/`printf` redirects and `uni-edit` in the **same** Bash command.

Native Write to `/tmp` is acceptable for fragments or specs when split across tool calls (hooks skip verify on non-managed paths).

## Low-noise rules

- Do not full-read a large file only to fetch a hash; focused `read --lines ... --json` also returns `sha256`.
- Do not use `inspect --field sha256` as write proof; writes need a prior `read`.
- Do not repeat `inspect` or `read` for the same unchanged file.
- Do not pipe `uni-edit` output into `python3` for slicing or hash extraction.
- Do not use `apply` for a one-line version bump; use `replace`.
- Do not run `verify --changed` after a single file write; run `verify FILE --json`.
- Do not chain validation, git, and uni-edit commands in one Bash call.

## Required workflow

For any file that may be encoding-sensitive or newline-sensitive:

1. Inspect the file:
   `uni-edit inspect FILE --json`
2. Read the smallest UTF-8 view that proves the edit and returns the current `sha256`:
   `uni-edit read FILE --lines START-END --json` for known local edits, or `uni-edit read FILE --json` when file-level context is required.
3. Prepare a structured edit with `expect_hash` from step 2:
   `uni-edit replace ... --expect-hash SHA` or `uni-edit apply -` / `apply SPEC` with `"expect_hash"` in the JSON
4. **Verify** (required):
   `uni-edit verify FILE --json` - must run after every write; do not skip.

Keep the workflow to one inspect, one focused read, one replace/apply, one verify when possible. Re-read after a write before editing the same file again.

## Forbidden write paths

Do not use these on managed files:

- native editor save tools
- raw write or edit tools
- `apply_patch`
- `sed -i`
- `perl -pi`
- `python` scripts that reopen the file in text write mode

## Read proof and expect_hash

Every `replace` and `apply` **must** include `expect_hash` from the most recent `uni-edit read FILE ... --json` for that file. A focused `read --lines` counts as read proof because it returns the current `sha256` and exact anchor text. Do not reuse a hash from `inspect` alone or from an earlier read after any write.

- `inspect --field sha256` is useful for diagnostics, but it is not read proof for writes.
- CLI requires hashes by default. `--no-require-hash` applies only to unmanaged paths; managed policy cannot be overridden.
- Do not rely on allowlist auto-approval as a substitute for read proof.

## Locating text (no python pipes)

Do **not** pipe `uni-edit` into `python3` to slice lines or extract `sha256`.

### Hash

- **Do**: `uni-edit inspect FILE --field sha256` for diagnostics and quick comparisons.
- **Do**: `sha256` from `uni-edit read FILE --lines START-END --json` when a focused read is enough.
- **Do**: `sha256` from full `uni-edit read FILE --json` when file-level context is required.
- **Do not**: use an inspect-only hash as `expect_hash` for writes.
- **Do not**: `uni-edit read FILE --field sha256` (`--field` is **inspect-only**)
- **Do not**: `inspect | python3` or any python pipe

### `read --lines` output shape

`uni-edit read FILE --lines START-END` (1-based, inclusive). Two outputs - do not mix them up:

| Output | Line numbers? | Use for |
|--------|---------------|---------|
| Plain stdout (no `--json`) | Yes: `N:content` like `rg -n` | Scanning only |
| JSON `text` | **No** - raw file bytes for the slice | Same as full-read `text`; not for display |
| JSON `lines[n].text` | `number` is separate field | **Copy into `replace` anchor** |

Example plain stdout:

```text
4:// @version      1.15
```

Example JSON (`read FILE --lines 4-4 --json`):

```json
{
  "text": "// @version      1.15\n",
  "lines": [{ "number": 4, "text": "// @version      1.15\n" }]
}
```

### Anchor source rules (read before replace)

When building `--old` / `--new` or `--old-file` / `--new-file`:

1. **Do** use `lines[n].text` from `read --lines ... --json` (exact bytes, including trailing newline).
2. **Do** write those bytes to `/tmp/old.txt` via native Write, then `replace --old-file`.
3. **Do not** copy plain stdout `4:// @version...` into an anchor (`4:` is display-only).
4. **Do not** invent line numbers inside JSON `text` - it has no `N:` prefix.
5. **Do not** pass `--old '// line\n'` with `'\n'` in single quotes - Bash keeps backslash-n as two characters; `replace` returns `target_not_found`.

For search by pattern (not line range), use `rg -n 'pattern' FILE`.

### Writes

`replace`/`apply` require `expect_hash` by default. Managed paths reject `--no-require-hash`; the flag is only for deliberate unmanaged writes.

Never add fragmented `python3 -c "..."` entries to permission allowlists.

## Anchor text

- Include enough surrounding lines in `old` to make the anchor unique.
- If `old` still matches multiple times, add `"occurrence": N` (1-based).
- uni-edit rejects ambiguous matches with `ambiguous_match`; it will not guess which match to change.

## Replace pattern

When possible, write the old and new fragments to temporary UTF-8 files and call:

```bash
uni-edit replace path/to/file \
  --old-file /tmp/old.txt \
  --new-file /tmp/new.txt \
  --expect-hash SHA256 \
  --json
```

## Version bump (userscript / package headers)

For a single `// @version` or similar one-line bump, use **`replace` only**. Do **not** create an `apply` spec.

Workflow:

1. `uni-edit inspect FILE --json`.
2. Use `rg -n` if needed to find the version line number `N`.
3. `uni-edit read FILE --lines N-N --json` - save `sha256` and copy `lines[0].text` exactly.
4. Native Write `/tmp/old-version.txt` with that exact bytes; Write `/tmp/new-version.txt` with bumped version (same spacing/newline).
5. One Bash:

```bash
uni-edit replace path/to/file \
  --old-file /tmp/old-version.txt \
  --new-file /tmp/new-version.txt \
  --expect-hash SHA_FROM_READ \
  --json
```

6. `uni-edit verify FILE --json`

Do **not** use inline `--old`/`--new` for version lines unless you are certain shell quoting preserves the trailing newline. Prefer `--old-file`/`--new-file` every time.

## Temporary edit specs

Prefer `uni-edit apply -` with a heredoc (one Bash, no staging file). If you must use a file, Write `/tmp/edit-spec.json` in one tool call, then `uni-edit apply /tmp/edit-spec.json --json` in the next. Do **not** chain `cat`/`printf` redirects and `uni-edit` in one Bash command.

## Apply pattern

For multi-step edits, prefer **stdin** so one Bash call stays allowlist-friendly:

```bash
uni-edit apply - --json <<'EOF'
{
  "file": "path/to/file",
  "expect_hash": "sha256",
  "edits": [...]
}
EOF
```

Fallbacks (separate tool calls, never chained with redirects in one Bash):

- `uni-edit apply /tmp/edit-spec.json --json` after native Write to `/tmp/edit-spec.json`
- `uni-edit replace` with `--old-file` / `--new-file` for single edits

## After editing (verify required)

Step 4 is **mandatory**, not optional:

```bash
uni-edit verify FILE --json
```

- Run verify after every `replace` or `apply`. Skipping verify is a workflow failure even if the write succeeded.
- If `ok` is false, stop and report issues before further edits.
- `read` alone does not substitute for verify.

`replace`/`apply --json` embed a `verified` field after the write. Still run explicit `uni-edit verify` when the skill workflow requires it.

Do not run `git diff` on legacy-encoded files (for example GBK): Git may mis-decode bytes and produce misleading output.

When reporting completion to the user, keep it short:

- **File**: path
- **Change**: one-line summary
- **Encoding**: `ok` or note from verify (encoding and newline preserved)

## Behavioral rule

If you suspect a direct write might change bytes outside the intended text fragment, stop and route the change through `uni-edit`.