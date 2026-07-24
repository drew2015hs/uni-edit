# Phase 1.5 workflow noise reduction

## Status

Accepted (2026-06-18)

## Context

Session `session-c` (consumer-repo-b, after ADR-0003) showed PATH-based CLI resolution working on the first call and GBK edits succeeding. Remaining pain was **workflow noise**, not encoding:

1. Agent invoked `Skill(uni-edit:using-uni-edit)` even though SessionStart already injected the full skill.
2. Agent used native `Write` for `/tmp/consumer_b_edit.json`, triggering PostToolUse `verify` on a non-project path (ambiguous utf-8/gbk).
3. `uni-edit replace --help` was classified as a write Bash command, running `verify --changed` (~8s) and surfacing unrelated repo warnings.
4. SessionStart displayed `uni_edit_tool//uni-edit` (double slash) when `CLAUDE_PLUGIN_ROOT` had a trailing `/`.
5. Agents chain `printf`, `ls`, and `uni-edit` in one Bash call because Claude Code only exposes generic `Bash` / `Write` / `Edit` tools - there is no typed `uni-edit()` surface yet.

## Decision

### Hook fixes (1, 2, 4)

| # | Change | Rationale |
|---|--------|-----------|
| 1 | `is_uni_edit_write_command`: treat `--help` / `-h` as read-only | Help is not a write; avoids slow `verify --changed` |
| 2 | `post-tool-verify` Write/Edit: skip `verify` when `is_managed_file` is false | `/tmp` and other out-of-scope paths are not uni-edit managed targets |
| 4 | `uni_edit_cmd` / Python resolver: strip trailing `/` before joining `/uni-edit` | Cosmetic but reduces agent confusion in SessionStart hint |

### Skill guidance (3, 5)

| # | Change | Rationale |
|---|--------|-----------|
| 3 | Prefer Bash `printf` / heredoc for `/tmp` edit specs; forbid native Write on temp specs | Write triggers PostToolUse on paths outside `.uni-edit.toml` scope |
| 5 | Explicit rule: do **not** call `Skill(uni-edit:using-uni-edit)` when SessionStart already injected the skill | Removes one redundant turn per session |

### Invocation shape (user question: why Bash, not `uni-edit()`)

Phase 1 intentionally uses **hooks + Bash CLI** because Claude Code agents only receive host-native tools. Hooks can deny bad paths but cannot add a first-class `uni-edit` tool to the agent palette.

**Phase 2 MCP** (ADR-0002) is the planned path to typed tools, e.g.:

- `uni_edit_inspect(file)`
- `uni_edit_read(file)`
- `uni_edit_replace(file, old, new, expect_hash)`

MCP changes *how* the allowed write path is invoked; hooks remain the enforcement layer. Until MCP ships, SKILL instructs agents to run **one** `uni-edit <subcommand> ... --json` per Bash call instead of shell-script chains.

## Consequences

- PostToolUse stays `{}` for `uni-edit replace --help` and Write to `/tmp/*`.
- Agents should skip redundant Skill invocation when plugin SessionStart is active.
- SessionStart CLI hint shows a normalized path without `//`.
- Cleaner UX still requires Phase 2 MCP; Phase 1.5 only reduces noise within Bash constraints.



## Amendment (2026-06-19, grill F4)

**Partially superseded by ADR-0007.** Skill guidance item 3 (prefer Bash `printf`/heredoc for `/tmp` edit specs) no longer applies to multi-edit `apply`.

**Current agent priority** (documented in `skills/using-uni-edit/SKILL.md`, Workflow priority):

1. `uni-edit apply -` heredoc
2. `replace` with `--old-file` / `--new-file` (fragments via prior Write or short stdin)
3. Write `/tmp` spec + separate `uni-edit apply` tool call
4. Never chain shell redirects and `uni-edit` in one Bash

Item 3's ban on native Write for `/tmp` is relaxed for split tool calls only; chaining remains forbidden.

## Amendment (2026-07-24, Stage 2 outcome)

ADR-0016 and ADR-0017 removed most routine CLI and context noise without an MCP
transport: the normal path is a focused `read --agent` followed by a compact,
self-verifying write, and SessionStart injects only a small policy summary.
MCP remains a possible typed transport, not a requirement for acceptable UX.

## References

- Session analysis: `session-c`
- ADR-0002 (superseded MCP gate), ADR-0003 (global PATH)
- ADR-0016, ADR-0017, ADR-0020
- `hooks/lib.sh`, `hooks/post-tool-verify`, `skills/using-uni-edit/SKILL.md`