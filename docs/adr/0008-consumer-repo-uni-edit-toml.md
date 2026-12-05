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

## Amendment (2026-07-23, ADR-0019)

The requirement to ship an explicit repository config remains accepted, but the
wide template default is superseded. New consumer configs now use
`defaults.managed = false` and opt reviewed risky paths in with exact rules;
`init --scan` generates a non-activating proposal in that shape. Wide
all-text management remains available only as an explicit repository-owner
choice. Existing wide repositories are not silently migrated.

## References

- 2026-06-19 agent-workflow friction findings (F12); the file was removed before publication (ADR-0023 amendment)
- `docs/claude-code-integration.md` (strategy 1, managed-file flow)
- ADR-0019
- Session `session-d` (consumer-repo-a)