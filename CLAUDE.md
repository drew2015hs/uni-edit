# uni-edit for Claude Code

This repository uses `uni-edit` to preserve encoding, BOM, and line endings.

## Before editing

Run:

```bash
./uni-edit inspect FILE --json
./uni-edit read FILE --json
```

## For writing

Use:

```bash
./uni-edit replace ...
./uni-edit apply ...
./uni-edit verify FILE --json
```

Do not directly edit managed text files with native write tools or editor saves.

If this repository's skills are installed, use `using-uni-edit` before touching files that may have encoding or newline constraints.
