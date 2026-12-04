# ADR-0065: Standalone ergonomics repair for create, replace errors, typed next_action, and response shapes

## Status

Accepted (2026-09-18; amended by ADR-0071 on 2026-09-26 and by ADR-0074 on
2026-12-05)

## Context

Two independent MCP field reports (2026-09-18) measured the standalone
experience of `uni-edit-mcp` and the CLI. Five findings survived source
verification:

1. `create` in any directory without `.uni-edit.toml` always failed with
   `concurrent_modification` and rolled the new file back. The planning and
   post-create verification passes both call `discover_config`, but for an
   absent target path it reported the file path itself as `root_dir`, while
   after creation it reported the parent directory. The guard compared the
   two and failed on a healthy workspace.
2. `replace` returned `ambiguous_match` and `target_not_found` with no
   candidate locations, byte counts, or whitespace hints, while `read --find`
   and `resolve_patch` already report locations for the same situation.
3. `next_action` in every typed error response was CLI wording
   (`read --agent`, `--json`, `uni-edit init --scan`), unexecutable from an
   MCP client, with a fallback string unrelated to most error codes.
4. Every typed response carried the full payload JSON twice: once in
   `content[0].text` and once in `structuredContent`. The MCP spec asks for
   a JSON copy in `content` for legacy clients, but the duplication doubled
   every response for every modern client.
5. `resolve_patch` dry-run returned two complete file profiles
   (`before_profile` and `profile` via full `to_map()`), about 4 KB for a
   one-line preview, while the CLI agent projection for the same operation
   already strips them.

## Decision

### discover_config anchors absent targets at their parent (A80/P1)

`discover_config` starts the upward search from the parent directory unless
the start path is itself a directory. The branch never depends on whether the
target exists, so the create-time transition from absent to present cannot
change the discovered root. The concurrent-configuration guard itself stays;
a regression test rewrites `.uni-edit.toml` between the exclusive write and
the validate callback and still expects `concurrent_modification` plus
rollback. `doctor` keeps reporting `failures: ["config"]` in config-less
directories by design.

### replace errors carry the same location context as read (A80/P2)

`compact_match_locations` is promoted to a shared core function used by both
`read --find` and the three replace paths (`structured_edit.rs`,
`quick_replace.rs`, `transactional_apply.rs`). Ambiguous replaces attach
`matches`, `locations` (occurrence, line, column, truncated preview),
`locations_truncated`, and `revision`; misses attach `revision`,
`searched_bytes`, and a whitespace hint when the supplied `old` carries
leading or trailing whitespace. The candidate cap reuses the existing
`read.rs` limit constant rather than a new number. No `uect1` candidate
tokens are minted on the replace side; that stays a find-side facility.

### next_action is split by surface (A80/P3)

`error_next_action` takes a `Surface::Cli` / `Surface::Typed` context. Typed
wording names tools and argument names (`uni_edit_read`, `expect_hash`,
`occurrence`) and never embeds CLI flags; `config_not_found` is the single
exception and explicitly says to run `uni-edit init --scan` in a shell because
the typed surface has no init tool. The generic fallback no longer mentions
`--json`. CLI wording is unchanged, so frozen corpus expectations hold.

### Typed content becomes a one-line summary (A80/P4)

`content[0].text` becomes a fixed one-line summary derived from the payload
(`ok revision=<12 hex> changed=<bool> path=<display_path>`, read responses
append `lines=<n>`, write responses append `candidate_revision` or
`successor_proof=omitted|present`; failures use `error=<code> <message>`).
`structuredContent` is untouched. `UNI_EDIT_TYPED_LEGACY_TEXT=1` restores the
previous full-JSON copy for clients that depend on it. The
`MAX_TYPED_RESULT_BYTES` budget (65 536) is unchanged and still meters the
whole response line.

Measured on Windows x86_64 (debug stdio harness, 20-line read, LF file,
same workspace; the legacy env flag reproduces the pre-change framing
exactly, so both numbers come from one binary):

- Before (UNI_EDIT_TYPED_LEGACY_TEXT=1, byte-identical to the old default):
  4309 response-line bytes; the payload JSON appears twice.
- After (default summary): 2205 response-line bytes (-48.9%);
  `content[0].text` is the single line `ok revision=<12 hex> path=<plain
  path without the \\?\ verbatim prefix> lines=20`.

### resolve_patch previews use the agent projection (A80/P5)

The CLI's `agent_patch_preview` projection is promoted to a shared function.
Typed `resolve_patch` dry-run responses keep `profile_changes`, `diff`,
`resolved_diff`, `evidence`, `candidate_revision`, and resolver-specific
fields, and drop the full `before_profile` / `profile` maps.
`resolve_patch` exists only on the typed surface. Its dry-run uses the same
projection as CLI `patch --agent`; the full profile payload remains available
through CLI `patch --json`. No new verbosity switch is added.

Measured on Windows x86_64 (debug stdio harness, one-line resolved preview,
`@@ -2 +2 @@` over a three-line file): 5254 bytes before, 2306 bytes after
(-56%). The remaining bulk is the resolver-required `evidence`, the
`resolved_diff`/`diff` pair, and the absolute `resolved_path` echo, so the
sub-1-KB estimate from the report holds only on workspaces with short paths.

## Consequences

- Config-less workspaces are usable for create-first flows from both the CLI
  and MCP clients.
- Replace ambiguity no longer forces a re-read to enumerate candidates.
- Typed clients receive actionable, surface-correct recovery wording.
- Response volume for typed clients drops materially for every call; legacy
  clients have an explicit opt-out.
- The `--json` full / `agent` lean projection contract is now uniform across
  `patch`, `apply`, and `resolve_patch`.

## Verification status

All checks (fmt, clippy, tests, corpus, docs) passed on Windows x86_64 only.
The self-hosted remote has no CI runner for `.github/workflows`, so the
Linux and macOS targets remain unverified for A80 until run by hand.

## Amendment (2026-09-26, ADR-0071)

The one-line summary no longer opens with `ok` for a payload that is
`ok: false` without an `error` code (doctor, verify): it opens with
`ok=false` and lists non-empty `failures` and `warnings`. Error summaries
carry `status=<status>` before the message when the payload has one.

## Amendment (2026-12-05, ADR-0074)

The one-line summary is no longer the default. Field sessions showed that
most hosts forward only `content` text, so the summary default delivered no
file text to the model. The summary remains available as
`UNI_EDIT_TYPED_CONTENT=summary` for hosts that forward `structuredContent`;
the default is the single `text` channel, and `UNI_EDIT_TYPED_LEGACY_TEXT=1`
selects the `json` mode.
