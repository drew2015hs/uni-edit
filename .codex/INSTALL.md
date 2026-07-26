# Installing uni-edit support in Codex

Install the matching native release archive first and put its `bin` directory
on PATH. Codex uses the Rust `uni-edit` executable; Python is not required.

If the current repository contains this project's `AGENTS.md`, its policy
automatically routes managed-file reads and writes through `./uni-edit`.
For reusable discovery in other repositories, link the actual skill directory:

```bash
mkdir -p ~/.agents/skills
ln -s ~/.local/share/uni-edit/skills/using-uni-edit \
  ~/.agents/skills/using-uni-edit
```

For a source checkout, replace the source path with
`/ABS/PATH/TO/uni_edit_tool/skills/using-uni-edit`. Restart Codex after creating
the link.

Codex selects `using-uni-edit` automatically when its description matches a
mixed-encoding, BOM-sensitive, or line-ending-sensitive task; the user does not
need to name the skill on every request. `BOOTSTRAP.md` covers routine work and
`SKILL.md` provides the detailed two-call workflow.

This adapter is guidance-only and does not claim a host-native pre/post hook.
Verify its exact installed capability with:

```bash
uni-edit doctor --adapter codex --agent
```
