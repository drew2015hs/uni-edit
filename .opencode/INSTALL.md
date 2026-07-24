# Installing uni-edit support in OpenCode

Add this repository as a plugin source in `opencode.json`:

```json
{
  "plugin": ["uni-edit@git+file:///ABS/PATH/TO/uni_edit_tool"]
}
```

Restart OpenCode after updating the config.

The plugin registers the local `skills/` directory and injects only
`skills/using-uni-edit/BOOTSTRAP.md` at session start. The shared source and
wrapped context are each kept below 1,000 UTF-8 bytes; the detailed
`using-uni-edit` skill remains discoverable on demand.

This adapter is guidance-only: it does not install a native-write guard or
post-write hook. Confirm the installed artifacts and exact capability report
with:

```bash
uni-edit doctor --adapter opencode --agent
```
