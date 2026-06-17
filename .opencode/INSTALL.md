# Installing uni-edit support in OpenCode

Add this repository as a plugin source in `opencode.json`:

```json
{
  "plugin": ["uni-edit@git+file:///ABS/PATH/TO/uni_edit_tool"]
}
```

Restart OpenCode after updating the config.

The plugin registers the local `skills/` directory and injects the `using-uni-edit` bootstrap context at session start.
