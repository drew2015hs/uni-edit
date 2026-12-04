# uni-edit reference

Detail behind [SKILL.md](SKILL.md). Read the section a task needs; the
routine workflow is in the skill itself.

## MCP result modes and host limits

The MCP server returns results in one of three modes, selected per host with
the `UNI_EDIT_TYPED_CONTENT` environment variable in the server entry:

| Mode | What the model receives |
|------|-------------------------|
| `text` (default) | One channel. A read is a JSON metadata line followed by `NUMBER|text` lines; every other result is one compact JSON object |
| `json` | The complete JSON payload in both `content` and `structuredContent` |
| `summary` | The JSON payload in `structuredContent` and a one-line summary in `content`; only for hosts that forward `structuredContent` |

If a line contains control characters or the returned lines mix line
endings, a `text` read falls back to the exact JSON form so nothing is lost.

A read never exceeds the server's result limit. Larger selections come back
with `truncated: true` and a `continuation`; call `uni_edit_read` with only
that value until no continuation is returned. `max_bytes` lowers the limit
for one call. A host that cuts tool results should set
`UNI_EDIT_TYPED_MAX_CONTENT_BYTES` (for example `8000` for a host that shows
about 10,000 characters) so the server pages instead of the host cutting.
`uni_edit_doctor` reports the active mode and limit as `result_channel`.

## MCP batch

`uni_edit_batch` takes 1 to 16 steps. Each step is one verb (`read`,
`replace`, `patch`, `create`, `verify`) holding its fields, plus an optional
`id`. Every step runs in order against the batch's own in-memory state of
each file; only when all steps succeed is each changed file written once.

- A failing step returns `status: not_committed`, `failed_step`, and the
  error; no file has changed. Fix the step and send the whole batch again.
- `partial_commit` can only happen between different files. Each path in
  `recovery_required` was written completely; the others are untouched.
- A `replace` or `patch` step needs `revision_of` (the `id` of an earlier
  step on the same file) or `expect_hash`. Several writes may reference the
  same read step. `revision_of` does not restrict where in the file the edit
  lands; `old` must still match exactly once, or carry `occurrence`.
- A `read` step returns only its line count. To see text, call
  `uni_edit_read` first and then send a batch.

## MCP write results

A write returns `revision` (use it as the next `expect_hash`) and
`changed_range` with the line numbers it produced. The new text is echoed
only for small changes; larger ones carry `text_omitted: true`, and a
multi-edit `uni_edit_apply` lists each edit's lines in `changed_ranges`.

Selection tokens, candidate tokens, and successor proofs are optional
credentials for narrow follow-up edits. They are never required: `revision`
with `expect_hash` always works. `uni_edit_read` returns a `selection_token`
only when called with `mint_token: true`.

## Read limits and continuation (CLI)

Agent limits bound the exact compact UTF-8 stdout, including metadata, JSON
escaping, continuation tokens, and one final LF. When a linear full/`--lines`
response has `truncated: true` and `continuation`, run
`uni-edit read --continue TOKEN --agent`; the opaque `uec2` token already binds
its path, raw revision, remaining range, policy evidence, limits, and compact
budget scope. Do not add a file, config, selection, or limit override, and do
not switch between `--agent` and `--json`. A final page has no token. For
clipped `read --find` optional context or a complete line that cannot fit,
follow `next_action` and raise `--max-bytes` or `--max-tokens` only when the
omitted material is required. Never assemble an anchor from partial output.

Escalate to a full `read FILE --agent` when a repeated `read --find` result
needs wider structural disambiguation, the edit depends on wider structure,
focused output reports a material risk, a prior edit shifted line numbers, or
the task is a broad refactor.

## CLI command

Run the installed native `uni-edit` as a normal shell command. User-side commands
and enforcing hooks require no Python runtime.

Resolution order for **agent Bash** (first match wins):

1. native `uni-edit` on `PATH` (recommended)
2. `./uni-edit` in the consumer project root, only when it is a thin wrapper to the PATH command
3. **Never** invoke `uni-edit-reference` for repository work
4. **Never** hardcode plugin-cache or source-checkout paths
5. **Never** search the filesystem for `uni-edit`

Install a release by extracting the matching native archive and running its
`install.sh` or `install.ps1`. The versioned installer publishes the binary and
adapter assets as one unit and retains explicit offline rollback.

For source development only, build first and link the actual binary:

