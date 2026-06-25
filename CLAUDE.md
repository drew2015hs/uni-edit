# uni-edit for Claude Code

This repository uses `uni-edit` to preserve encoding, BOM, and line endings.

## Before editing

Run `./uni-edit inspect FILE --json`, then read only the context needed to prove the edit:

```bash
./uni-edit read FILE --lines START-END --json
```

Use full `./uni-edit read FILE --json` only when file-level context is needed or the anchor may not be unique.

## For writing

Use:

```bash
./uni-edit replace ...
./uni-edit apply ...
./uni-edit verify FILE --json
```

Every write must include the `sha256` from the most recent `read` as `--expect-hash` or `expect_hash`.

Do not directly edit managed text files with native write tools or editor saves.

The original agent guidance files for the 2026-06-25 workflow simplification are backed up in `docs/backups/agent-guidance-2026-06-25/`.

If this repository's skills are installed, use `using-uni-edit` before touching files that may have encoding or newline constraints.
