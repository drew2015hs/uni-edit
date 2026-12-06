# Deep audit and staged product roadmap (2026-07-23)

<!-- docs-status: active-register -->

Document status: **active canonical register**. `docs/implementation-plan.md`
mirrors execution; dated findings are archived evidence.

## Executive decision

`uni-edit` solves a real but deliberately narrow problem: AI agents can make a small semantic edit while their native save path rewrites the entire file and changes encoding, BOM, newline distribution, or trailing-newline behavior.

The byte-first core, UTF-8 text view, content anchors, and `expect_hash` are
worth keeping. The audited Stage 1 and Stage 2 hardening work is complete under
ADR-0011 through ADR-0019. S3.0 completed the static-analysis,
packaging/release, and documentation-consistency baseline under ADR-0020 through
ADR-0023. The tool is suitable for explicit-scope repository use,
but its shell hooks remain defense-in-depth guardrails rather than a production
security sandbox.

Release decision:

- legacy/mixed-encoding pilot with explicit rules: **go after Stage 1**;
- broad installation across ordinary UTF-8 repositories: **go with the Stage 2
  narrow default; wide all-text scope remains opt-in**;
- claim that hooks are an unbypassable sandbox: **no-go**;
- MCP, AST-aware edits, and additional adapters: **eligible only for separate,
  demand-backed proposals; completing S3.0 does not approve them**.

## Audit method and baseline

The audit covered:

- CLI and core source;
- configuration and rule matching;
- Claude/Cursor/OpenCode adapters and hooks;
- unit, CLI, hook, and Claude E2E tests;
- isolated reproductions for encoding conversion, corrupted files, shell bypasses, Git path handling, metadata, exit codes, output size, and latency;
- comparison with Git attributes, EditorConfig, and current agent extension surfaces.

Baseline measurements on 2026-07-23:

- 52 unittest cases discovered: 50 passed and 2 Claude E2E cases skipped by default;
- one focused four-command edit emitted 2,816 bytes of JSON;
- SessionStart emitted 13,325 bytes because it injected the full skill;
- current skill size: 12,484 bytes;
- warm CLI `inspect` median: about 66 ms;
- hook medians: about 120 ms for read-only Bash, 196 ms for managed Edit, and 254 ms for a detected Bash write.

S2.2 measurement on the same development tree:

- SessionStart emits 586 bytes instead of 13,325 bytes (95.6% smaller);
- each Pre/PostToolUse entry script invokes one Python decision process, with bundled core calls in-process;
- the focused hook/CLI regression suite passes 48 tests.

Stage 1-2 exit validation on 2026-07-23:

- 105 unittest cases discovered: 102 passed and 3 environment-dependent cases
  skipped by default;
- changed source and CLI tests pass Ruff, the skill validator passes, and
  `verify --changed --agent` reports no byte-profile failures;
- mypy remains at the nine pre-existing `cli.py` errors recorded by A34; the
  two pre-existing test import-order Ruff findings likewise remain Stage 3
  hygiene rather than hidden Stage 2 regressions.

S3.0.1 validation on 2026-07-24:

- repository-wide Ruff passes with one documented, file-scoped E402 exception
  for the zero-install test bootstrap;
- Mypy passes in strict mode across all production source modules;
- the quality workflow runs Ruff, Mypy, and the full unittest discovery suite
  on the supported Python 3.12 floor.

S3.0.2 validation on 2026-07-24:

- Python metadata reads the authoritative `uni_edit.__version__`; four adapter
  manifests are checked mirrors and `uni-edit --version` exposes the value;
- wheel and sdist contents, metadata, stable tag contract, and byte-for-byte
  repeat builds are enforced by a standard-library release checker;
- CI installs the package on Linux, macOS, and Windows at Python 3.12, then
  creates release assets only after all gates pass;
- MIT licensing and ignored build/cache outputs complete the package hygiene
  baseline; package-registry publication remains deliberately manual.

S3.0.3 validation on 2026-07-24:

- one documentation map distinguishes the canonical register, execution mirror,
  ADR decisions, and archived evidence;
- every ADR has an explicit status, satisfied conditional gates have outcomes,
  and later narrow-policy decisions amend the original wide-template decision;
- a standard-library documentation checker validates lifecycle markers, ADR
  continuity/status/references, local links, active issue status, and S3.0
  execution mirrors locally and in CI.

Rust-core hardening validation on 2026-07-26:

- exhaustive one- and two-byte comparison found Python strict `gbk` accepts
  38,303 inputs while WHATWG GBK accepts 2,407 additional inputs; a CP936
  compatibility filter plus a Python-derived mapping digest now fixes the
  boundary without replacing shared mappings;
- the recorded corpus contains 53 scenarios, with 27 read-only cases required
  to match byte-for-byte across Python and Rust, including help, plain/JSON/
  agent presentations, `inspect --field`, and a strict-GBK rejection boundary;
- Rust 1.94.1 is pinned, and Linux/macOS/Windows CI now requires fmt, clippy
  with warnings denied, two Rust unit tests, a locked release build, and the
  differential corpus before package build or tag release;
- the release checker includes `rust-core/Cargo.toml` as a version mirror, and
  documentation discovery excludes generated dependency/build trees.

## Problem register

Statuses are `open`, `in_progress`, `done`, or `accepted`. Priorities are P0 (trust boundary), P1 (required product quality), and P2 (follow-up).