```bash
cargo build --manifest-path crates/Cargo.toml --release --locked
/path/to/uni_edit_tool/scripts/install-cli-path.sh \
  /path/to/uni_edit_tool/crates/target/release/uni-edit-rs
```

Ensure the selected prefix's `bin` directory is on `PATH` in shells used by the
agent. Hooks resolve the version-matched native binary beside their installed
`share/uni-edit` tree and fail visibly if it is unavailable.

## Consumer repo setup

When the uni-edit plugin is active in a consumer repository, ship these at the **repo root**:

1. **`.uni-edit.toml`** - enables hooks to block native Edit/Write only on
   explicitly managed text. Generate/review a proposal or copy the narrow
   [`docs/consumer-uni-edit.toml`](../../docs/consumer-uni-edit.toml) template;
   wide `defaults.managed = true` is an explicit repository choice.
2. **`./uni-edit`** - thin wrapper to PATH `uni-edit` (see CLI command above).
3. **`.claude/settings.local.json`** - project allowlist for `create`/`replace`/`patch`/`apply` (see permissions template in plugin `docs/`).

Without `.uni-edit.toml`, the skill is soft guidance only; hooks do not intercept native saves.

## Onboarding and diagnostics

For an unconfigured repository, generate a proposal before activating policy:

```bash
uni-edit init --scan
uni-edit config check --config .uni-edit.proposed.toml
uni-edit doctor --adapter claude --agent
```

`init --scan` is intentionally narrow and non-overwriting: it defaults to
`managed = false`, creates exact rules only for risky detected text, and leaves
ambiguous or binary files in manual-review comments. Review the proposal before
renaming or copying it to `.uni-edit.toml`; never treat generated policy as
automatically approved.

Use `uni-edit explain FILE --agent` when a policy decision or encoding risk is
unclear. For ASCII under `encoding = "auto"`, configure UTF-8 explicitly before
inserting non-ASCII content. `explain` diagnoses; it does not migrate bytes.

Newline policies have intentionally different effects:

- `preserve` changes fragment line endings to the dominant style and leaves
  untouched text alone;
- `require-lf`, `require-crlf`, and `require-cr` reject a write until the whole
  file already complies;
- `migrate-lf`, `migrate-crlf`, and `migrate-cr` normalize the complete
  candidate and must be previewed before use.

Short legacy values `lf`, `crlf`, and `cr` mean `require-*`, not migration.

## SessionStart injection

Supported instruction adapters use `BOOTSTRAP.md` as the compact routine-policy
source: Claude/Cursor read it at SessionStart, OpenCode injects it while
registering this skill, and Gemini imports it. Load `using-uni-edit` on demand
when setup, shell quoting, complex anchors, reported risks, or troubleshooting
needs the detailed guidance in this skill. For a routine edit with a known
anchor, follow the bootstrap without loading the full skill.

## Invocation shape

Agents only have generic tools (`Bash`, `Write`, `Edit`). Run **one**
`uni-edit <subcommand> ... --agent` per Bash call for the normal workflow.
`--agent` is compact one-line JSON; reserve `--json` for diagnostics and audits.

Do not combine file-staging redirects (`>`, `>>`, `cat > /tmp/...`) with a
later `uni-edit` command in the same Bash call. The exception is one quoted
heredoc used as stdin for `uni-edit patch FILE -`, `uni-edit apply -`, or
`uni-edit create --content-file -`. Always quote the delimiter, such as
`<<'PATCH'`; the guard rejects unquoted heredocs because shell expansion can
change their content. The MCP tools have no such shell constraint.

## Git and validation chains

Do **not** chain `node --check`, `git add`, `git commit`, and `git push` in one Bash call. Run each step in a **separate** Bash so project allowlist patterns (`Bash(node --check *)`, `Bash(git commit *)`, etc.) match.

```bash
node --check path/to/file.js
```

```bash
git add path/to/file.js && git commit -m "message"
```

```bash
git push origin main
```

`git add` + `git commit` in one Bash is acceptable when both are already allowlisted. Avoid prefixing that chain with `node --check &&` in the same command.

For userscripts and plain JS, use **`node --check path/to/file.js`** after edits. Do **not** stage DOM mock harnesses under `/tmp` (`cat > /tmp/test-*.js` + `node /tmp/...`). Syntax check is read-only and matches project allowlists; mock scripts add compound `cat` permission friction without reliable browser coverage.

## Workflow priority

When choosing how to pass edit content to uni-edit:

