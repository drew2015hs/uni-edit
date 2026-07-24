# uni-edit for Claude Code

This repository uses `uni-edit` to preserve encoding, BOM, and line endings.

## Editing workflow

For an existing file, use one focused read:

```bash
./uni-edit read FILE --lines START-END --agent
./uni-edit read FILE --find 'LITERAL' --context 2 --agent
```

Use `--lines` for known coordinates and exact, case-sensitive `--find` when
only an anchor is known. Repeated literals fail closed until you refine the
anchor or choose a reported `--occurrence N`.

Then make one verified write with the returned `revision`:

```bash
./uni-edit replace ... --expect-hash REVISION --agent
./uni-edit patch FILE - --expect-hash REVISION --agent
./uni-edit apply - --agent
```

For a new path, never use Write to make a placeholder. Create and verify it in
one call:

```bash
./uni-edit create FILE --content-file - --agent
```

Use full `read FILE --agent` only when file-level context is needed or a
repeated search needs structural disambiguation. Every existing-file
`replace`/`patch`/`apply` write
must include the `revision` from the most recent read as `--expect-hash` or
`expect_hash`. For a known-position edit, prefer `patch FILE -` with a
single-file, zero-fuzz hunk-only diff: it avoids temporary fragments and JSON
escaping, and the CLI target remains authoritative. `create` instead requires
an absent target and existing parent.
`ok: true` means built-in verification passed; use explicit `inspect --json`
or `verify --json` only for diagnostics and audits.

If a linear read reports `truncated: true` and `continuation`, run
`uni-edit read --continue TOKEN --agent`; do not reconstruct its path, range,
config, revision, or limits. For clipped `read --find` context or a complete
line that cannot fit, follow `next_action` and raise a reported limit only when
the omitted context is actually required.

Do not directly edit managed text files with native write tools or editor saves.

The original agent guidance files for the 2026-06-25 workflow simplification are backed up in `docs/backups/agent-guidance-2026-06-25/`.

If this repository's skills are installed, use `using-uni-edit` before touching files that may have encoding or newline constraints.
