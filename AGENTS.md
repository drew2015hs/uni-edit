# uni-edit Repository Policy

This repository exists to prevent AI tools from corrupting file bytes while editing mixed-encoding projects.

## Required workflow

Before editing a text file:

1. Run `./uni-edit inspect FILE --json`
2. Run `./uni-edit read FILE --json`
3. Prepare the edit as `replace` or `apply`
4. Run `./uni-edit verify FILE --json` after the write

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

## Rule of thumb

If a file might be legacy, mixed-encoding, BOM-sensitive, or line-ending-sensitive, route it through `uni-edit`.
