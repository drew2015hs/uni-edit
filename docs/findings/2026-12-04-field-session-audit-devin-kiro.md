# 2026-12-04 Field Session Audit: Devin and Kiro

<!-- docs-status: archived -->

> Method: read-only audit of the opt-in telemetry logs
> (`%LOCALAPPDATA%\uni-edit\telemetry`, 46 process logs, 261 calls) against
> the hosts' own local session stores (Devin `sessions.db`, Kiro
> `sessions/*/messages.jsonl`) on one Windows x86_64 machine, 2026-11-30 to
> 2026-12-04. Every failure below was reproduced against the installed
> build of commit `94866d2` in a scratch directory. Follow-up work is
> registered in the active register starting at A86; the first decision is
> ADR-0072.

## Summary

Telemetry reported 97 Devin calls with 5 errors (2 of them install smoke
tests) and looked healthy. The session stores show that uni-edit was in
practice abandoned on Devin from 2026-12-01 17:06: the user approved direct
writes after two batch failures, and later sessions read GBK sources with
`iconv` instead. Kiro hit the same batch defects but recovered in about two
and a half minutes by falling back to `uni_edit_patch` with `expect_hash`.
No agent wrote a GBK source file outside uni-edit; both real encoding
incidents in the consumer repository happened outside the tool.

## What telemetry could not see

| Observation | Kiro 11-30 | Devin 12-01 (two sessions) |
|---|---|---|
| MCP calls | 36 (24 read, 3 batch, 7 patch, 2 create) | 76 (66 read, 9 batch, 1 create) |
| Server-side errors | 3, all batch | 3 (1 read, 2 batch) |
| Reads cut by the host | 0 | 19 of 66, plus 1 `response_too_large` |
| Tool listing | per-tool lazy load, 1-3 KB each | 12.9 KB pretty-printed, cut near 10 K so `uni_edit_batch` was missing |
| Error echo | 200-350 characters | about 10 KB: the host appends the full tool list to every error |
| Skill body | loaded in full (22 KB) | not loaded: the host returns a pointer for skills this large |
| Recovery | `uni_edit_patch` + `expect_hash`, 7 of 7 | direct Python writes after user approval |
| Afterwards | used uni-edit to the end | 0 further calls; 125 `iconv` reads, 25 scripted writes |

- Devin shows the model roughly the first 9.7 K characters of a tool result
  and spills the rest to a file. A uni-edit read is one line of JSON, so the
  cut lands mid-value and drops the trailing truncation metadata. One
  session ran 13 extra shell commands to unpack spilled reads.
- A later Devin session stopped using `uni_edit_read` after two minutes; its
  reasoning states that the JSON was being cut by the output limit and that
  `iconv` gives cleaner plain text.
- The hand-off episode (16:29-17:06) cost 22 requests, 12.4 M cached input
  tokens and 106 K output tokens. The last 14-step batch (12.5 K output
  tokens) failed with a misleading `successor_proof_stale`.

## Root causes, with reproductions

1. **Batch-internal reads used the agent response budget.** A read step
   returns no text, yet it was limited to 8192 estimated tokens. A truncated
   full-file read left no observed span (`successor_proof_stale`); a
   truncated line range silently shrank the scope
   (`successor_proof_out_of_scope`). The step summary reported `ok: true`
   with the truncated line count and no flag. Any file above roughly
   25-32 KB was affected.
2. **Same-file multi-write batches were not atomic.** `[r, w1(r), w2(w1)]`
   and `[r, w1(r), w2(r)]` both published `w1` and then failed `w2`
   (`partial_commit`).
3. **Span containment added no authority restriction.** A batch step may
   already carry `expect_hash`, which authorizes the whole file; one patch
   step with `expect_hash` edited lines 1 and 20000 in one call. The span
   rule only rejected edits, including unique anchors on find-context lines.
4. **Batch scope matching did not normalize newlines.** An LF multi-line
   `old` matched a CRLF file through `uni_edit_replace` but failed inside a
   batch.
5. **Typed `uni_edit_apply` echoed the hull of its edits.** `changed_range`
   spanned from the first to the last edit, so two edits about 300 lines
   apart returned `response_too_large`; the pre-write estimate also counted
   the payload twice in the default single-copy mode. Only the legacy `spec`
   string form worked.
