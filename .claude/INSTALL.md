# Claude Code plugin install

## Prerequisites

- Claude Code with plugin support (`claude --version`, `/plugin` available)
- Python 3 (hooks and `./uni-edit` use it)

## Install from this repository

### Local development

```bash
claude plugin marketplace add /path/to/uni_edit_tool
claude plugin install uni-edit@uni-edit-dev --scope project
```

Project scope writes `.claude/settings.json` so collaborators on this repo get the same plugin entry.

### From Git

```bash
claude plugin marketplace add your-org/uni_edit_tool
claude plugin install uni-edit@uni-edit-dev --scope project
```

## Put uni-edit on PATH (required for agent Bash)

Claude Code Bash subprocesses do not inherit `$CLAUDE_PLUGIN_ROOT`. Install the CLI once:

```bash
/path/to/uni_edit_tool/scripts/install-cli-path.sh
export PATH="${HOME}/.local/bin:${PATH}"   # add to ~/.zshrc for persistence
uni-edit inspect . --json
```

Re-run after plugin cache version bumps so the symlink targets the newest bundled CLI.

Consumer projects may also ship a `./uni-edit` wrapper in repo root as a fallback.

## Verify

```bash
claude plugin list
claude plugin details uni-edit@uni-edit-dev
which uni-edit
```

Expected: `uni-edit@uni-edit-dev` status **enabled**, hooks **SessionStart / PreToolUse / PostToolUse**.

Inside a Claude Code session, run `/reload-plugins` after updates.

## Notes

- Claude Code auto-loads `hooks/hooks.json`. Do not set `"hooks"` in `.claude-plugin/plugin.json` (duplicate load error).
- Hooks apply in any project that contains `.uni-edit.toml`; projects without it are unaffected.
- The Phase 1 validation prerequisite in ADR-0002 is satisfied. MCP is eligible
  for a separate proposal but is not part of the current roadmap; see ADR-0020
  and `docs/findings/2026-07-23-deep-audit-and-roadmap.md`.
- Agent CLI resolution is documented in `docs/adr/0003-agent-cli-via-global-path.md`.

## CLI resolution by layer

| Layer | Resolution |
|-------|------------|
| Hooks | `$CLAUDE_PLUGIN_ROOT/uni-edit` -> repo `./uni-edit` -> `PATH` |
| Agent Bash | `PATH` (`uni-edit`) -> `./uni-edit` wrapper; SessionStart injects hook-resolved path |
| Install | `scripts/install-cli-path.sh` -> `~/.local/bin/uni-edit` |