| ID | Priority | Status | Finding | Acceptance evidence |
|---|---|---|---|---|
| A01 | P0 | done | `verify` validates only the current file and explicit rule. Under `auto/preserve`, direct GBK-to-UTF-8 conversion can pass before and after. | Checkout-filtered HEAD/index baselines detect encoding, BOM, newline, trailing-newline, and text-classification changes. |
| A02 | P0 | done | Managed-file detection depends on successful `inspect`; a corrupt/undecodable file becomes unmanaged. | Path policy works without decoding and corrupt managed files fail closed. |
| A03 | P0 | done | Post-verify re-filters failures through the same content-dependent managed check, hiding severe corruption. | Post-verify reports managed decode/profile failures. |
| A04 | P0 | done | Bash guard can be bypassed with `;`, pipes, `cp`, `truncate`, script writes, and other unmodelled commands. | The common bypass regression matrix passes; ADR-0015 explicitly limits the hook to a defense-in-depth guardrail rather than a shell sandbox. |
| A05 | P0 | done | A command containing `uni-edit` can short-circuit Bash checking even when another segment writes directly. | Bypass requires executable-position uni-edit operations in every segment; mixed segments, output redirects, and substitutions are denied. |
| A06 | P0 | done | `replace`/`apply` can target paths outside the configured project root. | Managed writes are root-confined unless a human-only unsafe policy explicitly permits otherwise. |
| A07 | P0 | done | `--no-require-hash` lets an allowlisted agent bypass read proof. | Project policy can make hashes non-overridable; default managed writes cannot opt out. |
| A08 | P0 | done | Unknown TOML keys and unknown edit-spec keys are silently ignored. The repository config itself contains `ewline`. | Strict schema rejects unknown keys and the repository config validates. |
| A09 | P0 | done | `PurePath.match()` treats `**` as non-recursive, contradicting documented glob semantics. | Recursive glob tests cover zero, one, and multiple directory levels. |
| A10 | P0 | done | Write verification happens after replacement; `verified.ok=false` can still return exit code 0 and leave bytes on disk. | Candidate bytes validate before replace; failure is nonzero and original bytes remain. |
| A11 | P0 | done | Expected hash is checked at command load but not immediately before `os.replace`, leaving a TOCTOU window. | Final snapshot comparison detects concurrent edits through the last userspace check before replacement. |
| A12 | P0 | done | Binary/control-like files can be written through the core even when `text_like=false`. | Existing and candidate content with unsafe C0/DEL controls is rejected before writing. |
| A13 | P1 | done | `verify --changed` uses newline-delimited Git text output; quoted/non-ASCII filenames can be skipped. | Git collection uses `-z`, filesystem decoding, and output-safe path rendering. |
| A14 | P1 | done | Managed-only changed-file scope and `--all-files` diagnostics are implemented; successful JSON still emits full profiles. | `verify --changed --agent` emits a compact summary and failures only; detailed JSON remains available for diagnosis. |
| A15 | P1 | accepted | Atomic replacement preserves mode only; inode identity, hardlinks, xattrs, ACLs, flags, and ownership semantics are not fully preserved. | ADR-0014 narrows the guarantee: mode, owner/group, and available xattrs are preserved; hardlinks/flags are rejected; inode, timestamps, ACLs, and unavailable xattr APIs remain outside the guarantee. |
| A16 | P1 | done | Full skill injection costs roughly 3k model tokens at startup/clear/compact and is duplicated by plugin skill discovery. | ADR-0017 reduced SessionStart to a 586-byte literal; ADR-0033 later replaced adapter copies with one 662-byte shared bootstrap while retaining the sub-1KB context budget and on-demand skill. |
| A17 | P1 | done | Required `inspect -> read -> write -> verify` repeats profile loading and verification already embedded in JSON writes. | Normal local edit is a focused `read --agent` followed by a verified `replace`/`patch`/`apply --agent`; inspect and verify are diagnostic. |
| A18 | P1 | done | `read --lines --json` duplicates content in `text` and `lines[].text`; write responses echo full profile and matched text. | Agent format returns only revision, risk flags, selected lines, and a compact verified result; detailed JSON remains backward compatible. |
| A19 | P1 | done | Hook implementation starts multiple Bash/Python/CLI processes per tool call. | Each entry hook invokes one Python decision process; bundled policy and verification APIs run in-process, with CLI fallback only when the bundle cannot be imported. |
| A20 | P1 | done | Missing `--old-file` and some filesystem failures escape as Python tracebacks instead of structured errors. | Parser, missing fragment/spec, and expected filesystem failures return stable error JSON and nonzero status. |
| A21 | P1 | done | ASCII files under `encoding=auto` are decoded as ASCII and cannot accept new Unicode text. | `explain` recommends an explicit UTF-8 rule before non-ASCII edits and never performs an implicit conversion. |
| A22 | P1 | done | Configured newline semantics are ambiguous: local writes normalize inserted text but do not make an existing mixed file comply. | `preserve`, `require-*`, and `migrate-*` have distinct verified behavior; legacy short values alias to require, never migrate. |
| A23 | P1 | done | Apply aliases/defaults and ignored fields can hide spec typos; multi-edit offset semantics are underdocumented. | Versioned strict spec schema and clear sequential-edit semantics. |
| A24 | P1 | done | Spec-relative file paths resolve against process CWD rather than the spec directory. | File-backed specs resolve from the spec directory; stdin specs resolve from CWD, with CLI regression coverage. |
| A25 | P1 | done | There is no dry-run, decoded diff, or preview for legacy files. | `preview`/`apply --dry-run` run candidate preflight without writes; `diff` decodes the checkout-filtered Git baseline and current bytes, with bounded output. |
| A26 | P1 | done | No `init --scan`, `doctor`, `config check`, or `explain FILE`; onboarding relies on copying templates. | Proposal generation, strict/reachability validation, policy explanation, and environment/adapter health checks have CLI coverage. |
| A27 | P1 | done | Wide consumer defaults make every text file pay the legacy workflow cost. | Consumer templates default to `managed = false`, proposal/exact-risk rules opt paths in, and wide mode is documented as an explicit repository choice. |
| A28 | P1 | done | Claude E2E deny tests reset the target before asserting unchanged; success did not require the self-verifying agent workflow. | Deny assertions observe actual bytes without resetting fixtures; success requires `read --agent` plus `replace`/`patch`/`apply --agent`. |
| A29 | P1 | done | Windows hook runner silently succeeds when Bash is unavailable; adapter enforcement levels differ. | Missing Git Bash exits nonzero; docs and `doctor` report `hard_guardrail`, `guidance_only`, or `unavailable`, with the full Claude hook bundle checked. |
| A30 | P2 | open | Supported encodings omit GB18030, Big5, Shift-JIS, and common legacy Western code pages. | Add only from validated consumer demand with round-trip fixtures. |
| A31 | P2 | done | UTF-16-without-BOM detection was a narrow NUL heuristic with no confidence/explanation model. | ADR-0024: profiles expose confidence, explicit-rule requirement, and structured evidence; seeded endian fuzz coverage passes; probable and ambiguous auto detections reject writes until configured. |
| A32 | P2 | done | No file-size/token guard prevented accidental full reads of very large files. | ADR-0025: agent reads default to bounded UTF-8 content, truncate only at complete-line boundaries, and expose configurable limits plus actionable continuation metadata without changing small-output shape. |
| A33 | P2 | done | The project lacked CI, a tag contract, licensing, clean packaging, and an authoritative version. | ADR-0022: pinned builds, MIT metadata, checked version mirrors, three-platform install smoke, reproducible wheel/sdist validation, and gated tag releases pass. |
| A34 | P2 | done | Static checks were not clean: Mypy reported source errors and Ruff reported the intentional test bootstrap import order. | ADR-0021: repository-wide Ruff, strict Mypy, focused renderer regression, and the Python 3.12 quality CI job pass. |
| A35 | P2 | done | Documentation contained stale decisions, including pre-stdin spec-staging terminology and contradictory backlog status. | ADR-0023: one canonical register, explicit archive/supersession markers, resolved local links, and CI-enforced documentation checks agree. |
| A36 | P1 | done | Creating a managed file requires an unsafe native placeholder before `uni-edit` can obtain a revision. | ADR-0027: `create` preflights the complete rule-driven candidate, wins absence with exclusive OS creation, reloads and verifies the result, and refuses collisions, races, ambiguous auto encoding, and policy conflicts without overwriting an existing directory entry. |
| A37 | P1 | done | Existing-file edits still require literal fragments, temporary old/new files, or a tool-specific JSON spec. | ADR-0028: `patch FILE PATCH_SOURCE` accepts UTF-8 single-file or hunk-only diffs, binds every write to the read revision and CLI target, applies with zero fuzz, preserves target encoding/newline/EOF semantics, and offers the same preflight as a non-writing dry-run. |
| A38 | P1 | done | When only an anchor is known, agents must run `rg`, translate line numbers, and then issue a focused read. | ADR-0029: `read --find` performs exact decoded-view literal search, returns bounded context plus the raw full-file revision, fails closed on zero/repeated matches, preserves the complete match span under byte/token budgets, and scans only bounded selected-window line spans with shared CR/LF semantics. |
| A39 | P1 | done | Truncated reads expose a next line but require callers to reconstruct the path, range, revision, and limits manually. | ADR-0030: progressing linear truncations return a versioned shell-safe continuation bound to canonical path, raw revision, remaining actual range, semantic effective policy, config mode, and budgets; malformed, oversized, stale, path-drifted, or policy-drifted tokens fail closed. |
| A40 | P1 | done | Agent read budgets counted decoded content but omitted JSON objects, escaping, metadata, continuation tokens, and the final newline; actual stdout could exceed the advertised limit. | ADR-0031: agent limits now measure the exact compact UTF-8 stdout plus one LF, select a maximal complete-line prefix, fail explicitly on fixed/mandatory envelopes, preserve JSON content semantics, and bind `uec2` continuations to their compact/content budget scope. |
| A41 | P2 | done | Cross-file work had no all-preflight operation or conditional rollback after a mid-commit failure. | ADR-0032: explicit version 2 batches preflight every same-config existing target and candidate, stage forward/rollback images before one barrier, commit atomically per path, reverse-roll back only proven candidate versions, preserve detected external changes, and report committed/rolled-back/partial states without claiming cross-path or crash atomicity. |
| A42 | P1 | done | OpenCode injects the full skill on every session, and adapter doctor checks reuse Claude artifacts for unrelated hosts. | ADR-0033: a 662-byte shared bootstrap feeds SessionStart/OpenCode/Gemini while the full skill stays on demand; doctor now checks each host's own artifacts/runtime and only complete Claude reports write/post-verify hard guardrails. |
| A43 | P0 | done | Rust delegated GBK decoding directly to WHATWG-aligned `encoding_rs`, accepting 2,407 byte sequences rejected by the Python strict `gbk` oracle. | ADR-0038: a CP936 grammar/unassigned-range filter rejects the strict superset; exhaustive 1/2-byte tests accept exactly 38,303 inputs and match the Python-derived SHA-256 mapping digest. |
| A44 | P1 | done | Rust lacked read-only help and `inspect --field`; plain `inspect`, `policy`, and `config check` rendered pretty JSON instead of the Python CLI contract. | ADR-0038: help plus plain/JSON/agent and field projections match byte-for-byte in five new recorded scenarios; the Rust differential slice grows from 22 to 27 cases. |
| A45 | P1 | done | Rust could be skipped, had no unit tests or pinned toolchain, and was absent from fmt/clippy/release gates and the authoritative version check. | ADR-0038: Rust 1.94.1 is pinned; three-platform CI requires fmt, clippy `-D warnings`, two unit tests, locked release build, and differential replay; build/release depend on that job and Cargo version is checked. |
| A46 | P2 | done | Documentation checks traversed generated dependency/build trees such as `.opencode/node_modules`, causing unrelated local link failures. | Generated `node_modules`, Rust `target`, and Python cache trees are excluded with a regression test while repository-authored Markdown remains checked. |
| A47 | P2 | done | README developer instructions named undeclared pytest, showed temp files for the short replace path, and omitted Rust quality/version gates. | README now uses unittest discovery, inline short replacement, locked Rust commands, current corpus counts, pinned toolchain, and the Cargo version mirror. |
| A48 | P0 | done | The language-independent write corpus can validate basic final bytes but cannot prove complete workspace state, raw invalid stdin, metadata/link behavior, artifact cleanup, or the public write presentation matrix. | ADR-0040: the backward-compatible runner now proves exact workspace manifests, raw stdin, modes/links, cleanup and public presentations; 79 subprocess cases plus four portable vector suites preserve Python as the migration oracle while low-level failures remain implementation-local. |
| A49 | P1 | done | Rust omitted `explain`, `verify`, `diff`, `doctor`, `preview`, Git baselines, and their full presentation/help surfaces. | Native diagnostic, Git, preview, help, plain/JSON/agent, and structured-error surfaces now pass their unit, integration, and permanent corpus gates without Python fallback. |
| A50 | P0 | done | Rust lacked a candidate builder, metadata-aware staging, optimistic snapshot barrier, atomic writer, post-write verification, and `replace`. | ADR-0044/0045: immutable candidates and one fault-injected fail-closed publisher now preserve policy/metadata, report cleanup or committed-unverified states, and pass all replace cases. |
| A51 | P0 | done | Rust lacked exclusive `create` and proposal-first `init`. | ADR-0046/0047: absence-proof creation, conditional cleanup/recovery, bounded symlink-safe scanning, and deterministic non-overwriting proposals pass all create/init cases. |
| A52 | P0 | done | Rust lacked an owned zero-fuzz unified diff parser and `patch`. | ADR-0048: the bounded strict parser, exact newline/EOF application model, authoritative target routing, shared publisher, vectors, and all patch presentations now pass. |
| A53 | P0 | done | Rust lacked structured edits, versioned apply schemas, all-target preflight, staged commit, conditional rollback, and partial recovery reporting. | ADR-0044/0049: native v1/v2 apply now owns the complete edit engine and recoverable batch coordinator, passes deterministic boundary faults, and matches all 7 apply corpus cases. |
| A54 | P1 | done | Rust could not pass the full public corpus or certify every advertised command on the release matrix. | ADR-0050: all 80 cases, locked quality/release checks, installed-native smoke, malformed-input isolation, exact host skips, and performance/output budgets are mandatory on Linux, macOS, and Windows. |
| A55 | P1 | done | Installed `uni-edit` still resolves to the Python launcher and release artifacts do not provide the complete native product. | ADR-0051: four native-host targets, deterministic checksummed archives, versioned install/rollback, Python-free CLI/adapter/hook smoke, the explicit `uni-edit-reference` oracle, and the fail-closed Rust default cutover in af37df9 close the distribution boundary without fallback. |
| A56 | P0 | done | Native existing-file publication reopens the prepared Windows staging file read-only before the second `sync_all`, so `replace`, `patch`, and `apply` fail with access denied. | ADR-0052/W1: retain a writable Windows handle for the post-metadata flush; real Windows writes publish exact verified bytes and leave no staging artifact. |
| A57 | P1 | done | Rust continuation tokens encode canonical Windows paths but the decoder accepts only POSIX slash-rooted paths, so emitted tokens reject themselves. | ADR-0053/W2: native absolute-path validation accepts emitted Windows paths while traversal, drift, malformed payloads, and scope/policy mismatches still fail closed. |
| A58 | P1 | done | Native doctor treats Windows environment-variable names as case-sensitive and can miss Git or Bash when the process exposes `Path` or mixed-case `PATHEXT`. | ADR-0053/W2: platform-aware environment lookup and mixed-case regression fixtures make real Windows doctor evidence truthful. |
| A59 | P1 | done | Standalone and shipped-archive installed-native certification restrict child `PATH` correctly but launch only `uni-edit.exe`, which can fail in the Python Windows process-creation boundary before the copied product starts. | ADR-0053/W3: invoke the absolute installed copy in both harnesses while preserving the isolated child environment; functional, adapter, hook, and performance smoke pass. |
| A60 | P1 | done | Windows creation compares handle metadata captured before close with a post-close path snapshot; delayed timestamp finalization can cause false concurrent modification, and the Python reference treats creation time as change time. | ADR-0052/W1: rebaseline successful Windows creation after close, retain identity/byte ownership checks, and align the reference without weakening Unix semantics. |
| A61 | P2 | done | Rust integration tests hardcode POSIX absolute paths and one Git fixture uses a newline-bearing filename illegal on Windows, creating false product failures. | ADR-0053/W3: host-native absolute fixtures and capability-scoped filename coverage let the complete Windows suite test equivalent behavior. |
| A62 | P2 | done | Manual Windows installation guidance runs a bare executable even though `install.ps1` deliberately does not update `PATH`. | ADR-0053/W3: the immediate verification command uses the default absolute install path and optional PATH guidance is explicit. |
| A63 | P1 | done | Stable Windows Rust builds were blocked by nightly-only `std::os::windows::fs::MetadataExt` handle methods. | The preceding dedicated Windows-only commit uses target-scoped `windows-sys` handle queries; locked Windows build and snapshot tests remain the regression gate. |
| A64 | P1 | done | The agent ergonomics roadmap is a prioritized proposal without a frozen typed contract, proof taxonomy, transport-independent limits, or a reproducible measurement baseline, so typed transport could start without targets and ergonomics claims would be unverifiable. | ADR-0054/E0: on 2026-09-11 the contract fixture, limits, typed budgets, eight representative workflows, and the reproducible measurement harness landed in `corpus/typed_contract.json` and the Rust product test tree; no transport, token, or proof code was added. |
| A65 | P0 | done | `rust-core/` and `src/uni_edit/` present peer top-level implementations although the installed product is Rust-only, so product work can land in the Python reference tree or restore an accidental Python backend. | ADR-0055/E0-R: on 2026-09-11 the product moved to `crates/uni-edit-core` + `crates/uni-edit-cli`, the reference to `reference/python`, `scripts/ownership_checks.py` enforces the boundary, CI names native-product and reference-package roles, and the full Rust/Python/corpus/docs gates stayed green after relocation. |