1. **New file**: `uni-edit create FILE --content-file - --agent` with one heredoc.
2. **Known-position edit**: `uni-edit patch FILE - --expect-hash REVISION --agent`
   with a hunk-only diff. This avoids JSON escaping and temporary fragments.
3. **Single short literal edit**: `replace` with safely quoted inline values.
4. **Structured multi-edit**: `uni-edit apply - --agent` with one JSON heredoc.
5. **Fragment/spec fallback**: stage UTF-8 files under `/tmp`, then run a
   separate `replace --old-file/--new-file --agent`, `patch FILE PATCH_SOURCE`,
   or `apply SPEC --agent`.
6. **Forbidden**: `cat`/`printf` redirects and `uni-edit` in the **same** Bash command.

Native Write to `/tmp` is acceptable for fragments or specs when split across tool calls (hooks skip verify on non-managed paths).

## Low-noise rules

- Do not full-read a large file only to fetch a revision; focused `read --lines ... --agent` returns it.
- Do not use `inspect --field sha256` as write proof; existing-file writes need a prior `read`.
- Do not run routine `inspect` before a successful focused read.
- Do not repeat `read` for the same unchanged file.
- Do not pipe `uni-edit` output into `python3` for slicing or hash extraction.
- Do not use `apply` for a one-line version bump; use `replace`.
- Do not stage old/new fragment files for a known-position multi-line edit; use
  a hunk-only `patch FILE -`.
- Do not preview every routine local edit; reserve preview for broad edits,
  newline migration, legacy-file review, or user-requested evidence.
- Do not run explicit `verify` after a successful write with `ok: true`; writes verify internally.
- Do not chain validation, git, and uni-edit commands in one Bash call.

## Required workflow (CLI)

For an existing file that may be encoding-sensitive or newline-sensitive:

1. Read the smallest UTF-8 view that proves the edit and returns `revision`:
   `uni-edit read FILE --lines START-END --agent` for local edits, or full
   `read FILE --agent` when file-level context is required.
2. Write with that revision as `expect_hash`:
   `uni-edit replace ... --expect-hash REVISION --agent`,
   `uni-edit patch FILE - --expect-hash REVISION --agent`, or
   `uni-edit apply - --agent` / `apply SPEC --agent`.

For a new path, never make a native placeholder. Run one
`uni-edit create FILE --content-file - --agent` call. The reviewed policy and
parent directory must already exist; creation succeeds only when the target has
no directory entry.

Treat `ok: true` as the completion signal: the write has already passed
candidate preflight, optimistic revision comparison, and post-write
verification. Run detailed `inspect --json` or `verify --json` only when risks,
errors, or an audit need more evidence. Re-read after a write before editing
the same file again.

## Forbidden write paths

Do not use these on managed files:

- native editor save tools
- raw write or edit tools
- `apply_patch`
- `sed -i`
- `perl -pi`
- `python` scripts that reopen the file in text write mode

## Existing-file read proof and expect_hash

Every `replace`, `patch`, and `apply` **must** include `expect_hash` from the most recent
`uni-edit read FILE ... --agent` for that file. The `revision` is the current
SHA-256. A focused read counts as proof because it returns the revision and
exact anchor text. Do not reuse a revision from before any write.

- `inspect --field sha256` is useful for diagnostics, but it is not read proof for writes.
- CLI requires hashes by default. `--no-require-hash` applies only to unmanaged paths; managed policy cannot be overridden.
- Do not rely on allowlist auto-approval as a substitute for read proof.

## Locating text (no python pipes)

Do **not** pipe `uni-edit` into `python3` to slice lines or extract `sha256`.

### Hash

- **Do**: `uni-edit inspect FILE --field sha256` for diagnostics and quick comparisons.
- **Do**: `revision` from `uni-edit read FILE --lines START-END --agent` when a focused read is enough.
- **Do**: `revision` from `uni-edit read FILE --find LITERAL --agent` when only an exact anchor is known.
- **Do**: `revision` from full `uni-edit read FILE --agent` when file-level context is required.
- **Do not**: use an inspect-only hash as `expect_hash` for writes.
- **Do not**: `uni-edit read FILE --field sha256` (`--field` is **inspect-only**)
- **Do not**: `inspect | python3` or any python pipe

### Focused read output shapes

`uni-edit read FILE --lines START-END` is 1-based and inclusive:

| Output | Shape | Use for |
|--------|-------|---------|
| `--agent` | `revision`, `risks`, `lines[]` | Normal agent read proof; selected text appears once |
| `--json` | Full profile plus both `text` and `lines[]` | Detailed diagnostics/backward compatibility |
| Plain stdout | `N:content` like `rg -n` | Human scanning only |

When a structured linear read is limited after making progress, it also returns
`truncated`, `returned`, `total`, `limited_by`, `limits`, `next_line`,
`continuation`, and `next_action`. Continue with:

```bash
uni-edit read --continue TOKEN --agent
```

The token is shell-safe, versioned, stale-safe, and intentionally opaque. It is
not an authorization secret. Content stops before the first line that would
exceed the budget, so every returned `lines[n].text` remains a complete anchor
candidate. No-progress and clipped search-context results omit the token and
explain when to start a fresh higher-budget read.

Example plain stdout:

```text
4:// @version      1.15
```

Example compact output (`read FILE --lines 4-4 --agent`):

```json
{"revision":"...","risks":[],"lines":[{"number":4,"text":"// @version      1.15\n"}]}
```

`read FILE --find LITERAL --agent` searches the same decoded snapshot and
returns the full-file revision plus exact complete line context:

```json
{"revision":"...","risks":[],"matches":1,"selected":{"occurrence":1,"line":4,"column":1,"end_line":4,"end_column":8},"context":{"requested":2,"before":2,"after":2},"lines":[...]}
```

`--find` is exact and case-sensitive: no regex, glob, case folding, Unicode
normalization, or newline normalization. Matches use the same left-to-right,
1-based, non-overlapping occurrence rule as `replace`. Zero matches fail with
`target_not_found`; repeated matches fail with bounded locations and
`ambiguous_match` until the literal is refined or `--occurrence N` is supplied.
The literal must be non-empty, NUL-free, and at most 16 KiB when UTF-8 encoded.
When it begins with `-`, use the attached option form, such as
`--find=--dry-run`. Do not write `--find '--dry-run'`: after shell quote
removal, the CLI parses that separated value as another option.
`--context N` defaults to four lines per side and accepts 0-50.

The complete line span touched by the match is mandatory. Optional context may
be reduced by byte/token limits, but a successful result never omits or
partially returns the match span. For `--agent`, the mandatory check includes
the exact compact metadata and final LF; if that envelope is oversized,
`read_budget_exceeded` reports both content and final-output requirements.
Detailed `--json` retains decoded-content limit semantics.

### Anchor source rules (read before replace or patch)

When building `--old` / `--new` or `--old-file` / `--new-file`:

1. **Do** use `lines[n].text` from `read --lines` or `read --find` `--agent` output (exact text, including trailing newline).
2. **Do** write those bytes to `/tmp/old.txt` via native Write, then `replace --old-file`.
3. **Do not** copy plain stdout `4:// @version...` into an anchor (`4:` is display-only).
4. **Do not** invent line numbers inside JSON `text` - it has no `N:` prefix.
5. **Do not** pass `--old '// line\n'` with `'\n'` in single quotes - Bash keeps backslash-n as two characters; `replace` returns `target_not_found`.

For an exact literal whose line is unknown, use
`read FILE --find 'literal' --agent`. Use `rg -n` only for exploratory regex
search that is not itself the authoritative read proof.

### Writes

`replace`/`apply` require `expect_hash` by default. `patch` is always
revision-bound and should be called with `--expect-hash` from the immediately
preceding read. Managed paths never allow a hashless write.

`create` has no `expect_hash`: it uses OS-exclusive absence proof, complete
candidate preflight, reload, and built-in verify. It rejects every existing
directory entry and never creates parent directories. Under `encoding = auto`,
`--encoding` selects candidate bytes but does not authorize an ambiguous
profile; add an explicit config rule before retrying.

Never add fragmented `python3 -c "..."` entries to permission allowlists.

## Anchor text

- Include enough surrounding lines in `old` to make the anchor unique.
- If `old` still matches multiple times, add `"occurrence": N` (1-based).
- uni-edit rejects ambiguous matches with `ambiguous_match`; it will not guess which match to change.

## Replace pattern

When possible, write the old and new fragments to temporary UTF-8 files and call:

```bash
uni-edit replace path/to/file \
  --old-file /tmp/old.txt \
  --new-file /tmp/new.txt \
  --expect-hash SHA256 \
  --agent
```

## Patch pattern

For a known-position edit, prefer a UTF-8 hunk-only patch from stdin:

```bash
uni-edit patch path/to/file - --expect-hash REVISION --agent <<'PATCH'
@@ -10,2 +10,2 @@
 context
-before
+after
PATCH
```

`PATCH_SOURCE` can also be a UTF-8 file. Hunk-only input omits redundant
`---` / `+++` labels and avoids JSON quoting, repeated target paths, and
temporary old/new fragment files. When headers are present they never select
the target; the CLI `FILE` is authoritative.

Patch is zero-fuzz: coordinates, counts, context, removed lines, hunk order,
and `\ No newline at end of file` must match the read revision exactly. It does
not search for nearby text or ignore whitespace. Multi-file, create/delete,
rename/copy, mode, and binary patches are rejected.

Patch text is UTF-8 even when the target is GBK or UTF-16. Untouched/context
lines keep their exact LF, CRLF, CR, or EOF state; added lines use the effective
newline policy. Use `--dry-run` for broad, migration-sensitive, or
user-requested review. It performs the same revision and candidate checks
without writing.

## Version bump (userscript / package headers)

For a single `// @version` or similar one-line bump, use **`replace` only**. Do **not** create an `apply` spec.

Workflow:

1. Run `uni-edit read FILE --find '// @version' --context 0 --agent`; save
   `revision` and copy `lines[0].text` exactly.
2. If the marker repeats, refine the literal or select the reported
   `--occurrence N`.
3. Use one Bash call:

```bash
uni-edit apply - --agent <<'EOF'
{"file":"path/to/file","expect_hash":"REVISION","edits":[{"type":"replace","old":"// @version      1.15\n","new":"// @version      1.16\n"}]}
EOF
```

The JSON heredoc preserves the trailing newline without fragment staging.

## Temporary edit specs

Prefer `uni-edit apply - --agent` with a heredoc (one Bash, no staging file).
If you must use a file, Write `/tmp/edit-spec.json` in one tool call, then run
`uni-edit apply /tmp/edit-spec.json --agent` separately. Relative target paths
inside a file-backed spec resolve from that spec's directory; paths in
`apply -` resolve from the current working directory. Use an absolute target in
a `/tmp` spec when the repository is elsewhere.

## Apply pattern

For multi-step edits, prefer **stdin** so one Bash call stays allowlist-friendly:

```bash
uni-edit apply - --agent <<'EOF'
{
  "file": "path/to/file",
  "expect_hash": "sha256",
  "edits": [...]
}
EOF
```

For related existing files under one real config root, focused-read every target
and use explicit version 2:

```json
{"version":2,"files":[{"file":"first.txt","expect_hash":"REVISION_1","edits":[...]},{"file":"second.txt","expect_hash":"REVISION_2","edits":[...]}]}
```

The batch validates every target and candidate before its first replacement.
It commits atomically per path, not across paths. Treat `rolled_back` as a
failed operation with no batch candidate left; stop immediately on
`partial_commit` and inspect every `recovery_required` path and reported live
revision. Conditional rollback refuses detected external file versions, but a
userspace compare followed by replace is not kernel compare-and-swap.

Fallbacks (separate tool calls, never chained with redirects in one Bash):

- `uni-edit apply /tmp/edit-spec.json --agent` after native Write to `/tmp/edit-spec.json`
- `uni-edit replace` with `--old-file` / `--new-file` for single edits

For a broad or migration-sensitive spec, run
`uni-edit preview SPEC --agent` (or `apply SPEC --dry-run --agent`) first. It
executes candidate preflight without writing and returns a bounded semantic
diff. If `truncated` is true, raise `--max-diff-lines` only as far as the review
needs.

## After editing

Every `create`, `replace`, `patch`, and `apply` verifies regardless of plain, `--json`,
or `--agent` presentation. If the compact result says `ok: false`, stop and
report the issues. Use explicit `verify FILE --json` only for diagnosis or
independent audit evidence.

Do not run raw `git diff` on legacy-encoded files (for example GBK): Git may
mis-decode bytes and produce misleading output. Use
`uni-edit diff FILE --agent`, which decodes the Git baseline and current bytes
through the effective policy and reports profile-only changes separately.

When reporting completion to the user, keep it short:

- **File**: path
- **Change**: one-line summary
- **Encoding**: `ok` or note from verify (encoding and newline preserved)

## Behavioral rule

If you suspect a direct write might change bytes outside the intended text fragment, stop and route the change through `uni-edit`.