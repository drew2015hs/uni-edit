---
name: using-uni-edit
description: Use when reading or modifying files in repositories that mix encodings, BOMs, or line endings; route file access through the uni-edit CLI instead of native save paths
---

# Using uni-edit

`uni-edit` exists because many coding agents claim to edit one line while their native tool actually rewrites the full file on save.

That is unacceptable for repositories with mixed encodings or mixed line endings.

## CLI command

Run `uni-edit` as a normal shell command. Claude Code Bash does **not** inherit `$CLAUDE_PLUGIN_ROOT`.

Resolution order for **agent Bash** (first match wins):

1. `uni-edit` on `PATH` (recommended: `scripts/install-cli-path.sh` from the plugin repo)
2. `./uni-edit` in the consumer project root (thin wrapper)
3. Never search the filesystem or hardcode plugin-cache paths

Hooks resolve `$CLAUDE_PLUGIN_ROOT/uni-edit` internally; agents should not depend on that variable.

After plugin install, run once:

```bash
/path/to/uni_edit_tool/scripts/install-cli-path.sh
```

Ensure `~/.local/bin` is on `PATH` in shells that Claude Code uses.

## SessionStart injection

When the uni-edit plugin is active, SessionStart already injects this skill. **Do not invoke the Skill tool for `uni-edit:using-uni-edit`** - it duplicates context and wastes a turn.

## Invocation shape (Phase 1)

Agents only have generic tools (`Bash`, `Write`, `Edit`). There is no native `uni-edit()` tool yet. Run **one** `uni-edit <subcommand> ... --json` per Bash call; do not chain `printf`, `ls`, and `uni-edit` in a single shell script unless unavoidable. Phase 2 MCP will expose typed tools (`inspect`, `read`, `replace`) without shell noise.

## Required workflow

For any file that may be encoding-sensitive or newline-sensitive:

1. Inspect the file:
   `uni-edit inspect FILE --json`
2. Read the UTF-8 view:
   `uni-edit read FILE --json`
3. Prepare a structured edit:
   `uni-edit replace ...` or `uni-edit apply ...`
4. Verify after writing:
   `uni-edit verify FILE --json`

Keep the workflow to one inspect, one read (save `sha256`), one replace/apply, one verify. Avoid extra Bash steps unless required.

## Forbidden write paths

Do not use these on managed files:

- native editor save tools
- raw write or edit tools
- `apply_patch`
- `sed -i`
- `perl -pi`
- `python` scripts that reopen the file in text write mode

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

## Temporary edit specs

Do **not** use native Write/Edit for `/tmp` JSON specs or old/new fragment files. Use Bash `printf` or a heredoc - Write on `/tmp` triggers unnecessary PostToolUse noise.

## Apply pattern

For multi-step edits, write the JSON spec with Bash, then apply:

```bash
printf '%s' '{"file":"path/to/file","expect_hash":"sha256","edits":[...]}' > /tmp/edit-spec.json
uni-edit apply /tmp/edit-spec.json --json
```

Or use `uni-edit replace` with `--old-file` / `--new-file` (also created via `printf`, not Write).

## After editing

Confirm the change with `uni-edit read FILE --json` or inspect the JSON returned by replace/apply.

Do not run `git diff` on legacy-encoded files (for example GBK): Git may mis-decode bytes and produce misleading output.

When reporting completion to the user, keep it short:

- **File**: path
- **Change**: one-line summary
- **Encoding**: `ok` or note from verify (encoding and newline preserved)

## Behavioral rule

If you suspect a direct write might change bytes outside the intended text fragment, stop and route the change through `uni-edit`.