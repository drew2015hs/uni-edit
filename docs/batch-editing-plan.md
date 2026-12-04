# Batch Editing Implementation Plan (A83, ADR-0068)

Implementation-ready specification. All design decisions are already
made; follow this document mechanically. When something is ambiguous,
fail closed and prefer the behavior of the existing tool it mirrors.

> Amended 2026-12-05 by ADR-0072 (A86). Sections 3 and 4 below describe the
> original v1 and are kept as history. Current behavior: every step is
> planned in memory and each changed file is published once (a failing step
> writes nothing); `revision_of` names an earlier step on the same file and
> carries no line scope; read steps are never truncated; replace steps
> accept `occurrence`; failures add `failed_step`. The "usage shapes" note
> about chaining only onto produced lines no longer applies.

## 1. Goal and non-goals

Goal: one new typed-MCP tool `uni_edit_batch` that runs an ordered step
list (read / replace / patch / create / verify) server-side, threading
revision credentials between steps internally, and returns a single
curated envelope. Model history never sees intermediate reads, hashes,
or proof tokens.

Non-goals (v1): CLI surface, same-file multi-edit candidate compilation,
cross-file atomicity, apply/preview nesting inside a batch, rollback.

## 2. Tool contract (exact)

Registration in `crates/uni-edit-typed/src/lib.rs::dispatch_tool`:

```rust
"uni_edit_batch" => &["steps", "mint_proof", "config"],
```

Arguments:

- `steps` - JSON array, 1..=16 objects, each exactly one step shape below.
- `mint_proof` - optional boolean; when true, the LAST write step (a
  replace or patch) additionally emits one `successor_proof` in the
  response for continued editing after the batch. Ignored (not an error)
  when the batch contains no replace/patch step; adjudication (2026-09-24
  audit round 5): a create-only batch also mints nothing, mirroring the
  single-shot create tool which never emits proofs.
- `config` - optional absolute config path, same semantics as elsewhere.

Step shapes (each object has exactly one verb key plus optional `id`):

```jsonc
{"id": "r1", "read": {"file": "<abs>", "lines": "A-B"}}
{"id": "r2", "read": {"file": "<abs>", "find": "<literal>", "occurrence": 1, "context": 2}}
{"id": "w1", "replace": {"file": "<abs>", "old": "<str>", "new": "<str>",
                          "revision_of": "r1"}}
{"id": "p1", "patch": {"file": "<abs>", "diff": "<unified>", "revision_of": "w1"}}
{"id": "c1", "create": {"file": "<abs>", "content": "<str>",
                         "encoding": "utf-8", "newline": "lf"}}
{"id": "v1", "verify": {"file": "<abs>"}}
```

Usage shapes (field-verified 2026-09-24, first live host batch):

- Editing SEVERAL DIFFERENT locations in one file: reference the READ
  scope and edit them all in ONE `patch` step with multiple hunks - the
  hunks must each lie inside the referenced span.
- Building on what the previous step just WROTE: chain
  `revision_of: "<write-step>"`; its credential covers exactly its
  changed lines, so an anchor on a different untouched line is rejected
  with `successor_proof_out_of_scope` (verified live - the rejection,
  the partial-commit envelope, and the recovery wording all behaved as
  specified).

Rules, all enforced before any execution; violations return the exact
error `invalid_arguments` with a message naming the offending step id:

1. `file` must be absolute. Adjudication (2026-09-24 audit round 5,
   resolving a plan-internal conflict): the mirrored typed tools emit
   `relative_path_rejected` for relative paths, but the batch takes the
   preamble side - every spec-shape violation is one `invalid_arguments`
   error naming the offending step, so nothing executes and no partial
   state is possible.
2. `id` optional but, when present, must be a non-empty string, unique
   across the batch, and match `^[A-Za-z0-9_]{1,32}$`.