| A66 | P1 | done | The agent path still requires shell quoting, heredocs, and manual revision handling between structured reads and writes, so typed transport could not start until the E0 contract and E0-R ownership gate passed. | ADR-0056/E1: on 2026-09-11 the typed surface landed as a stateless MCP JSON-RPC stdio server in `crates/uni-edit-typed` over a shared CLI presentation layer; conformance tests prove byte-identical results and error taxonomy, native archives ship and smoke the server Python-free, and the CLI stayed byte-identical. |
| A67 | P1 | done | Context-dependent edits still require copying old text, coordinates, and trailing-newline state between the read and the write, which is exactly the friction the E0 contract budgets at two calls. | ADR-0057/E2: on 2026-09-11 `uest1` selection tokens landed in the core with the continuation-token envelope, typed reads emit them for complete selections, and typed token replacement compiles through the strict replace pipeline; the tampered/malformed/cross-path/replay/policy-drift matrix fails closed in tests. |
| A68 | P1 | done | Typed MCP resolved relative `file`/`config`/apply-spec paths against the server process CWD, so hosts that spawn `uni-edit-mcp` outside the consumer workspace (and agents whose working directory jumps) could silently open or edit the wrong file; ADR-0056 never defined a path contract. | ADR-0058/E1.1: on 2026-09-12 the typed surface rejects relative paths with `relative_path_rejected`, requires absolute tool and apply-spec targets, echoes `resolved_path` on success, keeps CLI relative behavior unchanged, and conformance covers the reject matrix. |
| A69 | P1 | done | E0–E2 landed with residual honesty gaps: stale `rust-core/` baseline note, thin selection-token fail-closed/encoding coverage, handshake-only typed smoke, incomplete ownership forbid of typed/MCP under `reference/`, and roadmap wording that still required deferred `uest1` fields. | E2.1 hardening on 2026-09-12: ADR-0057/0054 and roadmap document the deferred discrete bindings; typed/core tests thicken emission, encoding/EOF, oversized, and pure policy-drift cases; `ownership_checks` forbids typed/MCP under `reference/`; `certify_typed` exercises absolute read→replace and relative reject; docs and AGENTS.md align with the typed product surface. Package rename and plugin-shipped `mcpServers` remain deferred. |
| A70 | P1 | done | After a verified write, agents must mechanically re-read before the next edit even when they already hold the exact post-write text uni-edit just published; a bare revision hash is weaker than a scoped successor proof and a pre-write `uest1` token goes stale on the new revision. | E3 landed 2026-09-12: `uesp1` successor proofs emit on verified replace with additive `changed_range`; typed replace consumes `successor_proof`+`text` for in-scope write-then-write without a middle read; fail-closed invalid/stale/too_large/replay/out-of-scope; compact config-root-relative path + base64url digests keep proofs ≤512 bytes on Windows. Full-file reuse and patch/apply consumption remain deferred. |
| A71 | P1 | done | Several related edits in one already-observed file still force a chain of replaces or an opaque legacy apply JSON string; apply cannot consume selection tokens, compiles edits sequentially on mutating text, and lacks overlap/mixed-revision preflight for the natural one-read multi-edit commit path. | E4.0 landed 2026-09-12: typed `uni_edit_apply` accepts `file`+`edits` beside legacy `spec`; non-overlapping `{selection_token,text}` and optional `{old,new}` compile against one immutable snapshot into one `PreparedCandidate`/publish/verify; overlap/duplicate/mixed-revision fail closed; agent apply projects `changed_range`+`successor_proof` with unioned prior scope. Successor-proof apply consumption, strict hunks, and zero-width insert/delete sugar remain later E4 slices. |
| A72 | P1 | done | E4.0 transactional apply emits successor proofs but cannot consume `successor_proof` inside typed apply edits, so write-then-multi-edit still falls back to replace chains or a middle read when continuing from a prior verified scope. | E4.1 landed 2026-09-12: typed transactional apply accepts exclusive `{successor_proof,text}` whole-scope edits (alone or mixed with E4.0 shapes) against one immutable snapshot; ADR-0059 path/policy/revision/scope checks fail closed before write; preview shares the compiler without minting successor fields; agent apply still emits `changed_range`+`successor_proof`. Strict hunks and zero-width sugar remain later E4 slices. |
| A73 | P1 | done | Agents still fall back to a separate `uni_edit_patch` call or opaque legacy apply when a multi-edit commit needs strict unified-diff hunks beside selection-token or successor-proof edits in one already-observed file. | E4.2 landed 2026-09-12: typed transactional apply accepts exclusive `{patch}` edits (alone or mixed with E4.0/E4.1 shapes) that compile strict unified-diff hunks onto one immutable snapshot; top-level `expect_hash` binds patch revision; overlap/stale hash/invalid patch fail closed before write; preview shares the compiler without minting successor fields. Zero-width insert/delete sugar and full-file observation reuse remain later E4 slices. |
| A74 | P1 | done | Agents still cannot express an observed caret insert or exact-selection delete through typed transactional apply without falling back to patch hunks or inventing unbound offsets; ADR-0057 rejected empty selection text. | E4.3 landed 2026-09-12: `uest1` mint/validate allow empty selection text only for line-anchored carets; typed read mints carets only via explicit `insert_before`; transactional apply accepts caret insert and empty-`text` delete; unique empty-`old` and bogus empty non-caret fail closed; preview shares the compiler without minting successor fields. Full-file observation reuse is promoted as E4.4. |
| A75 | P1 | done | After narrow E3/E4.1 scopes, agents still cannot reuse a true full-file observation as a selection token or successor proof without a fresh read, and oversized full-file proofs risk silent omission instead of fail-closed `successor_proof_too_large`. | E4.4 landed 2026-09-12 under ADR-0060: typed reads mint full-file `uest1` only for true whole-file observations (truncated text-path reads never invent full-file authority); verified writes may emit full-file `prior_scope`/`uesp1` within the 512-byte budget and fail closed with `successor_proof_too_large` rather than truncate/silent omit; consumable by replace and transactional apply; preview still does not mint proofs. Destination E4.0–E4.4 complete; CLI v1/v2 and cross-file atomicity remain outside E4. |
| A76 | P1 | done | Exact unique edits that are fully specified before reading still require an agent-supplied `expect_hash` or selection/successor proof; `--no-require-hash` is unmanaged-only and does not express policy opt-in for low-risk UTF-8/ASCII paths. | E5 landed 2026-09-13 under ADR-0061: policy key `quick_replace` (default false); typed `uni_edit_replace` may omit `expect_hash` only when the resolved rule opts in and the profile is low-risk; unique exact match still loads/snapshots/publishes/verifies; `explain` reports availability; non-opt-in and risky profiles fail with `quick_replace_not_allowed`. E6/E7 remain separate promotions. |
| A77 | P1 | done | Slightly stale unified-diff proposals whose intended hunk only shifted because unrelated lines were inserted nearby still fail zero-fuzz `patch`; softening `apply_unified_patch` would break the strict committer. | E6.0 landed 2026-09-12 under ADR-0062 as resolve-only; E6.1 landed 2026-09-13 with same-snapshot resolve→preview/commit (`commit`/`dry_run`) reusing the strict patch publication path on one immutable snapshot; ambiguity/zero/oversized/stale never write; `patch` stays zero-fuzz; no `uect1` yet (E7). Destination E6 complete. |
| A78 | P1 | done | Ambiguous find and patch-resolver matches still force agents to copy occurrence numbers (and often revision/old text) into a follow-up replace; E6 returns only structural locations. | E7.0 landed 2026-09-13 under ADR-0063 for `uect1` mint/emit/replace-consume; E7.1 landed 2026-09-13 with exact find-side narrowing and `TxEdit::CandidateToken` transactional apply/preview; destination E7 complete; residual backlog A30/S3.2 only. |
| A79 | P1 | done | The full repair and cross-platform acceptance pass over E0–E7 (commit range 340ea0d..eae1c03) found fifteen defects F01–F15 plus completion gaps: non-Windows build failure (cfg visibility), transactional old/new edits bypassing revision validation, token/proof span re-location corrupting overlapping repeated selections, successor proofs widening over unobserved content, a weaker transactional patch compiler, multi-byte panics in E7, resolver guessing pure-insert locations and returning non-applicable diffs, proof overflow mislabeling verified writes as recovery, mint dropping explicit config, the frozen typed result budget unenforced, quick replace newline-normalized fallback, LF-only `within_lines`, continuation reads minting no token, and ownership checks missing reference-path execution. | Landed 2026-09-13 under ADR-0064: snapshot-span replacement via `EditSpan`, mapped successor scopes with explicit `successor_proof_omitted`, revision-bound old/new transactional edits, full-strictness `compile_hunk_spans`, char-boundary-safe line/column plus byte-exact narrowing with full-span `within_lines`, revision-bound pure-insert resolve with whole-diff strict validation, pre-write typed result budget enforcement (`response_too_large`), exact-only quick replace, continuation-derived selection tokens, reference-path ownership checks, and host-portable token masking in the corpus. Regression tests are named F01–F15 and typed call budgets are measured over real stdio; four-target evidence lives in CI `native-product`. A follow-up verification round (R01–R10, same ADR) closed caret-scope escalation, exact escaped budget metering on every typed write entry, installed typed-server fail-closed smoke, CLI/typed omission-projection parity with a refreshed baseline, portable token-budget tests, the POSIX-only golden refresh, dotted-import and target-prefix ownership fixes, per-response byte assertions, and JSON-RPC error id correlation. |
| A80 | P1 | done | Standalone MCP/CLI ergonomics repair from the 2026-09-18 two-report audit: `create` always failing `concurrent_modification` in config-less directories, `replace` ambiguity and miss errors carrying no candidate context, `next_action` being CLI-only wording on the typed surface, MCP responses duplicating the full JSON in both `content` and `structuredContent`, and `resolve_patch` dry-run returning full before/after file profiles. | Landed 2026-09-18 under ADR-0065 on branch fix/standalone-ergonomics-2026-09 (six commits 9a0c55f..9b31389): root-cause fix in `discover_config` with a rollback-guard regression, shared match-location reporting for replace paths, surface-split `error_next_action`, one-line MCP content summaries behind `UNI_EDIT_TYPED_LEGACY_TEXT` (20-line read 4309 -> 2205 bytes), the agent projection for resolve_patch previews (5254 -> 2306 bytes), documentation-only clarifications, and roadmap entries for the deferred E8 candidates. Four-target CI evidence pending push (executed on Windows x86_64 locally). |
| A81 | P1 | done | VS Code field defect: `uni_edit_apply`/`uni_edit_preview` published `edits` as an array without `items`, and VS Code compiles tool schemas strictly, so one invalid array aborted the whole tools/list conversion and enabling the server broke every chat request before any tool call; the server log stayed green, the later `Process exited with code 1` was only the window close, and lenient hosts (ZCode) masked the defect during dogfooding. | Landed 2026-09-23 under ADR-0066: both `edits` schemas declare loose-object `items` (heterogeneous edit shapes stay fail-closed CLI-validated, no schema duplication), conformance guard `tools_list_array_schemas_declare_items` recursively lints every published inputSchema, and the rebuilt release binary was reinstalled to the user-level bin. Field follow-up (same ADR postscript): a replaced binary is not enough — live server processes keep executing the old image, and VS Code's global `mcpToolCache` (state.vscdb) reuses schemas keyed by config instead of binary content; resolved in place by "MCP: List Servers" -> uni-edit -> Restart, so future binary swaps must restart each host's server instance once. |
| A82 | P1 | done | The E8 `successor_proof`/`selection_token` slimming debate, the A80 error-recovery wording, and the typed budget tuning all argue from unmeasured quantities: chain-edit frequency, proof utilization, mechanical re-reads after writes, invalid proof presentations, proof byte share, and the encoding-mix premise itself have no field evidence. | Landed 2026-09-23 under ADR-0067 on branch feat/field-telemetry-2026-09 (workspace tests 312 green, real-binary smoke verified end to end): opt-in content-free boundary-tap telemetry at the typed `initialize`/`tools_call` surfaces (`UNI_EDIT_TELEMETRY=ndjson:<dir>`, side-channel NDJSON, self-disabling writer), an offline deterministic analyzer `scripts/telemetry_report.py` reporting proof economics, tool health, and observational per-client scorecards, and `docs/telemetry-observability-plan.md` defining phases 2-3 (replay corpora, model-in-the-loop echo/capability evals) plus the decision rules that close or promote the E8 candidates. Usability follow-up (same ADR amendment, 2026-09-23): bare activation forms `1`/`true`/`ndjson` target the platform state directory so opting in never requires inventing a path, `uni_edit_doctor` (core payload and agent projection) surfaces the side-channel status (`active`/`dir`/`events`) without ever warning or failing, and per-host env snippets landed in the integration doc Telemetry section, plus the agent-driven setup skill `skills/uni-edit-setup/SKILL.md` that performs install, host wiring, and workspace-policy proposal end to end while asking the human only at four decision points - install mode, host choice, policy activation, and telemetry consent (never enabled without an explicit yes). Field deployment postscript (2026-09-23): installing the A82 build across live hosts confirmed that server respawn and MCP config reload are independent host mechanisms - killing the server process makes both ZCode and Cursor lazily respawn the new binary on the next tool call, but ZCode passes the env captured at app start (telemetry stayed inactive until a full app restart) while Cursor re-reads `mcp.json` on respawn (telemetry active immediately, verified by the per-process log file appearing in the default dir); this complements the A81 binary-swap postscript with the config-staleness half, and Cursor's real global config lives at `~/.cursor/mcp.json`, not the VS Code `Code/User/mcp.json` path. Measurement follow-up (same ADR amendment, 2026-09-23): dogfooding showed every inline-fragment write mints no proof (`non_line_aligned_observed_scope`), so the call event gained an additive `proof_omitted` reason code (code only, never the message) and the analyzer reports the omission-reason distribution that decides the E8 scope-widening candidate. PTC compatibility experiment (2026-09-23): the installed uni-edit-mcp was wired into DeepSeek Harness (deepseek-ai/deepseek-harness, cloned locally) via dsh-mcp-client under tools.mode 'ptc', and a model-free run_code program chained read -> expect_hash replace through the PTC sandbox with the hash threading in a program variable; the verified write succeeded and the telemetry signature confirmed the host-architecture-detector hypothesis - the session identifies as client dsh-mcp-client 0.0.1, twenty-one reads ran at ~5 ms inter-call rhythm with zero invalid presentations, and reads carried a 573-byte selection token inside an 857-byte response (67 percent share). Caveat found: a host that tears down the stdio child without a clean EOF loses up to one 8 KiB buffered tail of events (no session_end; the analyzer already tolerates torn logs), and the experiment needed the workspace built plus LocalSandbox/LocalSubprocessRuntime providers and an explicit bootstrapPath - PTC hosts work today with zero uni-edit changes. |
| A83 | P1 | done | Chained edits on native function-calling hosts (ZCode, Claude Code, Cursor, Qoder) force every intermediate credential through the agent context - a read envelope costs ~850 bytes two-thirds of which is the selection token, then the hash or proof echoes back on the next call; the A82 PTC experiment proved server-side composition eliminates this class of cost, but no current host offers PTC and even PTC hosts pay program-text tokens per chain. | Landed 2026-09-24 under ADR-0068 on branch feat/field-telemetry-2026-09 (four commits 6e9170a, cfb262b, f745fd6, dbe66f5): declarative `uni_edit_batch` typed tool exactly per `docs/batch-editing-plan.md` - read/replace/patch/create/verify steps (cap 16) threading revision credentials in process through the existing successor-proof mint/consume paths and `locate_old_inside_scope`/`compile_hunk_spans` containment, orchestration only over the unchanged publication pipelines, fail-closed spec validation (`invalid_arguments` naming the offending step, nothing executed), worst-case envelope budget preflight, apply-style partial-commit failure envelope (`completed_steps`/`recovery_required`), one curated response with per-step one-line audit, `mint_proof` opt-in for post-batch chaining; additive telemetry `steps` count. One independent review round (4 findings: 1 medium, 3 low) fixed in dbe66f5. Section-7 acceptance all green on 2026-09-24: workspace `cargo test` 330 passed / 0 failed across 36 test targets (core batch unit tests 10, batch_tool integration T1-T6 6), `cargo clippy --all-targets` 0 warnings, `cargo fmt --all --check` clean, `scripts/docs_checks.py` passed, `scripts/telemetry_report.py --self-test` PASS. Owner audit postscript (2026-09-24, ADR-0069): five personal audit rounds with no subagents - (1) spec conformance pass; (2) security verification confirmed the cross-step authorization shares the exact successor-proof mint/validate/locate chain with the E4 apply path, with successor_proof.rs/publication.rs/candidate.rs byte-identical to pre-A83; (3) 29 adversarial live probes all green (the one failure was a driver-side Windows text-mode CRLF bug), with cross-file path binding and find-context scope boundaries codified as permanent tests T7/T8; (4) a live A/B measured the same chain at ~1726 bytes over two turns for individual tools versus 446 bytes in one batch call (74 percent saving), and exposed a metric gap fixed by an additive `write_steps` telemetry field so the analyzer counts batch writes and server-side chaining (read-only batches excluded); (5) 332 workspace tests/clippy/fmt/docs/self-test all green and the plan's three internal conflicts adjudicated in place. ADR-0068 moved to Accepted. Pending: four-platform CI evidence and the phase-2 replay corpus. Whole-code audit postscript (2026-09-24, ADR-0070): two owner-run rounds over the entire product, each audit-test-use-fix, fixing only real problems and friction - round 1 swept non-test panic sites (all invariants or expect-after-check), confirmed the PATH state is this machine's own choice (bootstrap modifies PATH by default), and dogfooded the full user journey (init --scan with genuine GBK detection, config check, doctor, create, find-read, hash replace, occurrence selection, patch, MCP batch, diff, analyzer over live host data; byte fidelity held throughout); fixes `95445f0` - telemetry flushes per event (live observability, crash-loss window collapses, retiring the ADR-0069 buffered-tail caveat) and typed `uni_edit_doctor` always exits 0 so diagnostics stop framing as tool errors (CLI exit codes unchanged). Round 2 verified every `next_action` suggestion names a real command or flag, matched README quick-start against the CLI, and passed apply v1, truncated-read continuation, staged quoting-hostile fragments, and stale-patch resolution via the typed surface; fix `3ad7d83` - the cutover-era "not supported by the Rust core yet" fallback now names the typed surface for `resolve_patch` and says "unknown command" plainly otherwise, with CLI `resolve_patch` parity registered as open feature work. Both rounds closed on 332 tests, clippy zero, fmt clean, docs checks and analyzer self-test green. |
| A84 | P1 | done | Field session 2026-09-26 (Cursor, config-less non-Git workspace): `uni_edit_doctor` answered `ok: false` although every edit tool worked. ADR-0043 classified missing configuration as a failure even though a config-less workspace resolves every path unmanaged and single-file operations still work; the `--agent`/typed projection carried only check names, with no inspected directory, message, or action; and the typed one-line summary rendered an `ok: false` verdict without an `error` code as `ok path=...`, so clients that read only `content[0].text` saw success. The related batch failure envelope reported `completed_steps`/`recovery_required` but no commit state, and its `next_action` claimed completed writes stayed written even when nothing had been written. | Landed 2026-09-26 under ADR-0071 on branch feat/field-telemetry-2026-09: a missing `.uni-edit.toml` (`config_not_found`) is a doctor warning whose message states that every path is unmanaged, while an unloadable or explicitly named missing config stays a failure; the agent/typed doctor projection gains `root` and `findings` (every non-pass check with name/status/message/action); the typed one-line summary opens with `ok=false` plus `failures=`/`warnings=` for error-free failing verdicts and places `status=` before the message in error summaries; batch failure envelopes carry `status` (`partial_commit` / `not_committed`) with a matching `next_action`. ADR-0043, ADR-0065, and ADR-0068 amended. Evidence on Windows x86_64: workspace `cargo test` 345 passed / 0 failed across 36 test targets (6 new tests: 3 CLI doctor, 1 core batch, 2 typed stdio; T3/T7 and two core batch tests extended), `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` clean, `scripts/docs_checks.py` and `scripts/ownership_checks.py` passed, golden corpus 78/78 (3 capability skips); the Python suite ran 265 tests with one pre-existing failure (`test_session_start_is_minimal_and_points_to_on_demand_skill`: session-start output 1117 bytes against a 1000-byte budget since the A83 bootstrap commits 1264959/6193f67), which this change does not touch and leaves for a separate decision. Field check: doctor in the originating config-less workspace now returns `ok: true` with warnings config/git/adapter and three findings. |
| A85 | P1 | done | The A83 prompt-layer commits 1264959 and 6193f67 (2026-09-24) grew `skills/using-uni-edit/BOOTSTRAP.md` from 662 to 912 bytes, pushing the Claude/Cursor SessionStart output past the sub-1,000-byte acceptance budget of ADR-0017 and ADR-0033 (1117-1119 bytes on Windows x86_64, depending on the resolved CLI path); the OpenCode context reached 956 bytes. `tests/test_hooks.py` catches this, but the A83 evidence set did not run the Python suite, so the regression first surfaced during the A84 verification (recorded in ADR-0071). | Fixed 2026-09-26 on branch feat/field-telemetry-2026-09 with the budget unchanged: the two A83 batch sentences in `BOOTSTRAP.md` are condensed into one that tells MCP hosts to prefer one `uni_edit_batch` call of [read, write] steps even for a single edit; server-side revision threading stays documented in `AGENTS.md`, the `using-uni-edit` skill, and the tool description, and the first three lines (managed-path policy, existing-file and new-file workflows) are untouched. `BOOTSTRAP.md` is now 759 bytes; on Windows x86_64 with this checkout's release binary as the resolved CLI hint, the SessionStart output is 966 bytes (context 876) and the OpenCode context is 803 bytes. Evidence: the Python suite ran 265 tests with 0 failures and 11 skips against a fresh release build; `scripts/docs_checks.py` and `scripts/ownership_checks.py` passed. |
| A86 | P0 | done | Field audit 2026-12-04 (Devin and Kiro session stores against telemetry, [findings](2026-12-04-field-session-audit-devin-kiro.md)): `uni_edit_batch` failed five of nine write attempts. A batch-internal read step used the 8192-token agent response budget although it returns no text, so on any file above roughly 25-32 KB a full-file read left no observed span (`successor_proof_stale`) and a wide line range was silently shortened (`successor_proof_out_of_scope`); steps were published one at a time, so a failing later write left an earlier one on disk (`partial_commit`); and `revision_of` enforced a line-span containment that `expect_hash` on the same step already waives, rejecting unique anchors on find-context lines, a second write referencing the first read, and LF anchors against CRLF files. One host abandoned the tool after two such failures. | Landed 2026-12-05 under ADR-0072 on branch fix/field-audit-2026-12: `batch::execute` plans every step in memory through the unchanged matcher, patch compiler, candidate preflight and verification, then publishes each changed file once; a failing step reports `not_committed` with nothing written and `partial_commit` remains only between different files. `revision_of` threads the batch's own state of one file with no line scope (cross-file references fail static validation); the referenced read window only disambiguates a repeated anchor; replace steps accept `occurrence`; internal reads are never truncated; failures carry `failed_step` and a step-labelled message. ADR-0068 amended. Evidence on Windows x86_64: workspace `cargo test` green (17 core batch unit tests, 15 typed batch tests including the new T14 field-shape regression; T3/T7/T8/T11 and the typed summary test rewritten to the new contract), `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` clean, `scripts/docs_checks.py` passed. |
| A87 | P0 | done | Field audit 2026-12-04 ([findings](2026-12-04-field-session-audit-devin-kiro.md)): a verified write echoed its produced span through `changed_range.text`, and for a multi-edit candidate that span is the hull from the first to the last edit. Typed `uni_edit_apply` with two edits about 300 lines apart was therefore refused with `response_too_large` and never written, and a single large replacement was refused the same way; the pre-write estimate also measured the full publication payload (matched old text, file profile) rather than the typed projection. Agents had no single-call atomic way to make scattered old/new edits in a large file. | Landed 2026-12-05 under ADR-0073 on branch fix/field-audit-2026-12: `changed_range.text` is echoed only up to 2048 bytes; above the cap the result carries line numbers with `text_omitted: true`, per-edit `changed_ranges` for multi-edit candidates, and `successor_proof_omitted` with reason `changed_range_not_echoed`; `typed_result_estimate_bytes` measures the `agent_write_view` projection. Small edits are byte-identical. Evidence on Windows x86_64: workspace `cargo test` green (new typed test `large_changed_ranges_report_line_numbers_instead_of_text`; the two tests that pinned the old refusal rewritten), clippy and fmt clean. |
| A88 | P1 | done | Field telemetry 2026-11-30 to 2026-12-04: `uni_edit_read` minted a selection token of about 640 bytes on every call; 230 were emitted across five hosts and none consumed, 9.8% of all response bytes (doubled in legacy-text mode). This is the E8 slimming question A82 was built to answer. | Landed 2026-12-05 under ADR-0073: `uni_edit_read` mints a `selection_token` only with `mint_token: true` (`insert_before` still mints); the returned revision stays the default credential. Token validation and consumption are unchanged. Evidence: typed token, conformance, stdio and telemetry tests updated to request tokens explicitly; workspace `cargo test` green. |
| A89 | P0 | done | Field audit 2026-12-04 ([findings](2026-12-04-field-session-audit-devin-kiro.md)): typed reads failed to reach the model in three ways. The ADR-0065 default put only a one-line summary in `content[0].text`, and hosts that forward only `content` (Kiro, verified 2026-11-30) received no file text, so every audited host had been switched to `UNI_EDIT_TYPED_LEGACY_TEXT=1`. One host (Devin) cut results near 10,000 characters: the one-line JSON was cut mid-value, the truncation metadata after the lines was lost, 19 of 66 reads were cut, JSON line entries cost 1.8-2.2 times the raw text, and `max_bytes: 9500` returned 10,124 characters because the resolved path and token were added after budgeting. In full-copy mode a 29-32 KB read passed the read budget and then failed the result budget with `response_too_large` instead of paging. | Landed 2026-12-05 under ADR-0074 on branch fix/field-audit-2026-12: `UNI_EDIT_TYPED_CONTENT` selects `text` (default; one complete channel, no `structuredContent`; a read is a JSON metadata line plus `NUMBER|text` lines with an exact-JSON fallback for control characters, Unicode separators and mixed terminators), `json` (also `UNI_EDIT_TYPED_LEGACY_TEXT=1`) or `summary`. The core read limiter takes an output-shape meter and a byte ceiling; the typed surface meters the serialized result it will return, so `max_bytes` bounds the whole result, the limit never exceeds the frozen budget or `UNI_EDIT_TYPED_MAX_CONTENT_BYTES`, and a read pages instead of returning `response_too_large`. Truncation metadata precedes the line text, the typed continuation wording names `uni_edit_read`, and `uni_edit_doctor` reports `result_channel`. ADR-0065 amended; `corpus/typed_contract.json` and `scripts/native_smoke.py` updated. Evidence on Windows x86_64: workspace `cargo test` 360 passed (7 new tests in `content_modes.rs`; existing typed suites pin `summary`), clippy and fmt clean, `scripts/native_smoke.py` typed roundtrip green in the default mode. |
| A90 | P1 | done | Field audit 2026-12-04 ([findings](2026-12-04-field-session-audit-devin-kiro.md)): agents could not learn the typed surface from its listing. One host shows about the first 9,700 characters of the pretty-printed `tools/list`; the listing was 14,537 characters with `uni_edit_batch` last, so the tool the guidance preferred was invisible, and the same host returned only a pointer for the 22 KB skill. Descriptions carried work-item labels (`E4.3`, `E7.1`, `ADR-0058`, `uect1`), one path sentence appeared 23 times, core parameters (`lines`, `find`, `old`, `new`, `diff`) had no description, and `steps`/`edits` items were bare objects (one agent wrote `patch` for `diff`). | Landed 2026-12-05 under ADR-0075 on branch fix/field-audit-2026-12: `initialize` returns `instructions` (691 bytes) with the whole workflow; the listing puts read, replace, patch, apply, batch, create first, drops internal labels, explains every edit-path parameter, spells out the batch step shapes with field names, declares `old`/`new`/`occurrence` on apply edit items, and states the read output format of the active content mode. The listing is 13,125 characters pretty-printed and 7,797 bytes on the wire (was 14,537 / 9,448); the six edit-path tools end at 8,893. Evidence: three new typed conformance tests (order and size, self-describing text, instructions); workspace `cargo test` 364 passed. |
| A91 | P1 | done | Field audit 2026-12-04: typed errors named no next step. `successor_proof_*`, `response_too_large`, `decode_failed` and `encode_failed` fell through to "Inspect the error and message fields; no automatic recovery applies", and unknown-argument and unknown-field errors did not list what is accepted, so wrong guesses (`patch` for `diff`, `old_string` for `old`, `path` for `file`, a flat batch step) were not self-correcting. | Landed 2026-12-05 under ADR-0075: typed `next_action` wording for the successor-proof, selection-token and candidate-token failures, `response_too_large`, `decode_failed`, `encoding_detection_failed`, `encode_failed`, `unsupported_encoding` and `file_not_found` (CLI wording unchanged, corpus-frozen); unknown tool arguments, batch step fields and apply edit fields list the accepted names; a malformed batch step shows the expected shape and the keys found. `locate_old_inside_scope` and the `successor_proof_out_of_scope` code are removed as dead after ADR-0072. Evidence: new typed conformance test `field_errors_name_the_next_step_and_the_accepted_fields`; the no-CLI-flags traversal covers the new codes; workspace `cargo test` 364 passed, clippy and fmt clean. |
| A92 | P0 | done | Found 2026-12-05 while editing this repository's own Chinese documentation through the installed CLI: a multi-edit `apply` (CLI or the legacy `spec` form of `uni_edit_apply`) on text with multi-byte characters published the file and then panicked (exit 101, no JSON) while deriving the response. `successor_proof::locate_replace_spans` assumes one contiguous replacement, the structured path passes only the last edit's `old`, and when earlier edits shift the byte length the derived offset can fall inside a multi-byte character, so `after[..new_start]` panicked after the write had committed. The caller saw a crash, not the committed revision. ASCII text took the same path but returned a drift error that was already handled. | Fixed 2026-12-05 on branch fix/field-audit-2026-12 (ADR-0073 amendment): the prefix and suffix comparison uses checked slicing and reports a non-boundary offset as drift, so the write returns `ok: true` with its revision. Evidence: core unit test `multi_edit_drift_on_multibyte_text_is_an_error_not_a_panic` and CLI integration test `multi_edit_apply_on_multibyte_text_reports_its_committed_write` (fails without the fix, passes with it); the typed transactional apply was not affected because it records exact edit spans. |
| A93 | P1 | done | Field audit 2026-12-04 ([findings](2026-12-04-field-session-audit-devin-kiro.md)): the `using-uni-edit` skill did not reach or help agents on MCP hosts. At 21,717 bytes one host returned only a pointer and its agent spent five requests searching the file for the batch argument format; the skill had no MCP call example and never mentioned `revision_of`; its decision table sent several edits in one file to the multi-write batch shape that failed in the field; and it did not say that reading code with ordinary read-only tools is fine, so agents that found uni-edit reads inconvenient abandoned it for writes too. The setup skill did not mention the result-channel variables, and the README still listed the MCP server as not implemented. | Landed 2026-12-05 under ADR-0076 on branch fix/field-audit-2026-12: `SKILL.md` is a 6,433-byte core (five rules, an MCP/CLI decision table, one copyable call per MCP edit tool, CLI commands, troubleshooting) and the detail moved to `REFERENCE.md` with new sections on result modes, host limits, batch semantics and optional credentials; `REFERENCE.md` ships in the native archive. `BOOTSTRAP.md` (769 bytes) points MCP hosts at read-then-write or one batch; `skills/uni-edit-setup` gains the result-channel step and a `uni_edit_doctor` check; `AGENTS.md`, `docs/claude-code-integration.md`, `docs/agent-ergonomics-roadmap.md` and the README are synchronized. Evidence: Python suite 265 tests with 0 failures and 11 skips (hook byte budgets, adapter and packaging file lists); `scripts/docs_checks.py` passed. |
| A94 | P1 | done | Field audit 2026-12-04 ([findings](2026-12-04-field-session-audit-devin-kiro.md)): both real corruption incidents in the consumer repository happened outside uni-edit, and uni-edit then gave no useful signal. Without a `.uni-edit.toml`, `verify --changed` skipped every changed file and answered `ok: true`; a file saved once through the wrong encoding (valid UTF-8 full of U+FFFD) read back with no risk flag; a GBK file with UTF-8 text written into it failed `encoding_detection_failed` with no location; and the hook core recognized only Claude Code's tool names, so the one host without an adapter (Devin) could not reuse the hooks. | Landed 2026-12-05 under ADR-0077 on branch fix/field-audit-2026-12: `verify --changed` compares unmanaged non-ASCII changed files with their Git baseline and fails those that no longer decode, flipped between two non-ASCII encodings, or gained replacement characters (`unmanaged_encoding_damage`), with a `note` when nothing was managed; reads carry the `replacement_characters` risk; typed `decode_failed` / `encoding_detection_failed` add `undecodable_lines` and a `hint` naming the first bad line; the hook core accepts Devin's `edit` / `write` / `exec` and a denial carries Devin's top-level `decision: "block"`; the integration guide documents the `.devin/hooks.v1.json` wiring. Not done: a `doctor --adapter devin` entry and a live Devin run. Evidence on Windows x86_64: workspace `cargo test` 370 passed (2 new CLI verify tests, 1 hook test, 1 typed test), golden corpus 78/78, clippy and fmt clean. |
| A95 | P2 | done | Field audit 2026-12-04 ([findings](2026-12-04-field-session-audit-devin-kiro.md)): boundary telemetry reported 97 calls with 5 errors for a host that had in practice abandoned the tool. Recovery success was always `n/a` because failed events logged the raw `file` argument and successful ones the Windows verbatim path; `resp_bytes` was the logical payload, not what the host received; a failed batch logged no commit status; a session that ended on a failure left no marker; and host effects (results cut by the host, shell commands unpacking spilled output, `iconv` reads replacing the tools) exist only in the host's session store. | Landed 2026-12-05 under ADR-0078 on branch fix/field-audit-2026-12: call events gain the optional content-free fields `wire_bytes`, `content` and (failed batch) `status`, and a failed call logs the resolved path; `scripts/telemetry_report.py` normalizes paths before matching and reports responses above 9,000 bytes, sessions ending in an error, batch failure status and content modes; new `scripts/host_session_audit.py` reads a Devin CLI session store read-only and prints content-free counts per session. ADR-0067 extended. Evidence: `telemetry_report.py --self-test` and `host_session_audit.py --self-test` pass; on the audited logs recovery reads 1/1 and 51 of 261 responses exceed 9,000 bytes; the host audit reproduces the manual counts of the abandoned session; typed telemetry test extended. Only the Devin store is covered. |
| A96 | P2 | done | Field audit 2026-12-04, machine note ([findings](2026-12-04-field-session-audit-devin-kiro.md)): on a Windows clone the system Git configuration set `core.autocrlf=true` and the repository had no `.gitattributes`, so Git checked out every tracked text file with CRLF while `.uni-edit.toml` requires LF for sources and documents. uni-edit refused to edit its own sources until the working tree was restored with a clone-local `.git/info/attributes`. | Landed 2026-12-05 under ADR-0079 on branch fix/field-audit-2026-12: a root `.gitattributes` with the single rule `* -text` makes the working tree hold the committed bytes on every host. A clone that was checked out with conversion needs one re-checkout (recipe in the ADR). Evidence: `tests/test_git_attributes.py` - in a scratch repository with `core.autocrlf=true` an LF file and a CRLF file keep their exact bytes in the object store and after a fresh checkout, and both tests fail with an empty attributes file; the re-checkout recipe and the `verify --changed` verdicts named in the ADR were reproduced in a scratch repository on Windows x86_64. |
| A97 | P1 | done | Found 2026-12-05 while reinstalling the native build on the machine of the 2026-12-04 field audit ([findings](2026-12-04-field-session-audit-devin-kiro.md)): the Windows installer could not upgrade the way a field machine needs. With an MCP host running, `bin\uni-edit-mcp.exe` is a running image that Windows lets the installer rename but not delete, so `install.ps1` completed the switch and then failed while deleting its backup: exit 1, an access-denied error, no "selected" line, and a second copy of the adapter bundle left in `share`. Under Windows PowerShell 5.1, the shell the README names and the only one on a stock Windows, `install.ps1` stopped at once because `[IO.Path]::IsPathFullyQualified` does not exist in .NET Framework. The installer tests ran only under `pwsh` and only into a prefix that no process was using. | Fixed 2026-12-05 on branch fix/field-audit-2026-12 (ADR-0051 amendment): a completed switch exits 0, removes scratch and backup paths where it can, names a path that is still in use in a stderr warning, says that running MCP hosts keep the previous build until they restart their uni-edit server, and removes the leftover on the next install or rollback; a failed switch keeps its original error; the absolute-prefix check no longer needs the missing method. Evidence on Windows x86_64 with PowerShell 7.7.0 and Windows PowerShell 5.1: `tests/test_native_package.py` runs install, upgrade and rollback, the running-server upgrade and relative-prefix rejection under each installed shell (three subtests failed before the change), and the sequence was repeated with a real archive and the real `uni-edit-mcp.exe`. Not covered: the `bootstrap.ps1` download path under 5.1; and an archive whose identifier is already installed is still selected without comparing bytes, so a rebuilt archive with an unchanged version does not replace the installed payload. |
| A98 | P1 | done | Found 2026-12-05 while preparing the first public release: the native archives carried only uni-edit's own `LICENSE`, although the binaries statically link third-party crates whose MIT, Apache-2.0, BSD-3-Clause and Unicode-3.0 terms require their notices to accompany the binaries, and the three crates declared no `license`. | Landed 2026-12-05 under ADR-0080: `THIRD-PARTY-LICENSES.txt` is generated from `cargo metadata --locked` by `scripts/third_party_licenses.py`, committed, checked in the quality job, and carried by every native archive next to `LICENSE`, where `validate_archive` rejects an archive without it; the crates declare `license = "MIT"`; `.uni-edit.toml` pins the generated file to UTF-8 and LF. Evidence: `tests/test_third_party_licenses.py` (normal-dependency selection, deduplicated and newline-normalized texts, presence in the expected path set of all four targets) and the archive tests in `tests/test_native_package.py`. Not covered: the staleness check ran on Windows only before the first hosted CI run. |
| A99 | P1 | done | Found 2026-12-05 on the first hosted CI runs after publication (runs 47500766745, 47501354649 and 47501866380 on a trial branch) and in a second Windows checkout under a longer path: three tests and one CI job had passed only on the developer machine. `emitted_agent_continuation_resumes_on_the_native_host` expected the second read page to start at line 3, but the page size depends on the workspace path length and a short `/tmp` path fits three lines on the first page; `boundary_tap_records_the_full_conversation_content_free` compared the logged path with the raw temporary directory argument, which differs where `TEMP` is an 8.3 short name; `test_session_start_is_minimal_and_points_to_on_demand_skill` counted the resolved CLI path in the 1,000-byte SessionStart limits, so it measured 1,006 and 1,049 bytes in two Windows checkouts and failed while passing on the hosted Linux runner; and the quality job installed the pinned toolchain without the `clippy` and `rustfmt` components that `rust-toolchain.toml` names, so rustup installed them during the job's first cargo call, which failed on the third run with `detected conflict: 'bin/cargo-fmt'`. | Landed 2026-12-05 under amendments to ADR-0050 and ADR-0033 (commits `2c9aae2`, `2264e22` and the commit that adds this row): the read test takes the start of the second page from the first page's `next_line`, the telemetry test compares canonical paths, the SessionStart limits count the resolved CLI path as 64 bytes, and the quality job installs the toolchain file's components up front, with `tests/test_native_manifest.py` requiring one toolchain step that names the pinned channel and components in every job that runs cargo. Evidence: hosted run 47503548491 passed every job on the tree of `2264e22` (quality, including the A98 notice check on Linux; native product on all four targets; reference package smoke on three hosts; the reference package build; native release assembly); on Windows x86_64 in two checkouts, one under an 89-character path, workspace `cargo test` passed 370 tests, the Python suite ran 273 tests with 0 failures and 11 skips, and the golden corpus passed 78/78 with 3 capability skips. Not covered: the `release` job, which runs only for a version tag. |
| A100 | P2 | done | Found 2026-12-05 on the v0.1.0 tag run (47505979688): `argument_and_stdin_failures_are_structured_and_leave_files_untouched` failed on Linux with `BrokenPipe` on the first attempt and passed when the job was rerun; the same tree had passed in runs 47505119453 and 47505600604. Five CLI test helpers wrote the stdin payload after spawning the child and unwrapped the result, but a child that rejects its arguments exits without reading stdin, and when it exits before the write the write fails. | Landed 2026-12-05 under an ADR-0050 amendment: the helpers in `apply_preview_cli.rs`, `apply_write_cli.rs`, `cli_robustness.rs`, `create_cli.rs` and `ergonomics_baseline.rs` accept `BrokenPipe` from that write and fail on any other error. Evidence on Windows x86_64: with a 300 ms delay before the write the unchanged helper fails with `Os { code: 232, kind: BrokenPipe }` and the changed helper passes; workspace `cargo test` passed 370 tests, clippy and fmt clean; hosted run 47507880401 passed every job. Not covered: the hook and typed-server test helpers keep the unwrapped write, because those children read stdin to the end. |
| A101 | P1 | done | Found 2026-12-05 by running the README install command on hosted runners after v0.1.0 was published (run 47506705945): on the macOS Intel runner `bootstrap.sh` installed the archive and then exited 1 with `/dev/tty: Device not configured`. It asked the PATH question whenever `/dev/tty` passed the `-r` and `-w` tests, which it does without a controlling terminal, so the command failed in a non-interactive shell whose PATH lacks the bin directory, such as CI, a container build or an agent's shell. Neither bootstrap script had a test or a recorded decision. | Landed 2026-12-05 under an ADR-0051 amendment: the script asks only when it can open `/dev/tty` and otherwise prints the PATH line as `--no-modify-path` does; `tests/test_native_package.py` runs it against a `file://` mirror without a terminal, with `--yes` twice, and with an archive that fails its checksum. Evidence: hosted run 47507880428 on Linux x64, macOS arm64 and macOS Intel - the terminal test fails against the published script and the three bootstrap tests pass against the fixed one, and the install command with the fixed script and a PATH without the bin directory installs v0.1.0 and prints the PATH line; hosted run 47507880401 passed every job with the tests in the quality job. Not covered: `bootstrap.ps1` has no automated test; it was run by hand on Windows x86_64 under Windows PowerShell 5.1 against the published v0.1.0 with `-Prefix` and `-NoModifyPath`. |
| A102 | P1 | done | Found 2026-12-05 by starting the released v0.1.0 binaries in distribution images (hosted runs 47506922635 and 47507186226): the Linux x64 archive needs glibc 2.39. The binaries start on Ubuntu 24.04 and fail with `GLIBC_2.39 not found` on CentOS 7, Rocky Linux 8 and 9, Debian 11 and 12, Ubuntu 20.04 and 22.04, and Amazon Linux 2023; there the install command fails at its last step. The archive is built on the Ubuntu 24.04 runner, whose glibc gives the Rust standard library's weak `pidfd_spawnp` and `pidfd_getpid` references the version `GLIBC_2.39`, and the linker records that version as required. CI installs each archive on the image that built it, so it could not see this. | Landed 2026-12-06 under ADR-0081 (commits `704fd20` and `474f2db`): the Linux archives are `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl`, statically linked; every native-product job sets `CARGO_BUILD_TARGET` to the triple of its matrix row and tests, builds and packages that triple, and `tests/test_native_manifest.py` requires each row's binary path to name the row's target; `bootstrap.sh` selects the musl archives and still asks for the gnu name when v0.1.0 is requested; the notices of the Rust standard library and musl libc are carried as toolchain components (ADR-0080 amendment). The owner chose on 2026-12-05 to state the requirement first and on 2026-12-06 delegated the fix. Evidence: of the alternatives measured in run 47507186226, each started in ten distribution images, the static musl build started in all ten (CentOS 7, Rocky Linux 8 and 9, Debian 11 and 12, Ubuntu 20.04, 22.04 and 24.04, Amazon Linux 2023, Alpine 3.20), GNU ld instead of LLD changed nothing, and `cargo zigbuild` against glibc 2.17 failed only on Alpine; hosted run 47622572303 passed every job on the five targets, with workspace `cargo test`, the 81 recorded cases, the archive install and the bootstrap install run against the musl binaries on Linux x64 and arm64. Not covered: the archives published as v0.1.1 had not been started in distribution images when this row was written. |
| A103 | P1 | done | Found 2026-12-06 while recording the README demo on Windows x86_64: `uni-edit diff` and the typed `uni_edit_diff` tool reported every tracked file below the repository root as `untracked` and printed the whole file as added. `semantic_diff` took the path relative to the Git root from the file system, with backslashes, and used it in the object names `HEAD:<path>` and `:<path>`, which Git resolves only with forward slashes. A file in the root has no separator, and every diff test and recorded case used a root file. `verify --changed` takes its paths from Git output and was not affected. | Landed 2026-12-06 under an ADR-0042 amendment (commit `786dbc4`): `git::tree_path` builds the relative path with forward slashes on every platform, which also gives `relative_path`, `baseline_path` and the diff labels their Git spelling. Evidence on Windows x86_64: the new test `a_tracked_file_in_a_subdirectory_is_compared_with_its_baseline` fails before the change with `baseline_source` `untracked` and passes after it; workspace `cargo test` passed 372 tests; hosted run 47622572303 passed every job. Not covered: the Python reference was not checked for the same defect on Windows, and no recorded case uses a nested path. |
| A104 | P1 | done | Found 2026-12-06 by running the README install command for Windows on hosted runners (run 47621491874) and then through the new bootstrap smoke (run 47621952933): `bootstrap.ps1` had three defects and no test. Under `powershell -NonInteractive` it installed the archive and then exited 1, because `Read-Host` throws there. Started below PowerShell 7 through another program, Windows PowerShell 5.1 inherits PowerShell 7's module path and the script failed with `The term 'Get-FileHash' is not recognized`; an agent host started from a PowerShell 7 terminal runs the command in that position. And the script had no `UNI_EDIT_BASE_URL`, the mirror variable of `bootstrap.sh`. | Landed 2026-12-06 under an ADR-0051 amendment (commits `a6586c4` and `c7a70d3`): a prompt that cannot be shown or that ends without an answer means "do not modify PATH"; the SHA-256 and the extraction use .NET calls instead of `Get-FileHash` and `Expand-Archive`; `UNI_EDIT_BASE_URL` is accepted and downloads pass `-UseBasicParsing`; `scripts/bootstrap_smoke.py` serves the packaged archive and the bootstrap script from a local mirror, pipes the fetched script into the shell without a terminal as the README commands do, and starts the installed binaries, and every native-product job runs it. Evidence: hosted run 47622572303 - the smoke passed on the five targets, on Windows under Windows PowerShell and PowerShell 7, each with and without `-NonInteractive`, in a job whose shell is PowerShell 7; on Windows x86_64 the smoke started below PowerShell 7 fails with the `Get-FileHash` error before `c7a70d3` and passes after it. Not covered: `-UseBasicParsing` answers a failure of Windows PowerShell 5.1 on machines where Internet Explorer has never been started, which was not reproduced here; an interactive answer to the PATH question is not tested. |
| A105 | P2 | open | Found 2026-12-05 and again 2026-12-06 while adding rules to this repository's `.uni-edit.toml` through the installed CLI: a `patch` whose target is the active configuration file writes the candidate and then answers `ok: false` with `concurrent_modification`, `publication_state: committed_unverified` and the file under `recovery_required`. The write is complete and valid (`config check` and `verify` pass). The proof after the write that the active configuration did not change cannot hold when the configuration is the file being written. | Not fixed. The change belongs to the configuration proof of the write path and needs its own decision. Until then an edit of the configuration through uni-edit is followed by `uni-edit config check`. |
| A106 | P3 | done | Found 2026-12-06 by the dependency scanning that GitHub enabled on the public repository: the pinned build backend of the reference package, `setuptools==69.5.1` with `wheel==0.43.0`, is affected by five published advisories (GHSA-cx63-2mw6-8hw5, GHSA-5rjg-fvgr-3xxf, GHSA-h35f-9h28-mq5c, GHSA-xmj3-9gf7-h52w, GHSA-8rrh-rw8j-w5fx). The vulnerable paths - easy_install downloads, `PackageIndex`, the `wheel unpack` command line - are not used: the backend only builds the reference wheel and sdist in an isolated environment, and that package is a test oracle, not the product. | Landed 2026-12-06 under an ADR-0022 amendment: the pins are now `setuptools==84.2.1` and `wheel==0.48.0` (both published more than a month earlier). Evidence: a local double build of the wheel with the new pins and a fixed epoch produced identical hashes, the wheel metadata still carries `License-File: LICENSE`, and the license text moved into `<dist-info>/licenses/LICENSE`, which the member checks already match by suffix; hosted CI run pending at the time of writing. Not covered: the advisories were not analyzed beyond their summaries, because the vulnerable features are never invoked. |