6. **Read results did not fit capped hosts.** JSON line wrapping costs
   1.8-2.2 times the raw text; `max_bytes: 9500` returned 10,124 characters
   because the token and path were added after budgeting; a 29-32 KB read
   failed with `response_too_large` in legacy-text mode instead of paging;
   truncation metadata followed the lines; the typed continuation hint used
   CLI wording.
7. **The default content channel carried no data.** Without
   `UNI_EDIT_TYPED_LEGACY_TEXT=1` a host that forwards only `content` text
   (Kiro, verified 2026-11-30) received a one-line summary and no file text.
   The setup skill did not mention the variable.
8. **The tool surface was not self-describing.** `steps` and `edits` items
   were bare objects (Kiro wrote `patch` for `diff`), parameters such as
   `lines`, `find`, `old`, `new`, `diff` had no description, descriptions
   used internal labels, and one path sentence was repeated 23 times.
9. **Recovery wording had gaps.** `successor_proof_*`, `response_too_large`,
   `decode_failed` and `encode_failed` fell through to "no automatic
   recovery applies"; unknown-field errors did not list valid fields.
10. **Emitted credentials were unused.** 230 selection tokens were emitted
    and none consumed (9.8% of all response bytes).
11. **Protection gaps.** In a repository without `.uni-edit.toml`,
    `verify --changed` skipped every file and still answered `ok: true`;
    reads carried no signal for U+FFFD damage; a mixed-encoding file failed
    without line numbers; there was no Devin adapter.
12. **Telemetry report defects.** Recovery success was always `n/a` because
    failed events logged the raw path and successful ones the `\\?\`
    verbatim path; batch events carried no status or path.

## Machine note

The clone under audit had `core.autocrlf=true` from the system Git
configuration and no `.gitattributes`, so every tracked text file was CRLF
in the working tree while `.uni-edit.toml` requires LF for `crates/**`,
`tests/**`, `corpus/**` and `*.md`. uni-edit therefore refused to edit its
own sources until the working tree was restored to index bytes with a
clone-local `.git/info/attributes` (`* -text`). The owner chose on
2026-12-05 to commit the same rule as `.gitattributes` (A96, ADR-0079).

## Host confirmation (2026-12-05)

The build of commit `d1761b9` was installed on the audited machine and the
result-channel settings of ADR-0074 were applied: `UNI_EDIT_TYPED_LEGACY_TEXT`
was removed from every host entry and the Devin entry gained
`UNI_EDIT_TYPED_MAX_CONTENT_BYTES=8000`. The checks below were made by an
agent inside one Devin session, through the host's own MCP path. They are
one session on one host, not a usage study. Kiro and the other hosts were
not run.

| Check | In the audit | With the new build |
|---|---|---|
| `uni_edit_doctor` | no channel information | `result_channel` is `text` with `max_content_bytes` 8000 |
| Tool listing | cut before `uni_edit_batch` | the six edit-path tools arrive before the host's cut |
| Read of 600 lines (23.6 KB) | cut by the host near 9.7 K characters, the rest spilled to a file | a 7,618-byte page of 146 lines with its continuation on the first line; the continuation call returned the next page; the host cut nothing |
| Batch of a full read, two replaces 1,090 lines apart (the second chained to the first) and a verify, on a 121 KB GBK/CRLF file | `successor_proof_stale` | `ok: true` in one call; the file still decodes as GBK, keeps its 1,200 CRLF line endings, and differs in those two lines only |
| `uni_edit_apply` with two edits 1,130 lines apart | `response_too_large` | `ok: true` with one `changed_ranges` entry per edit |
| GBK file with one UTF-8 line | `encoding_detection_failed` with no location | the error names line 201 and the encoding the rest of the file has |
| Write with a stale `expect_hash` | not observed | `hash_mismatch` with a `next_action`; the host still appends its tool listing after the error text |
| `using-uni-edit` skill | a 492-character pointer | the 6,433-byte core, inline |

The Devin hook wiring (ADR-0077) was not exercised.
