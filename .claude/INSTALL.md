# Claude Code plugin install

## Prerequisites

- Claude Code with plugin support (`claude --version`, `/plugin` available)
- A matching native uni-edit archive installed, with its `bin` directory on PATH
- On Windows, Git Bash for the SessionStart context hook; enforcing pre/post hooks
  call the Rust executable directly

Python is not a user-side prerequisite.

## Install the native runtime

Download the release archive for the current target, verify its sidecar and
`SHA256SUMS`, then run the archive-local installer:

```bash
./install.sh
export PATH="${HOME}/.local/bin:${PATH}"
uni-edit --version
```

On Windows use `.\install.ps1` and add
`%LOCALAPPDATA%\Programs\uni-edit\bin` to PATH. The installer publishes a
version-matched binary and `share/uni-edit` tree and retains older payloads for
explicit offline rollback.

## Install the adapter

From an installed POSIX prefix:

```bash
claude plugin marketplace add "${HOME}/.local/share/uni-edit"
claude plugin install uni-edit@uni-edit-dev --scope project
```

For source development, the repository can be the marketplace after the native
binary has been built:

```bash
cargo build --manifest-path rust-core/Cargo.toml --release --locked
claude plugin marketplace add /path/to/uni_edit_tool
claude plugin install uni-edit@uni-edit-dev --scope project
```

Project scope writes `.claude/settings.json` so collaborators get the same
plugin entry.

## Verify

```bash
claude plugin list
claude plugin details uni-edit@uni-edit-dev
command -v uni-edit
uni-edit doctor --adapter claude --agent
```

Expected: the plugin is enabled; SessionStart, PreToolUse and PostToolUse are
registered; doctor reports no artifact or hook issues. Run
`/reload-plugins` inside Claude Code after adapter updates.

## Runtime boundary

| Layer | Resolution |
|---|---|
| Enforcing hooks | explicit native binary -> version-matched installed binary -> native `uni-edit` on PATH; visible failure if absent |
| SessionStart | same native resolution for the reported CLI path; Git Bash renders bootstrap context on Windows |
| Agent Bash | native `uni-edit` on PATH, optionally a consumer-repo wrapper that delegates only to PATH |
| Upgrade/rollback | archive `install.sh` / `install.ps1`; binary and adapter tree switch together |

Claude Code auto-loads `hooks/hooks.json`. Do not add a duplicate `hooks`
field to `.claude-plugin/plugin.json`. Hooks enforce only paths selected by a
reviewed `.uni-edit.toml`; unconfigured repositories receive guidance only.
No hook invokes Python, imports the reference package, or auto-builds Rust.