## Stage 1 - trustworthy write boundary


Stage 1 fixes correctness and safety semantics before adding new surfaces.

### S1.1 Strict policy and spec parsing

- reject unknown config and edit-spec keys;
- implement documented recursive glob semantics;
- validate rule reachability and repository config;
- add regression tests for typos and nested paths.

### S1.2 Path-based managed scope

- resolve managed status from config root and rules without decoding file bytes;
- fail closed for configured managed paths when inspection fails;
- constrain writes to the config root;
- make required hashes non-overridable for managed paths;
- report unmanaged, managed, and policy-error states distinctly.

### S1.3 Baseline-aware verification

Status: done on 2026-07-23 under ADR-0013. Its compact-output follow-up A14
was completed by S2.1 under ADR-0016.

- compare changed managed files with the Git index/HEAD byte profile;
- use NUL-delimited Git paths;
- include trailing-newline and profile-change evidence;
- skip unmanaged binary/generated files by default;
- keep an explicit all-files diagnostic mode.

### S1.4 Preflight and compare-and-swap writes

Status: done on 2026-07-23 under ADR-0014. A15 is `accepted` with a
deliberately narrow metadata guarantee rather than an unsafe portability claim.

- build candidate bytes without touching the destination;
- validate candidate round-trip, text safety, encoding, BOM, and newline policy;
- re-check the loaded raw hash immediately before replace;
- return nonzero on any verification failure;
- clarify or preserve metadata according to an explicit policy.

