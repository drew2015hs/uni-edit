---
name: using-uni-edit
description: Use when reading or modifying files in repositories that mix encodings, BOMs, or line endings; route every write through uni-edit (MCP tools or CLI) instead of native save paths
---

# Using uni-edit

Native edit tools rewrite the whole file on save and can change its encoding,
BOM, or line endings. uni-edit changes only the requested text and verifies
the bytes it wrote.

## Rules

1. Every write to a managed or legacy-encoded file goes through uni-edit.
   Never use native Edit/Write, `apply_patch`, `sed -i`, `perl -pi`, shell
   redirection, or a script that rewrites the file.
2. Read before you write. A write needs the `revision` from a uni-edit read
   of the same file, passed as `expect_hash`. Every write returns the next
   revision; use it for the next edit of that file.
3. Reading to understand code may use any read-only tool, for example
   `rg -n` or `iconv -f gbk -t utf-8 FILE | sed -n '10,40p'` (line numbers
   match). Only the read that supplies `revision` and the exact `old` text
   has to be uni-edit.
4. `ok: true` means the write was already verified. Do not verify again.
5. If a read fails with `decode_failed` or shows U+FFFD characters, the file
   was damaged outside uni-edit. Do not edit over it; tell the user and
   restore it from version control.

## Which surface

- MCP tools named `uni_edit_*` are available: use them (next section).
- Otherwise run the `uni-edit` CLI in a shell (section "CLI").

## Choose the edit

| Situation | MCP | CLI |
|---|---|---|
| One spot, exact text known | read, then `uni_edit_replace` | `read`, then `replace` |
| Multi-line change at known lines | read, then `uni_edit_patch` | `read --lines`, then `patch FILE -` |
| Several spots in one file | read, then `uni_edit_apply`, or one multi-hunk `uni_edit_patch` | `read`, then `apply -` |
| Read and edit in one call | `uni_edit_batch` | - |
| Several files | one `uni_edit_batch`, or one call per file | version 2 `apply -` |
| New file | `uni_edit_create` | `create FILE --content-file -` |

Read only what the edit needs: `find` with a few lines of context, or a line
range. Do not read a whole large file to get a revision.

## MCP

Paths are absolute. `F` is the file path, `REV` the revision from the read.

```text
uni_edit_read    {"file": F, "lines": "120-180"}
uni_edit_read    {"file": F, "find": "void Foo::Bar(", "context": 3}
uni_edit_replace {"file": F, "old": "int x = 1;", "new": "int x = 2;", "expect_hash": REV}
uni_edit_patch   {"file": F, "expect_hash": REV,
                  "diff": "@@ -130,2 +130,3 @@\n context line\n-old line\n+new line\n+added line\n"}
uni_edit_apply   {"file": F, "expect_hash": REV,
                  "edits": [{"old": "a", "new": "b"}, {"old": "c", "new": "d"}]}
uni_edit_create  {"file": F, "content": "first line\n"}
uni_edit_batch   {"steps": [
                    {"id": "r",  "read":    {"file": F, "lines": "120-180"}},
                    {"id": "w1", "replace": {"file": F, "old": "a", "new": "b", "revision_of": "r"}},
                    {"id": "w2", "patch":   {"file": F, "diff": "@@ ...", "revision_of": "r"}}]}
```

- A read result starts with one JSON line holding `revision`; the lines
  follow as `NUMBER|text`. The `NUMBER|` prefix is not part of the file:
  never put it in `old` or in a diff.
- `old` must match the file exactly once, whitespace included. Copy it from
  the read. If it repeats, add more surrounding text or `occurrence`. A
  multi-line `old` uses `\n` whatever the file's line endings are.
- `truncated: true` means more lines follow: call `uni_edit_read` with only
  `{"continuation": TOKEN}`.
- `uni_edit_batch` is all or nothing per file: every step is checked first
  and each file is written once, so a failing step writes nothing. A read
  step returns only a line count; use `uni_edit_read` when you need to see
  text. `revision_of` names an earlier step on the same file and does not
  limit where the edit lands.
- On an error, do what `next_action` says. `hash_mismatch`: read again and
  use the new revision. `target_not_found`: `old` differs from the file;
  re-read those lines and copy them exactly. `ambiguous_match`: add
  `occurrence`.

In the `json` and `summary` result modes a read is a JSON object instead:
`revision` plus `lines` entries of `{number, text}`.

## CLI

Run one `uni-edit ... --agent` command per shell call. Paths may be relative.

```bash
uni-edit read FILE --lines 120-180 --agent
uni-edit read FILE --find 'literal anchor' --context 3 --agent
uni-edit replace FILE --old 'before' --new 'after' --expect-hash REV --agent
uni-edit patch FILE - --expect-hash REV --agent <<'PATCH'
@@ -130 +130 @@
-before
+after
PATCH
uni-edit apply - --agent <<'EOF'
{"file":"FILE","expect_hash":"REV","edits":[{"type":"replace","old":"a\n","new":"b\n"}]}
EOF
uni-edit create FILE --content-file - --agent <<'EOF'
first line
EOF
uni-edit read --continue TOKEN --agent
```

- Copy `old` from `lines[n].text` of the `--agent` read. Plain `read` output
  prefixes lines with `N:` for display only.
- Always quote the heredoc delimiter (`<<'PATCH'`). Do not stage files with
  `cat >` or `printf >` in the same shell call as a `uni-edit` command.
- For multi-line or quote-heavy text use `patch FILE -`, `apply -`, or
  `--old-file` / `--new-file`, not inline `--old` with `\n`.
- Do not pipe `uni-edit` output into `python` to slice it.

## When something looks wrong

- `git diff` shows garbage on a GBK file: use `uni_edit_diff` or
  `uni-edit diff FILE --agent`; raw `git diff` mis-decodes legacy bytes.
- Unsure which policy applies: `uni_edit_explain` or
  `uni-edit explain FILE --agent`.
- After another tool or a manual edit touched legacy files, check them with
  `uni-edit verify --changed --json` before committing.
- The repository has no `.uni-edit.toml`: uni-edit still works, but nothing
  stops a native tool from saving the file. Be strict about rule 1.

## Reporting

Keep the completion note short: the file, a one-line summary of the change,
and that encoding and line endings were preserved (`ok: true`).

## More detail

[REFERENCE.md](REFERENCE.md) in this directory covers CLI installation and
resolution, repository setup and onboarding, newline policies, shell quoting
and anchors, patch and apply rules, multi-file apply and recovery, result
modes and host limits, and selection tokens. Load it only when a task needs
one of those.
