# uni-edit Repository Policy

This repository exists to prevent AI tools from corrupting file bytes while editing mixed-encoding projects.

## Required workflow

Before editing a text file:

1. Run `./uni-edit inspect FILE --json`.
2. Read the smallest UTF-8 view that proves the edit:
   - use `./uni-edit read FILE --lines START-END --json` when the target line or range is known;
   - use `rg -n` to find candidate anchors, then `read --lines` to copy exact anchor text;
   - use full `./uni-edit read FILE --json` only when file-level context is required.
3. Prepare the edit as `replace` or `apply` with `--expect-hash` / `expect_hash` from the most recent `read`.
4. Run `./uni-edit verify FILE --json` after the write.

Keep each file to one inspect, one focused read, one write, and one verify when possible. Re-read after a write before editing the same file again.

## When to full-read

Use full `read FILE --json` or several `read --lines` windows when:

- anchor text may not be unique;
- the edit depends on function, class, tag, or section boundaries;
- `inspect` reports ambiguous encoding, mixed newlines, or another profile issue;
- a previous edit changed line numbers before the target area;
- the task is a broad refactor instead of a local replacement.

## Do not write managed files directly

Do not use native edit or save tools on files that may be affected by encoding or newline preservation.

Avoid:

- raw `Edit` / `Write` tools
- `apply_patch` against managed text files
- `sed -i`
- `perl -pi`
- `python open(..., "w")`
- editor saves that rewrite the whole file

## Preferred commands

Single replacement:

```bash
./uni-edit replace path/to/file \
  --old-file /tmp/old.txt \
  --new-file /tmp/new.txt \
  --expect-hash SHA256 \
  --json
```

Structured edits:

```bash
./uni-edit apply /tmp/edit-spec.json --json
```

## Backup note

The pre-change agent guidance files for the 2026-06-25 workflow simplification are stored under `docs/backups/agent-guidance-2026-06-25/`.

## Rule of thumb

If a file might be legacy, mixed-encoding, BOM-sensitive, or line-ending-sensitive, route it through `uni-edit`. Default to focused reads; escalate to full reads only when correctness needs broader context.