### S1.5 Hook boundary hardening

Status: done on 2026-07-23 under ADR-0015. The hook is accepted as a strict
defense-in-depth guardrail; it does not claim to parse or sandbox arbitrary
shell behavior.

- parse all common shell separators;
- never allow unrelated segments because one segment invokes uni-edit;
- cover redirects, copy/move/truncate/dd and common script-write shapes;
- ensure post-verify reports corrupted managed paths;
- document hooks as guardrails, not a complete shell sandbox.

### Stage 1 exit criteria

- every A01-A14 issue is `done` or explicitly `accepted` with an ADR;
- direct re-encoding and corrupt-file reproductions fail visibly;
- failed writes leave original bytes unchanged;
- non-ASCII Git paths are verified;
- unit/hook/CLI suite passes and new safety regressions are covered.

## Stage 2 - low-noise product workflow

Stage 2 makes the safe path cheaper than bypassing it.

### S2.1 Two-call agent workflow

Status: done on 2026-07-23 under ADR-0016. Detailed JSON remains compatible;
the compact format is an explicit agent-oriented presentation.

- focused `read` returns revision plus risk flags;
- `replace`/`patch`/`apply` verify by default regardless of presentation format;
- explicit inspect and explicit post-write verify become diagnostic, not routine;
- compact agent JSON removes duplicate text/profile fields.

