# uni-edit Repository Policy

This repository exists to prevent AI tools from corrupting file bytes while editing mixed-encoding projects.

## Repository ownership

Product Rust lives in `crates/uni-edit-core` (library),
`crates/uni-edit-cli` (the `uni-edit-rs` binary behind the `./uni-edit`
wrapper), and `crates/uni-edit-typed` (the `uni-edit-mcp` typed MCP
stdio server). The Python implementation is a maintainer reference only,
under `reference/python/src/uni_edit`, runnable as `uni-edit-reference`;
never add production behavior there and never invoke the reference from
adapters, hooks, packaging, or CI. `scripts/ownership_checks.py`
enforces this boundary.

## Required workflow

Equivalent MCP path: on an MCP host use the `uni_edit_*` tools the same way -
`uni_edit_read`, then a write with `expect_hash` set to the returned
revision. One `uni_edit_batch` call runs read and write steps together with
revision threading server-side (ADR-0068, ADR-0072): every step is checked
in memory first and each file is written once, so a failing step writes
nothing. A known-anchor edit can be one batch call - [read, replace] - instead
of two round trips. The CLI below remains this repo's default for dogfooding.

Use two calls for a normal existing-file edit:

1. Read the smallest UTF-8 view that proves the edit:
   - use `./uni-edit read FILE --lines START-END --agent` when the target line or range is known;
   - use `./uni-edit read FILE --find 'LITERAL' --agent` when only exact anchor
     text is known; repeated matches require `--occurrence N`;
   - use full `./uni-edit read FILE --agent` only when file-level context is required.
   - if a linear response has `truncated: true` and `continuation`, run
     `./uni-edit read --continue TOKEN --agent`; do not rebuild its path, range,
     config, revision, or limits;
   - for clipped `read --find` context or a complete line that cannot fit,
     follow `next_action` and raise a reported limit only when that context is
     actually required.
2. Run `replace`, `patch`, or `apply` with `--expect-hash` / `expect_hash` set
   to the `revision` from that read and add `--agent`. Use `patch FILE -` for a
   known-position multi-line edit without temporary fragments or JSON escaping.
   A result with `ok: true` has already passed candidate validation and
   post-write verification.

For a new path, do not create a native placeholder. Use one verified
`./uni-edit create FILE --content-file - --agent` call. The parent directory
and reviewed policy must already exist. Creation has no revision and succeeds
only when the target has no directory entry; it never overwrites.

Use explicit `inspect --json` and `verify --json` for diagnostics, audits, or a
reported risk/error, not as routine calls. Re-read after a write before editing
the same file again.

## When to full-read

Use full `read FILE --agent` or several focused windows when:

- `read --find` reports multiple candidates and wider structure is needed to
  choose safely;
- the edit depends on function, class, tag, or section boundaries;
- a focused read reports encoding, BOM, newline, ambiguity, or another risk;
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

Unknown exact anchor:

```bash
./uni-edit read path/to/file --find 'literal anchor' --context 2 --agent
```

Search is exact, case-sensitive, and non-overlapping. It returns the complete
matched line span plus the full-file revision. It never guesses among repeated
matches; refine the literal or select a reported `--occurrence N`.

New file:

```bash
./uni-edit create path/to/new.txt --content-file - --agent <<'EOF'
new content
EOF
```

Single replacement (inline for a short single-line fragment):

```bash
./uni-edit replace path/to/file \
  --old 'before text' \
  --new 'after text' \
  --expect-hash SHA256 \
  --agent
```

Use `--old-file` / `--new-file` staged under `/tmp` for multi-line or
quoting-sensitive fragments:

```bash
./uni-edit replace path/to/file \
  --old-file /tmp/old.txt \
  --new-file /tmp/new.txt \
  --expect-hash SHA256 \
  --agent
```

Known-position unified patch:

```bash
./uni-edit patch path/to/file - --expect-hash SHA256 --agent <<'PATCH'
@@ -10 +10 @@
-before
+after
PATCH
```

The command-line file is authoritative. Use a single-file, zero-fuzz patch;
hunk-only input is allowed, and patch headers never select the target.

Structured edits:

```bash
./uni-edit apply /tmp/edit-spec.json --agent
```

For related existing files under one real config root, use an explicit version
2 spec with one fresh `expect_hash` per file. The batch preflights every target
before the first replacement. Stop on `partial_commit` and inspect each
`recovery_required` path; the operation is atomic per path, not across paths.

## Backup note

The pre-change agent guidance files for the 2026-06-25 workflow simplification are stored under `docs/backups/agent-guidance-2026-06-25/`.

## Rule of thumb

If a file might be legacy, mixed-encoding, BOM-sensitive, or line-ending-sensitive, route it through `uni-edit`. Default to `read --find` or focused line reads; escalate to full reads only when correctness needs broader context.
