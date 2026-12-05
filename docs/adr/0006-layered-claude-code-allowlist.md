# Layered Claude Code permission allowlist for uni-edit

## Status

Accepted (2026-06-19)

## Context

Session grill (F1) on whether to add `uni-edit` to Claude Code global `permissions.allow`. `Bash(uni-edit *)` auto-approves shell runs but grants **constrained write** capability (`replace`/`apply`), not read-only access. Global allowlist applies to every project; hooks only block Edit/Write when `.uni-edit.toml` exists.

## Decision

Use a **layered allowlist**:

| Scope | File | Allowed uni-edit subcommands |
|-------|------|---------------------------|
| Global | `~/.claude/settings.json` | `inspect`, `read`, `verify` (PATH and `./uni-edit`) |
| Project | `.claude/settings.local.json` | `replace`, `apply` (plus project tools such as `node --check`, `git`, `rg`) |

Do not use `bypassPermissions`. Do not globally allow `replace`/`apply`.

Copy-paste templates: [`docs/claude-code-permissions-template.md`](../claude-code-permissions-template.md) (F11, 2026-06-19).

First consumer project: `consumer-repo-a/.claude/settings.local.json`.

## Consequences

- Read-heavy uni-edit work is quiet across all repos.
- Write subcommands require per-project opt-in.
- Allowlist patterns use `Bash(uni-edit *)` on PATH, not hardcoded `uni_edit_tool` paths (see F6).
- Compound `cat > /tmp` + `uni-edit apply` remains a host permission issue until `apply -` (ADR-0007).

## References

- `docs/claude-code-permissions-template.md` (F11)
- 2026-06-19 agent-workflow friction findings (F1, F11); the file was removed before publication (ADR-0023 amendment)
- Session `session-d` (consumer-repo-a)