### S2.2 Minimal always-on context

Status: done on 2026-07-23 under ADR-0017. Its original SessionStart literal
was 586 bytes; ADR-0033 now uses one 662-byte shared adapter bootstrap while
keeping emitted context below 1,000 bytes. The detailed skill is on demand and
success paths remain silent. Windows capability reporting was completed by
S2.3 under ADR-0018.

- replace full SessionStart skill injection with a short policy summary;
- retain the detailed skill for on-demand loading;
- return concise `next_action` guidance only on errors or denials;
- consolidate each entry hook into one Python decision process;
- fail visibly when the Windows runner cannot find Git Bash.

### S2.3 Onboarding and explanation

Status: done on 2026-07-23 under ADR-0018. Onboarding is proposal-first and
non-overwriting; diagnostics share the structured CLI protocol. File-backed
specs use their own directory as the relative path base, while stdin specs use
the caller's working directory.

- `init --scan` discovers risky files and writes an explicit-scope proposal;
- `config check` validates schema and patterns;
- `doctor` validates CLI, config, Git, host adapter, and policy health;
- `explain FILE` shows config root, matched rule, managed decision, and profile risk.
- parser, fragment/spec, and expected filesystem failures return structured
  nonzero errors instead of tracebacks.

### S2.4 Diff, preview, and narrow defaults

