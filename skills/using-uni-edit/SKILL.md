---
name: using-uni-edit
description: Use when reading or modifying files in repositories that mix encodings, BOMs, or line endings; route file access through the uni-edit CLI instead of native save paths
---

# Using uni-edit

`uni-edit` exists because many coding agents claim to edit one line while their native tool actually rewrites the full file on save.

That is unacceptable for repositories with mixed encodings or mixed line endings.

## Required workflow

For any file that may be encoding-sensitive or newline-sensitive:

1. Inspect the file:
   `./uni-edit inspect FILE --json`
2. Read the UTF-8 view:
   `./uni-edit read FILE --json`
3. Prepare a structured edit:
   `./uni-edit replace ...` or `./uni-edit apply ...`
4. Verify after writing:
   `./uni-edit verify FILE --json`

## Forbidden write paths

Do not use these on managed files:

- native editor save tools
- raw write or edit tools
- `apply_patch`
- `sed -i`
- `perl -pi`
- `python` scripts that reopen the file in text write mode

## Replace pattern

When possible, write the old and new fragments to temporary UTF-8 files and call:

```bash
./uni-edit replace path/to/file \
  --old-file /tmp/old.txt \
  --new-file /tmp/new.txt \
  --expect-hash SHA256 \
  --json
```

## Apply pattern

For multi-step edits, create a JSON spec:

```json
{
  "file": "path/to/file",
  "expect_hash": "sha256-here",
  "edits": [
    {
      "type": "replace",
      "old": "before\n",
      "new": "after\n",
      "occurrence": 1
    }
  ]
}
```

Then run:

```bash
./uni-edit apply /tmp/edit-spec.json --json
```

## Behavioral rule

If you suspect a direct write might change bytes outside the intended text fragment, stop and route the change through `uni-edit`.
