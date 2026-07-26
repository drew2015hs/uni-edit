# Agent CLI via global PATH

## Status

Superseded (2026-07-27 by ADR-0051)

## Context

Session `session-b` (consumer-repo-b) showed encoding protection working after Phase 1 hook fixes, but the agent still failed the first `uni-edit` Bash call with exit 127. Hooks resolve `$CLAUDE_PLUGIN_ROOT/uni-edit`, yet **Claude Code Bash subprocesses do not inherit `CLAUDE_PLUGIN_ROOT`**. The skill's hook-first resolution order works for hooks, not for agent shell commands.

Fallback behavior was costly: `find /Users/dev`, hardcoded plugin-cache paths, and extra permission prompts.

## Decision

1. **Preferred agent resolution**: `uni-edit` on the user `PATH` (symlink at `~/.local/bin/uni-edit` via `scripts/install-cli-path.sh`).
2. **Consumer project fallback**: `./uni-edit` thin wrapper in repo root (delegates to PATH, then plugin cache).
3. **Hooks unchanged**: `CLAUDE_PLUGIN_ROOT/uni-edit` first inside hook scripts.
4. **SessionStart injection**: append the hook-resolved CLI path so agents see a concrete command even before PATH install.
5. **PostToolUse write detection**: shell fd redirects (`2>/dev/null`, `1>&2`) must not count as file writes when deciding `verify --changed`.

Resolution order by layer:

| Layer | Order |
|-------|--------|
| Hooks | `$CLAUDE_PLUGIN_ROOT/uni-edit` -> repo `./uni-edit` -> `PATH` |
| Agent Bash (documented) | `PATH` (`uni-edit`) -> `./uni-edit` wrapper -> never search disk |
| Install | `scripts/install-cli-path.sh` after plugin install or repo clone |

## Consequences

- One-time `install-cli-path.sh` (plus `PATH` containing `~/.local/bin`) makes `uni-edit inspect ...` work in the first Bash call.
- consumer-repo-b and similar repos ship `./uni-edit` for collaborators who skip global install.
- Plugin cache version bumps require re-running `install-cli-path.sh` (symlink target updates automatically if pointed at cache; reinstall picks newest version).
- ADR-0002 (defer MCP) unchanged; PATH install is orthogonal to Phase 2 MCP.

## Superseding outcome

ADR-0051 keeps PATH as the agent-facing command boundary but replaces the
plugin-cache launcher and unversioned symlink installation. Native archives now
install a version-matched Rust binary and adapter tree; enforcing hooks resolve
that binary or the native PATH command and never dispatch to Python. The
source-only `scripts/install-cli-path.sh` accepts an already-built native binary
and is not the release installer.

## References

- Session analyses: `session-a`, `session-b`
- `docs/claude-code-integration.md` Phase 1 feedback (second pass)
- `.claude/INSTALL.md`