Status: done on 2026-07-23 under ADR-0019. Decoded diff and preview are bounded
diagnostics, not new routine calls in the two-call workflow. Newline migration
requires an explicit `migrate-*` policy and can be previewed before bytes change.

- decoded UTF-8 semantic diff for Git/current content;
- dry-run preview for structured edits;
- hook classification treats review/diagnostic commands and `apply --dry-run`
  as read-only, avoiding a redundant changed-file verification;
- distinct preserve, require, and migrate newline behavior;
- new consumer configs manage explicit risky paths by default;
- wide all-text management remains an explicit repository choice.

### Stage 2 exit criteria

- every A16-A29 issue is `done` or explicitly `accepted` with an ADR;
- normal one-file edit requires two agent tool calls;
- successful SessionStart context is below 1,000 bytes;
- compact one-line edit output is below 1,000 bytes total;
- init/doctor/config-check/explain and preview/diff have CLI tests;
- guidance and templates describe narrow vs wide policy accurately.

## Stage 3 - productization and bounded expansion

Stage 1 and Stage 2 have passed their exit criteria. Stage 3 starts by making
the existing product releasable and maintainable before increasing its
capability surface.

### S3.0 Productization baseline

Status: complete on 2026-07-24 under ADR-0020 through ADR-0023.