3. Write steps (`replace`, `patch`) carry exactly one authorization:
   `revision_of: "<id of an EARLIER step>"` or `expect_hash: "<64 hex>`.
   `revision_of` must reference an earlier read/replace/patch/create
   step (referencing a verify step is invalid).
4. `create` rejects a target that exists (existing create semantics).
5. `steps` length is 1..=16 inclusive.
6. Unknown keys inside a step object are rejected (fail closed, same
   principle as the existing unknown-argument rejection).

## 3. Reference resolution (the security core)

For each referenced step the executor holds a tuple
`(revision, span_start, span_end)`:

- read step: the revision it observed and the line span it returned
  (for `find`, the matched span; for `lines`, the requested window).
- replace/patch step: the post-write revision and its `changed_range`
  lines.
- create step: the post-create revision and lines 1..line_count.

A write authorized by `revision_of` runs the SAME validation the typed
surface applies to a presented successor proof: current file revision
must equal the referenced revision, and the matched anchor must lie
within the referenced span. Implementation approach (mandatory): build
the in-memory proof via the existing successor-proof construction and
immediately consume it through the existing consumption path, so no new
security logic exists; the envelope string simply never leaves the
process. If the existing API shape makes direct reuse awkward, call the
underlying validation functions with the same arguments the proof path
uses - do NOT reimplement matching rules.

## 4. Execution and failure semantics

1. Validate the whole spec (section 2). Invalid = one error envelope,
   nothing executed, exit non-zero.
2. Execute steps strictly in order. Each write step goes through the
   unchanged existing publication pipeline (candidate validation,
   publication, post-write verification).
3. First failing step aborts the remainder. Completed writes stay
   written (per-path atomicity). The envelope reports `ok: false`,
   `completed_steps` (ids, in order), `recovery_required` (abs paths of
   files written before the failure), and a `next_action` mirroring the
   existing apply partial-commit wording.
4. The final envelope passes the existing typed result budget
   (`TYPED_RESULT_BUDGET_BYTES`); oversized = `response_too_large`,
   which for a batch is rejected BEFORE any write executes (preflight
   the worst-case envelope size the same way apply does).

## 5. Response envelope (exact)

Success:

```json
{
  "ok": true,
  "changed": true,
  "steps": [
    {"id": "r1", "kind": "read", "ok": true, "lines": 13},
    {"id": "w1", "kind": "replace", "ok": true,
     "changed_span": {"start": 42, "end": 42}}
  ],
  "files": {"C:/abs/resolved/path": {"revision": "<64 hex>", "changed": true,
                  "resolved_path": "C:/abs/resolved/path"}}
}
```

Adjudication (2026-09-24 audit round 5, resolving the section-6.3 vs
section-5 conflict): each files value additionally echoes `resolved_path`,
per the ADR-0058 rule that path-bearing results echo the resolved target.

- `steps` entries never contain text, old/new fragments, or tokens -
  only id, kind, ok, and for reads the returned line count, for writes
  the changed span line numbers.
- `files` keys are resolved paths; values carry the FINAL revision and
  whether that file changed during the batch.
- With `mint_proof: true` on a batch whose last write step is `w_last`,
  add `"successor_proof": "<uesp1...>"` bound to that write (existing
  emission rules apply: inline-fragment writes yield
  `successor_proof_omitted` with its existing reason instead).

Failure:

```json
{
  "ok": false,
  "error": "<code>",
  "message": "<one line>",
  "completed_steps": ["r1", "w1"],
  "recovery_required": ["C:/abs/path"],
  "next_action": "<mirrors existing apply partial-commit wording>"
}
```

## 6. Implementation map (files and order)

1. `crates/uni-edit-core/src/batch.rs` (new): spec types + full
   validation (section 2) as pure functions returning
   `UeResult<ValidatedSpec>`; reference resolution table; the executor
   that walks steps and calls the existing core operations (read,
   replace publication, patch publication, creation, verify). No new
   file-byte logic anywhere.
2. `crates/uni-edit-core/src/lib.rs`: add `pub mod batch;` in the
   alphabetical module list.
