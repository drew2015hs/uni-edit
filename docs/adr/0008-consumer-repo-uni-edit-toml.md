# Consumer repos must ship `.uni-edit.toml`

## Status

Accepted (2026-06-19)

## Context

Session grill (F12) on mixed native Edit/Write vs uni-edit in `consumer-repo-a` (`session-d`). The uni-edit plugin injects the skill globally, but **hooks only deny Edit/Write when `.uni-edit.toml` exists** at or above the target file (`is_managed_file` in `hooks/lib.sh`).

Without config: soft constraint (skill) only; agents freely used Read/Write/Edit on markdown while routing userscript edits through uni-edit.

## Decision

Consumer repositories that use the uni-edit plugin **must ship a minimal `.uni-edit.toml` at the repo root**.

Use **strategy 1 (wide)** from `docs/claude-code-integration.md`:

- `[defaults]` with `encoding = "auto"` and `newline = "preserve"`
- No `[[rules]]` required for Phase 1 — all `text_like` files under the config root are managed
- Hooks then hard-block native Edit/Write and bash-guard direct shell writes on those paths

Copy-paste template: [`docs/consumer-uni-edit.toml`](../consumer-uni-edit.toml).

Pair with existing consumer wiring (F6, F11):

- `./uni-edit` wrapper
- `.claude/settings.local.json` per [permissions template](../claude-code-permissions-template.md)

First consumer: `consumer-repo-a/.uni-edit.toml` (2026-06-19).

SKILL documents this in **Consumer repo setup**.

## Consequences

- SessionStart skill + hooks align: managed text cannot be saved through native tools.
- Agents must use `uni-edit read` instead of native Read for managed files if they need content (CC `readFileState` is separate; see ADR-0001).
- Repos without the plugin need not add `.uni-edit.toml`.
- Narrow `[[rules]]` glob scoping remains available later without changing this default.

## References

- `docs/findings/2026-06-19-agent-workflow-friction.md` (F12)
- `docs/claude-code-integration.md` (strategy 1, managed-file flow)
- Session `session-d` (consumer-repo-a)