- S3.0.1 closed A34 under ADR-0021 with a CI-enforced, repository-wide Ruff
  and strict Mypy baseline;
- S3.0.2 closed A33 under ADR-0022 with one authoritative version, MIT package
  metadata, reproducible wheel/sdist checks, and tag-driven multi-platform CI;
- S3.0.3 closed A35 under ADR-0023 by reconciling current documentation and
  adding automated lifecycle, decision, status, reference, and link checks.

S3.0 exit criteria:

- A33-A35 are `done`;
- unit tests, Ruff, and Mypy pass from documented commands;
- wheel and sdist contents install and expose the same version as all adapter
  manifests;
- Linux, macOS, and Windows CI exercise the supported Python floor;
- release publication requires an explicit matching version tag;
- current documentation has one active backlog and clearly labels historical
  or superseded decisions.

### Demand-driven Stage 3 expansion

With S3.0 and S3.1 complete, the active ordering is:

- S3.1 read-size/token limits and encoding-detection evidence (A31-A32) is
  complete:
  - S3.1.1 closed A31 under ADR-0024 with structured detection evidence,
    deterministic seeded fuzz coverage, and explicit-rule write gating;
  - S3.1.2 closed A32 under ADR-0025 with configurable agent read budgets,
    complete-line truncation, stable small-response shape, and actionable
    continuation metadata;
- S3.2 additional encodings (A30) remains open only for validated consumer
  demand; its demand gate does not block later approved stages;
- S3.3 agent ergonomics (A36-A40) is complete under ADR-0026:
  - S3.3.1 closed A36 under ADR-0027 with rule-driven exclusive, preflighted,
    and post-verified `create`;
  - S3.3.2 closed A37 under ADR-0028 with target-authoritative,
    revision-bound, zero-fuzz unified `patch`, including hunk-only stdin,
    exact newline/EOF handling, and non-writing candidate preview;
  - S3.3.3 closed A38 under ADR-0029 with exact, revision-bearing
    `read --find`, bounded match diagnostics and selected-window memory,
    explicit occurrence selection, mandatory complete match spans, and
    quote-aware hook classification;
  - S3.3.4 closed A39 under ADR-0030 with token-only linear continuation,
    canonical path and raw-revision binding, semantic policy/config validation,
    strict canonical decoding, zero-progress loop prevention, and unchanged
    small/search-read shapes;
  - S3.3.5 closed A40 under ADR-0031 with exact compact stdout byte/token
    enforcement, maximal complete-line selection, fixed-envelope and
    mandatory-span failures, scope-bound `uec2` continuation, and unchanged
    detailed JSON content budgets;
- S3.4 bounded workflow expansion is complete under ADR-0026:
  - S3.4.1 closed A41 under ADR-0032 with explicit version 2 same-root batches,
    all-target revision/candidate preflight, staged forward/rollback images,
    per-path ordered commit, reverse conditional rollback, live result hashes,
    and explicit `committed`/`rolled_back`/`partial_commit` states without
    cross-path, kernel-CAS, or crash-atomic claims;
  - S3.4.2 closed A42 under ADR-0033 with one sub-1KB shared bootstrap,
    on-demand detailed guidance, adapter-specific artifact/runtime evidence,
    and explicit session-hook/write-guard/post-verify capabilities that never
    infer Claude enforcement for another host;
- S3.5 Rust read-only parity and release hardening is complete under ADR-0038:
  - closed A43-A47 with Python-strict GBK compatibility, complete read-only
    presentation/help coverage, a 27-case differential slice, pinned
    three-platform Rust quality/release gates, Cargo version parity, generated
    documentation-tree exclusions, and corrected contributor guidance;
- S4 complete native Rust product is complete under ADR-0039 through ADR-0051;
  A48-A55 are closed. Its dependency order and gates remain recorded in
  [the Rust full-core roadmap](../rust-full-core-roadmap.md):
  - S4.0 (A48) first strengthens the executable write corpus, portable
    transformation vectors, complete-state assertions, and test routing;
  - S4.1 (A49) completes non-mutating Rust diagnostics, Git, preview, help, and
    presentation surfaces;
  - S4.2 (A50) builds the candidate and metadata-aware existing-file write
    state machine before exposing `replace`;
  - S4.3 (A51) adds exclusive `create` plus bounded non-overwriting `init`;
  - S4.4 (A52) ports the owned zero-fuzz unified `patch` parser and command;
  - S4.5 (A53) adds structured edits, v1/v2 `apply`, all-preflight commit,
    conditional rollback, and recovery states;
  - S4.6 (A54) closed with full-corpus and three-platform release certification
    for every advertised Rust command;
  - S4.7 (A55) closed with native artifacts and changed the supported installed
    default only after all prior gates passed.
- Windows native hardening for A56-A63 closed on 2026-08-04 under ADR-0052
  and ADR-0053. Windows-only filesystem and runtime branches, host-conditional
  fixtures, standalone and archive installation certification, the full local
  release gate, and direct release-CLI workflow evidence are recorded in
  [the Windows hardening roadmap](../windows-hardening-roadmap.md).
- Agent ergonomics and typed editing (E0-E7) is scheduled under ADR-0054 and
  ADR-0055 with its dependency order and gates recorded in
  [the agent ergonomics roadmap](../agent-ergonomics-roadmap.md). E0 (A64) is
  complete on 2026-09-11 with the frozen typed contract, transport-independent
  limits, typed budgets, and the reproducible measurement baseline harness;
  E0-R (A65) is complete on 2026-09-11: product crates and the
  reference tree are visibly asymmetric with machine-enforced ownership,
  and it was the hard prerequisite for E1 typed transport.
  E1 (A66, ADR-0056) and E2 (A67, ADR-0057) are complete on 2026-09-11;
  E2.1 (A69) hardened those foundations on 2026-09-12; E3 (A70, ADR-0059)
  landed on 2026-09-12 with `uesp1` successor proofs for in-scope
  write-then-write. E4.0 (A71, ADR-0060) landed on 2026-09-12 with
  snapshot-compiled transactional single-file typed apply; E4.1 (A72) landed
  under ADR-0060 for successor-proof apply consumption; E4.2 (A73) landed under
  ADR-0060 for strict hunk/patch fragments inside apply; E4.3 (A74) landed
  under ADR-0060 for zero-width insert/delete sugar; E4.4 (A75) landed under
  ADR-0060 for full-file observation reuse, completing destination E4.0–E4.4;
  CLI apply-spec v1/v2 and cross-file atomicity remain outside E4; E5 (A76)
  landed under ADR-0061 for policy-gated quick replace; E6.0–E6.1 (A77) landed
  under ADR-0062 as bounded patch resolve-only plus same-snapshot
  resolve→preview/commit, completing destination E6; E7.0–E7.1 (A78) landed
  under ADR-0063 for revision-bound candidate tokens plus exact find-side
  narrowing and `TxEdit::CandidateToken`, completing destination E7; residual
  backlog remains A30 / S3.2 only.

Python remains directly runnable as the differential oracle, but the installed
product has no Python fallback. Each S4 item closed through a dedicated commit
with the acceptance evidence defined in
ADR-0039 and the detailed roadmap.

- MCP or a persistent daemon (separate proposal, not active backlog);
- enterprise audit/event log (separate proposal, not active backlog);
- new adapter transports beyond the existing hosts (separate proposal, not
  active backlog);
- AST-aware operations (separate proposal, not active backlog).

These features must build on the stable policy, revision, quality, and release
model rather than create parallel semantics.

S3.3 exits only when a known-position edit remains two calls with no temporary
fragment/spec files, a managed create is one exclusive verified call, a unique
unknown anchor needs one search-read before the write, truncated reads continue
without rebuilding state, and the final compact stdout stays within its stated
budgets. S3.4 exits only when every target is preflighted before the first
write, rollback never overwrites an external change, partial state is explicit,
and existing adapters share a compact honest policy bootstrap.

## Product metrics

Track:

- byte-profile escapes per 1,000 edits;
- false-block and false-pass rate;
- median tool calls per edit;
- temporary staging files per edit;
- median/p95 added latency;
- SessionStart and per-edit token/byte overhead;
- final compact stdout bytes and estimated tokens;
- percentage of writes with current revision proof;
- onboarding time from clone to first verified edit;
- E2E completion rate by agent and platform.

## Status update rule

Each implementation step must:

1. update this register and the implementation plan;
2. add or amend an ADR for material decisions;
3. add regression tests;
4. run focused and full verification appropriate to risk;
5. run `python scripts/docs_checks.py`;
6. commit only that completed step.
