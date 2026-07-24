# Installing uni-edit support in Codex

If you are working inside this repository, `AGENTS.md` is already enough to establish the policy.

For reusable skill discovery, expose the skill directory to Codex:

```bash
mkdir -p ~/.agents/skills
ln -s /ABS/PATH/TO/uni_edit_tool/skills ~/.agents/skills/uni-edit
```

Restart Codex after creating the symlink.

Once installed, Codex can discover `using-uni-edit`; its compact
`BOOTSTRAP.md` covers routine edits and the full `SKILL.md` provides details on
demand. `AGENTS.md` remains the repository-policy transport.

This integration is guidance-only and does not prove a native-write guard or
post-write hook. Check its artifacts without borrowing another host's hook
status:

```bash
uni-edit doctor --adapter codex --agent
```
