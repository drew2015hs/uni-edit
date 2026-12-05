# Read --lines output shape

## Status

Accepted (2026-06-19)

## Context

Grill F7 added `read --lines START-END` so agents stop piping `uni-edit` into `python3` for line slices and hash extraction.

Follow-up from session `session-d` (consumer-repo-a):

1. Version bump failed when the agent passed `--old '// @version 1.14\n'` in single quotes; Bash kept `\n` as two literal characters (`target_not_found`).
2. The agent once called `read --field sha256` (`--field` is inspect-only).
3. First `--lines` implementation numbered both plain stdout and JSON `text` with an `N:` prefix. That invites copying `4:// @version...` into `replace` anchors.

We considered a separate `--numbered` flag. Rejected: one `--lines` command with two explicit output shapes is simpler and safer.

## Decision

When `read --lines START-END` is used (1-based, inclusive):

| Output | Line numbers? | Purpose |
|--------|---------------|---------|
| Plain stdout (no `--json`) | Yes: `N:content` per line, like `rg -n` | Human scanning only |
| JSON `text` | **No** - raw file bytes for the slice | Same semantics as full-file `read` `text` |
| JSON `lines[n].text` | `number` is a separate field | **Copy into `replace` / `--old-file` anchors** |

Rules:

- No `--numbered` flag; numbering is always applied to plain stdout when `--lines` is set.
- JSON `text` must never include `N:` prefixes.
- SKILL documents the table, do/don't examples, and a version-bump workflow using `--old-file` / `--new-file`.

## Consequences

- `slice_line_range_entries()` in `core.py` returns raw slice text plus `lines` array.
- `format_numbered_lines()` in `core.py` is used only from `cli.py` for non-JSON stdout.
- Agents must not use plain stdout or JSON `text` as replace anchors when `--lines` was used.
- Closes follow-up friction from session `session-d` after the initial F7 CLI landed.

## References

- 2026-06-19 agent-workflow friction findings (F7, F9); the file was removed before publication (ADR-0023 amendment)
- `skills/using-uni-edit/SKILL.md` (Locating text, Version bump)
- `src/uni_edit/core.py`, `src/uni_edit/cli.py`
- Session `session-d` (consumer-repo-a)