3. `crates/uni-edit-typed/src/lib.rs`:
   - `dispatch_tool` arm for `uni_edit_batch` (allowed args from
     section 2).
   - `tool_batch(args)` helper: parse/validate via core, execute, build
     the section-5 envelope, `with_resolved_path` per file entry.
   - `tool_definitions()`: declare the tool with `steps` as an array
     that DECLARES `items` (A81 lesson: strict hosts reject arrays
     without items; use a loose permissive object schema for a step;
     exact shapes stay validated fail-closed in Rust).
   - Telemetry: the existing `record_call` tap picks the batch up as
     one call automatically; additionally extend `ToolCallEvent` with
     `step_count: Option<usize>` and emit `steps: <count>` when Some.
4. `crates/uni-edit-typed/tests/batch_tool.rs` (new): section 7 cases.

## 7. Acceptance (all must pass; run in this order)

```bash
cargo test --manifest-path crates/Cargo.toml                 # all green
cargo clippy --manifest-path crates/Cargo.toml --all-targets  # 0 warnings
cargo fmt --manifest-path crates/Cargo.toml --all --check     # clean
python scripts/docs_checks.py                                 # passes
python scripts/telemetry_report.py --self-test                # passes
```

Required integration tests in `batch_tool.rs` (drive the real
`uni-edit-mcp` child process, mirroring `telemetry_tap.rs`):

- T1 happy chain: setup file via CLI, then batch [read lines 1-2,
  replace revision_of r1, replace revision_of w1, verify]. Assert ok,
  no intermediate revision strings in the response, step summaries
  with line counts and spans, and the files-map final revision equals
  a follow-up read's revision.
- T2 mint_proof: same batch with `mint_proof: true`; the returned
  `successor_proof` must authorize one more replace through the
  EXISTING `uni_edit_replace` tool (proof + text form).
- T3 fail-closed stop: batch [read, replace OK, replace with anchor
  outside the referenced span]. Assert the third step fails with the
  existing containment failure code, `completed_steps` lists exactly
  the first two ids, `recovery_required` lists the file once, and a
  follow-up read shows step two's write IS present.
- T4 invalid specs execute nothing: for each of [duplicate id, unknown
  revision_of target, forward reference, 17 steps, relative path,
  unknown key in step] assert `invalid_arguments` AND target bytes
  unchanged (compare CLI reads before/after).
- T5 telemetry signature: spawn with `UNI_EDIT_TELEMETRY=ndjson:<dir>`,
  run one batch, clean exit; the log holds exactly one `call` event
  with `tool: uni_edit_batch` and `steps: 3`, and the log text does not
  contain the file's marker content.
- T6 budget guard: a spec whose envelope would exceed the typed budget
  is rejected before any write (file unchanged).

Core unit tests in `batch.rs`: one assert per validation rule in
section 2, reference-resolution tuple correctness, step-cap boundary
(16 ok, 17 rejected).

Definition of done for A83: all commands green, register row flipped to
done with evidence, `EXPECTED_IN_PROGRESS_ISSUES` reset to empty.

## 8. Repo workflow reminders (binding)

- Edit files ONLY through `./uni-edit read --agent` then
  `./uni-edit replace --expect-hash ... --agent` (repo AGENTS.md);
  create new files with `./uni-edit create FILE --content-file - --agent`.
- Commit convention: `feat: <one line> (A83, ADR-0068)`; commit order
  docs -> core -> typed -> tests.
- Update `scripts/docs_checks.py` when adding the A83 register row:
  `range(1, 83)` becomes `range(1, 84)` and
  `EXPECTED_IN_PROGRESS_ISSUES: set[str] = {"A83"}` until done.
- Do not modify any existing edit-path function; if a needed hook is
  missing, add a new function rather than changing existing behavior.
- Watch test-array indexes: adding calls to an integration test shifts
  later assertions; update them deliberately, not by pattern-matching.
