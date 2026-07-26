# Installing uni-edit support in OpenCode

Install the matching native release archive first and put its `bin` directory
on PATH. OpenCode uses the Rust CLI; Python is not required.

Add the installed adapter tree as a plugin source in `opencode.json`:

```json
{
  "plugin": ["uni-edit@git+file:///ABS/PREFIX/share/uni-edit"]
}
```

For source development, `/ABS/PATH/TO/uni_edit_tool` is also valid after the
native binary has been built. Restart OpenCode after updating the config.

The plugin registers `skills/` and injects only
`skills/using-uni-edit/BOOTSTRAP.md` at session start. The detailed
`using-uni-edit` skill remains discoverable on demand.

This adapter is guidance-only: it does not claim a host-native pre/post hook.
Confirm the version-matched assets and exact capability report with:

```bash
uni-edit doctor --adapter opencode --agent
```
