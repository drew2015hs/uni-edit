# Installing uni-edit support in Codex

If you are working inside this repository, `AGENTS.md` is already enough to establish the policy.

For reusable skill discovery, expose the skill directory to Codex:

```bash
mkdir -p ~/.agents/skills
ln -s /ABS/PATH/TO/uni_edit_tool/skills ~/.agents/skills/uni-edit
```

Restart Codex after creating the symlink.

Once installed, Codex can discover `using-uni-edit` and should route managed file edits through `./uni-edit`.
