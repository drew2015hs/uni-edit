# uni-edit 实施计划

<!-- docs-status: execution-mirror -->

本文件是执行清单，不是独立 backlog。问题状态、优先级和验收证据以
[`docs/findings/2026-07-23-deep-audit-and-roadmap.md`](findings/2026-07-23-deep-audit-and-roadmap.md)
为唯一活动登记表；历史记录的定位见 [`docs/README.md`](README.md)。

## Phase 1: 最小闭环

- [x] 固定架构边界和协议
- [x] 建立 Python 包结构和 CLI 入口
- [x] 实现文件画像检测
- [x] 实现 UTF-8 视图读取
- [x] 实现 `replace` 与 `apply`
- [x] 实现 `verify`
- [x] 加入无依赖单元测试

交付标准：

- 可以稳定读取 `ascii`、`utf-8`、`utf-8-sig`、`gbk` 文件
- 修改单个文本片段时不意外改变编码、BOM、换行
- 哈希不匹配时拒绝写入

## Phase 2: agent adapter

- [x] 增加 `skills/using-uni-edit/SKILL.md`
- [x] 增加 `CLAUDE.md` 和 `AGENTS.md`
- [x] 增加 OpenCode 插件入口
- [x] 增加 Codex / OpenCode 安装说明
- [x] 增加 Claude Code 硬约束 hooks（PreToolUse / PostToolUse）

交付标准：

- Claude Code、Codex、OpenCode 至少有一条明确可操作的接入路径
- 仓库内有统一写策略，不依赖会话临时 prompt

## Phase 3: project policy

- [x] 增加默认 `.uni-edit.toml`
- [x] 增加 README
- [x] 增加 verify 工作流说明
- [x] 增加示例 edit spec

交付标准：

- 新仓库可直接复制本模板
- agent 和人类都能看懂如何使用

## Phase 4: 后续增强

- [x] 增加 `insert_before` / `insert_after`
- [x] 增加更严格的歧义编码处理（输出候选集并拒绝未锁定的歧义写入）
- [x] 增加 `verify --changed` 与 git 集成
- Deferred：MCP / plugin 级直接调用能力。ADR-0002 的验证前置条件已满足，
  但该能力仍需独立提案和优先级决策（ADR-0020）。
- [x] 增加更细粒度字节范围替换
- [x] CLI `--require-hash` 默认开，`--no-require-hash` opt-out（grill F5，2026-06-19）
- [x] CLI `read --lines START-END` 与 `inspect --field sha256`（grill F7，2026-06-19）
- [x] `read --lines` 输出分层：stdout `N:content`、JSON `text` 无编号、`lines[n].text` 作 anchor（ADR-0009，2026-06-19）
- [x] CLI `replace`/`apply --json` 输出内嵌 `verified` 字段（grill F8，2026-06-19）
- [x] CLI `apply -` stdin（grill F2/F3，ADR-0007）
- [x] bash-guard：收紧 `uni-edit ... &&` 后续命令的放行/检测（grill F1/F18，2026-06-19）
- [x] 链式 allowlist 宽模式：不实现；维持拆 Bash（grill F15/F18，见 permissions template）

## Grill 2026-06-19

Session `session-d`（consumer-repo-a）摩擦条目 F1–F18 已全部商讨。
原 findings 和 checkpoint 已在公开发布前移出仓库（见 ADR-0023 修订）；已实现结论见
ADR-0006 至 ADR-0009，未完成能力不再形成独立 backlog。

## 当前实现范围

当前已完成 Phase 1 到 Phase 3、Claude Code 硬约束 hooks，以及旧 Phase 4
中的结构化插入、歧义编码保护、`verify --changed` 和字节范围替换。

MCP 的 Phase 1 验证门槛已经满足，但通过门槛不等于批准实施。它与 daemon、
审计日志、跨文件事务、额外 adapter 和 AST 操作一样，需要另行提案。
Phase 1 使用反馈（consumer-repo-b session `session-a`）已修复：PostToolUse 仅在写操作 Bash 后触发 verify、会话级警告去重、skill 明确 CLI 路径与简短输出模板。详见 `docs/claude-code-integration.md` Phase 1 反馈小节。
ADR-0003：`scripts/install-cli-path.sh` 将 CLI 链到 `~/.local/bin`；消费仓可放 `./uni-edit` 包装。见 `docs/adr/0003-agent-cli-via-global-path.md`。

## Hardening program (2026-07-23)

ADR-0010 的 Stage 1/2 扩展门槛已完成；ADR-0020 随后要求先完成 S3.0
产品化基线。问题登记、证据、验收条件和状态 source of truth 均在活动登记表。

### Stage 1: trustworthy write boundary

- [x] S1.1 strict config/spec schema and recursive glob semantics
- [x] S1.2 path-based managed scope, root confinement, and non-overridable read proof
- [x] S1.3 baseline-aware verification and NUL-delimited Git paths
- [x] S1.4 candidate preflight, final compare-and-swap, and failure-without-write
- [x] S1.5 Bash guard regression hardening and explicit security boundary

### Stage 2: low-noise product workflow

- [x] S2.1 two-call read/write workflow and compact agent output
- [x] S2.2 minimal SessionStart policy, on-demand detailed skill, and consolidated hooks
- [x] S2.3 `init --scan`, `doctor`, `config check`, and `explain`
- [x] S2.4 UTF-8 semantic diff/preview and explicit-risk default scope

### Stage 3: productization and bounded expansion

ADR-0020 requires S3.0 to make the existing product releasable before feature
expansion:

- [x] S3.0.1 clean, CI-enforced Ruff and strict Mypy baseline (A34, ADR-0021)
- [x] S3.0.2 unified version, package/license hygiene, and multi-platform tag release pipeline (A33, ADR-0022)
- [x] S3.0.3 current-document reconciliation and automated consistency checks (A35, ADR-0023)

S3.0、S3.1、S3.3 与 S3.4 已完成。ADR-0026 批准基于实际使用摩擦推进 S3.3-S3.4；
S3.2/A30 继续等待真实消费者编码需求，不构成阶段阻塞：

- [x] S3.1 bounded agent reads and explicit encoding-detection evidence (A31-A32)
  - S3.1.1 complete: encoding confidence/evidence and uncertain-write gating
    (A31, ADR-0024).
  - S3.1.2 complete: default and configurable agent read budgets, line-aligned
    truncation, and actionable continuation metadata (A32, ADR-0025).
- [ ] S3.2 additional encodings with consumer fixtures (A30)
- [x] S3.3.1 exclusive verified managed-file creation (A36, ADR-0027)
- [x] S3.3.2 revision-bound zero-fuzz unified patch (A37, ADR-0028)
  - Acceptance covers parser grammar, target authority, stale/racing revisions,
    exact GBK/UTF-16/BOM/newline/EOF bytes, failure-without-write, dry-run,
    compact CLI output, and hook write/read-only classification.
- [x] S3.3.3 bounded literal anchor search reads (A38, ADR-0029)
  - Acceptance covers exact/non-overlapping occurrence semantics, bounded
    zero/multiple diagnostics and selected-window memory, 16 KiB/NUL/leading-dash
    argument boundaries, raw-byte UTF-8/GBK/UTF-16 revision, CRLF/LF/CR line
    coordinates, byte/token mandatory-span budgets, compact two-call patch flow,
    and quote-aware read-only hook classification.
- [x] S3.3.4 revision- and policy-bound read continuation (A39, ADR-0030)
  - Acceptance covers deterministic multi-page advancement, original range and
    limit preservation, canonical/shell-safe bounded tokens, config discovery
    and effective-policy drift, stale raw bytes, strict malformed/version/
    checksum/schema rejection, zero-progress loop prevention, compact/detailed
    CLI mutual exclusions, read-only hook classification, and failure-without-write.
- [x] S3.3.5 exact compact-envelope output budgets (A40, ADR-0031)
  - Acceptance covers raw UTF-8 stdout bytes and one LF, exact byte/token
    thresholds, maximal complete-line prefixes, full/focused/multi-page
    continuation, zero-progress and fixed-envelope failures, mandatory/optional
    find context, long path/config and risk metadata, JSON compatibility, and
    `uec2` budget-scope fail-closed behavior.
- [x] S3.4.1 all-preflight batch apply with conditional rollback (A41, ADR-0032)
  - Acceptance covers explicit version 2 and version 1 compatibility, same-root
    policy, per-target revision/candidate preflight, canonical/inode/config/root
    rejection, UTF-8/GBK/UTF-16/BOM/newline/mode preservation, dry-run and
    compact/detailed/plain output, full reverse rollback, external-change
    refusal with `partial_commit`, live final revisions, temp cleanup, and
    honest per-path rather than cross-path atomicity.
- [x] S3.4.2 compact shared bootstrap and adapter-specific doctor checks (A42, ADR-0033)
  - Acceptance covers one 662-byte source, sub-1KB SessionStart/OpenCode
    contexts, exact bootstrap reuse, on-demand full skill discovery, Gemini
    import, JavaScript syntax/execution, visible missing-bootstrap failure,
    all-host capability matrices, host-specific missing artifacts, Bash scope,
    and compact CLI evidence that
    only upgrades complete Claude to `hard_guardrail`.
- [x] S3.5 Rust read-only parity and release hardening (A43-A47, ADR-0038)
  - Acceptance covers exhaustive Python-strict GBK compatibility, help and
    plain/JSON/agent/field output parity, 27 recorded differential cases, a
    pinned Rust 1.94.1 toolchain, fmt/clippy/unit/release gates on Linux,
    macOS, and Windows, Cargo version parity, and generated documentation-tree
    exclusions.

## S4: complete native Rust product

- [x] S4.0 contract-first write corpus and harness (A48)
  - Backward-compatible complete-state, raw-stdin, mode/link/metadata, artifact,
    write-presentation, portable-vector, and harness self-test coverage.
- [x] S4.1 complete non-mutating Rust surfaces (A49)
  - Explain, verify, changed-file verification, diff, doctor, preview, Git,
    help, plain, JSON, agent, and structured-error parity.
- [x] S4.2 safe existing-file writer and replace (A50)
  - Pure candidate construction, metadata-aware staging, snapshot barrier,
    atomic replacement, reload/verify, fault injection, and replace parity.
- [x] S4.3 exclusive create and proposal init (A51)
  - O_EXCL absence proof, conditional cleanup/recovery, bounded scanning, and
    deterministic non-overwriting proposal creation.
- [x] S4.4 strict unified patch (A52)
  - Owned zero-fuzz parser, portable vectors, exact newline/EOF semantics,
    target authority, dry-run, and all output/source forms.
- [x] S4.5 structured apply and batch recovery (A53)
  - Strict v1/v2 schemas, all edit types, all-preflight staging/barrier,
    ordered commit, reverse conditional rollback, and partial recovery.
- [x] S4.6 complete parity and release certification (A54)
  - Full expanded corpus against both cores and mandatory fmt/clippy/unit/
    integration/release/install gates on Linux, macOS, and Windows.
- [x] S4.7 native distribution and default cutover (A55)
  - Four checksummed native targets, Python-free archive/install/hook smoke,
    versioned rollback, an explicit reference CLI, exact checksum assembly, and
    the fail-closed default cutover in af37df9 are mandatory release evidence.

## W: Windows native hardening

Execution details and commit gates are recorded in
docs/windows-hardening-roadmap.md.

- [x] W0 record A56-A63 and accept ADR-0052/ADR-0053
- [x] W1 restore Windows publication and creation correctness (A56, A60)
- [x] W2 restore Windows continuation and doctor behavior (A57, A58)
- [x] W3 repair native certification, host-valid tests, and install UX (A59, A61, A62)
- [x] W4 run complete release gates and close the hardening register

- Deferred proposals (not active backlog): MCP/daemon, audit log, new adapter
  transports, durable crash recovery, and AST-aware operations.

## E: agent ergonomics and typed editing

Dependency order, gates, and the typed contract are recorded in
docs/agent-ergonomics-roadmap.md under ADR-0054 (E0) and ADR-0055 (E0-R);
live status remains in the active register.

- [x] E0 freeze the typed ergonomics contract and measurement baseline (A64, ADR-0054)
  - Complete 2026-09-11: `corpus/typed_contract.json` freezes the operation
    families, error mapping, proof taxonomy, token envelope requirements,
    limits, and typed budgets; the `ergonomics_baseline` harness in the Rust
    product test tree measures all eight representative workflows and asserts
    the recorded host-independent call counts and output bytes plus warm
    latency ceilings; no transport, token, or proof implementation landed.
- [x] E0-R separate product and reference repository ownership (A65, ADR-0055)
  - Complete 2026-09-11 in three structural commits: the crates/ workspace
    relocation, the reference/python relocation with its own packaging, and
    the machine-enforced `scripts/ownership_checks.py` guardrail with
    CI-native-product/reference-package job naming; full Rust, Python,
    differential corpus, and documentation gates stayed green.

- [x] E1 typed MCP stdio transport (A66, ADR-0056)
  - Complete 2026-09-11: the `uni-edit-mcp` stateless JSON-RPC server in
    `crates/uni-edit-typed` serves the ten-tool E1 surface through the shared
    CLI presentation layer; conformance tests assert byte-identical results
    and error taxonomy against the CLI, and native archives ship and smoke
    the server with the handshake.
  - Acceptance covers the stateless JSON-RPC handshake and tool dispatch,
    the ten-tool E1 surface sharing the CLI presentation layer, byte-identical
    results and error taxonomy, native archive shipping with handshake smoke,
    unchanged CLI behavior, and transport overhead inside the E0 budgets.
- [x] E1.1 MCP absolute path contract (A68, ADR-0058)
  - Complete 2026-09-12: typed tool `file`/`config` arguments and apply-spec
    targets must be absolute; relative paths fail closed with
    `relative_path_rejected`; successful path-bearing results echo
    `resolved_path`; CLI relative-path behavior stays unchanged.
  - Acceptance covers the relative-path reject matrix, `resolved_path` echo,
    absolute-path CLI parity (advisory fields stripped), ADR-0056 amendment,
    and docs/register/checker updates.
- [x] E2 revision-bound selection tokens (A67, ADR-0057)
  - Complete 2026-09-11: the core `uest1` token module mints and strictly
    validates path/policy/revision/range/digest bindings, typed reads emit
    tokens for complete selections, typed token replacement publishes through
    the strict replace pipeline, and the fail-closed drift matrix passes.
  - Acceptance covers the `uest1` envelope with canonical payload and
    checksum, additive typed read emission for complete selections, the
    typed token replacement compiling through the strict replace pipeline,
    and the stale/tampered/cross-path/replay/drift fail-closed matrix.
- [x] E2.1 harden E0–E2 foundations before E3 (A69)
  - Complete 2026-09-12: ADR/roadmap document deferred discrete `uest1`
    bindings; typed/core tests thicken emission, encoding/EOF, oversized,
    and pure policy-drift coverage; ownership checks forbid typed/MCP under
    `reference/`; `certify_typed` exercises absolute read→replace and
    relative reject; stale baseline path and MCP candidate docs are fixed.
  - Deferred still: `uni-edit` → `uni-edit-reference` package rename,
    plugin-shipped `mcpServers`, and any `uest2` field additions.
- [x] E3 successor proofs for safe continued editing (A70, ADR-0059)
  - Acceptance: verified replace emits additive `changed_range` plus
    `uesp1` successor proof; in-scope `read -> replace -> replace` needs
    no middle read; out-of-scope, replay, external mutate, and
    policy/path drift fail closed; bare revision cannot substitute;
    proofs stay within 512 bytes; full-file reuse and patch/apply
    consumption remain deferred.
- [x] E4 transactional single-file typed apply (A71, ADR-0060)
  - Complete 2026-09-12 (E4.0): typed apply accepts `file`+`edits` beside
    legacy `spec`; non-overlapping selection-token (plus optional exact
    unique) edits compile against one immutable snapshot into one
    candidate/publish/verify; overlap/duplicate/mixed-revision fail
    closed; preview shares the compiler; agent apply emits
    `changed_range`+`successor_proof` with unioned prior scope.
  - Deferred beyond E4.0: successor-proof apply consumption landed as E4.1
    (A72); strict hunks landed as E4.2 (A73); zero-width insert/delete sugar
    promoted as E4.3 (A74); later full-E4 variants remain later slices.
- [x] E4.1 successor-proof apply consumption (A72, ADR-0060)
  - Complete 2026-09-12: typed transactional apply accepts non-overlapping
    `{successor_proof, text}` whole-scope edits (alone or mixed with E4.0
    selection-token / exact-unique ops) against one immutable snapshot;
    ADR-0059 scope/path/policy/revision checks fail closed before write;
    one candidate/publish/verify; preview shares the compiler without minting
    successor fields; agent apply still emits `changed_range`+`successor_proof`
    with unioned prior scope.
  - Deferred still: strict hunks landed as E4.2; zero-width insert/delete
    sugar, CLI apply-spec v1/v2 wire changes, cross-file atomicity, full-file
    observation reuse.
- [x] E4.2 strict hunk/patch fragments in apply (A73, ADR-0060)
  - Complete 2026-09-12: typed transactional apply accepts exclusive `{patch}`
    edits (alone or mixed with E4.0/E4.1 shapes) that compile strict
    unified-diff hunks onto one immutable snapshot; top-level `expect_hash`
    binds patch edits; overlap/stale hash/invalid patch fail closed before
    write; preview shares the compiler without minting successor fields;
    agent apply still emits `changed_range`+`successor_proof` with unioned
    prior scope.
  - Deferred still: zero-width insert/delete sugar promoted as E4.3; CLI
    apply-spec v1/v2 wire changes, cross-file atomicity, full-file observation
    reuse.
- [x] E4.3 zero-width insert/delete sugar (A74, ADR-0060)
  - Complete 2026-09-12: observed zero-width caret selection tokens insert with
    non-empty `text`; exact selections (or successor scopes) delete with empty
    `text`; `uest1` mint/validate allow empty selection text only for line-
    anchored carets; typed read mints carets only via explicit `insert_before`;
    unique empty-`old` stays rejected; overlap and bogus empty non-caret fail
    closed; preview shares the compiler without minting successor fields.
  - Deferred still: CLI apply-spec v1/v2 wire changes, cross-file atomicity,
    full-file observation reuse promoted as E4.4.
- [x] E4.4 full-file observation reuse (A75, ADR-0060)
  - Complete 2026-09-12: typed reads mint full-file `uest1` only for true
    whole-file observations (truncated text-path reads never invent full-file
    authority); verified writes may emit full-file `prior_scope` / `uesp1`
    within the 512-byte budget and fail closed with `successor_proof_too_large`
    rather than truncating or silently omitting; consumable by replace and
    transactional apply; preview still does not mint proofs. Destination
    E4.0–E4.4 is complete under ADR-0060.
  - Deferred still: CLI apply-spec v1/v2 wire changes, cross-file atomicity
    (ADR-0032).
- [x] E5 policy-gated deterministic quick replace (A76, ADR-0061)
  - Landed 2026-09-13: policy key `quick_replace` (default false) on defaults
    and rules; typed `uni_edit_replace` may omit `expect_hash` only when the
    resolved rule opts in and encoding is explicit low-risk UTF-8/ASCII; exact
    unique non-empty `old`/`new`; zero/repeated matches and publication races
    fail closed; `explain` reports flag and availability; non-opt-in returns
    `quick_replace_not_allowed` toward the normal read-proof workflow.
  - Deferred still: E6 bounded resolver and E7 candidate tokens.
- [x] E6.0 bounded patch resolver resolve-only (A77, ADR-0062)
  - Complete 2026-09-12: core `patch_resolver` + typed `uni_edit_resolve_patch`
    search within E0 line/byte windows for exact old-side context/remove text;
    unique relocation returns `resolved_diff` plus evidence; ambiguous matches
    return capped structural locations; whitespace/newline/oversized-window/
    stale-hash cases fail closed; no write path and no `uect1`; zero-fuzz
    `patch` semantics unchanged.
- [x] E6.1 bounded patch resolver resolve+commit (A77, ADR-0062)
  - Complete 2026-09-13: optional `commit`/`dry_run` on `uni_edit_resolve_patch`
    apply or preview the unique `resolved_diff` on the same immutable snapshot
    via the existing strict patch / publication barrier; ambiguity and fail-
    closed resolve paths never write; adversarial two-match coverage added;
    destination E6.0–E6.1 complete and A77 done; E7 `uect1` still deferred.
- [x] E7.0 revision-bound candidate tokens (A78, ADR-0063)
  - Complete 2026-09-13: core `uect1` candidate tokens (max 1024 bytes, ≤8)
    mint from find and patch-resolver ambiguity; typed replace exclusive
    `{candidate_token,text}` consume; oversized mint omit+`candidates_truncated`;
    `locations` retained; occurrence and zero-fuzz patch unchanged.
- [x] E7.1 candidate-token narrowing and TxEdit (A78, ADR-0063)
  - Complete 2026-09-13: exact find-side narrowing filters candidates without
    auto-picking; `TxEdit::CandidateToken` consumed by transactional
    apply/preview; destination E7 complete and A78 done; residual A30/S3.2 only.
- [x] Repair round: F01-F15 hardening and conformance closure (A79, ADR-0064)
  - Complete 2026-09-13: snapshot-span token/proof replacement, mapped successor
    scopes with explicit omission, revision-bound transactional old/new edits,
    full-strictness transactional patch compilation, char-boundary-safe E7 with
    byte-exact narrowing and full-span `within_lines`, revision-bound pure-insert
    resolve plus whole-diff validation, pre-write typed result budget
    (`response_too_large`), exact-only quick replace, continuation-derived
    selection tokens, reference-path ownership checks, host-portable corpus token
    masking, refreshed E0 baseline plus typed-transport call-budget measurement,
    and four-target CI evidence (fmt/clippy/test/golden corpus/packaging/archive
    smoke per platform).
- [x] Standalone ergonomics repair (A80, ADR-0065)
  - Complete 2026-09-18: config-less create fixed at the `discover_config` root
    with a rollback-guard regression; replace ambiguity and miss errors carry
    the shared bounded location report (`matches`, `locations`,
    `locations_truncated`, `revision`, `searched_bytes`, whitespace hint)
    across the structured, quick-replace, and transactional paths;
    `error_next_action` split into Cli/Typed surfaces with a traversing
    no-CLI-flags test; typed `content[0].text` reduced to a one-line summary
    behind `UNI_EDIT_TYPED_LEGACY_TEXT` with the frozen result budget
    unchanged (20-line read 4309 -> 2205 bytes); typed `resolve_patch`
    dry-run projected through the shared agent patch preview (5254 -> 2306
    bytes); verify/resolver/successor-proof documentation clarified and E8
    candidates filed on the roadmap.
- [x] Honest doctor verdicts and batch commit status (A84, ADR-0071)
  - Complete 2026-09-26: a missing `.uni-edit.toml` is a doctor warning
    (every path unmanaged) while an unloadable or explicitly named config
    stays a failure; the agent/typed doctor projection carries `root` and
    non-pass `findings` (name/status/message/action); the typed one-line
    summary opens with `ok=false` plus `failures=`/`warnings=` for
    error-free failing verdicts and puts `status=` before error messages;
    batch failures carry `status` (`partial_commit` / `not_committed`) with
    a matching `next_action`.
- [x] Batch plans in memory and publishes each file once (A86, ADR-0072)
  - Complete 2026-12-05: `uni_edit_batch` plans every step against
    in-memory file states and publishes each changed file once, so a
    failing step leaves nothing half-written; `revision_of` threads one
    file's state without a line scope; batch-internal reads are never
    truncated by the response budget; failures name the failing step.
    Field evidence in the 2026-12-04 Devin/Kiro session audit.
- [x] Write results and read credentials are slim by default (A87, A88, ADR-0073)
  - Complete 2026-12-05: the `changed_range` echo is capped at 2048 bytes
    with per-edit `changed_ranges` above the cap, so scattered typed
    `uni_edit_apply` edits and large replacements are written instead of
    refused; the pre-write estimate measures the typed projection;
    `uni_edit_read` mints selection tokens only on `mint_token: true`.
- [x] Text is the default result channel and reads page to fit the host (A89, ADR-0074)
  - Complete 2026-12-05: `UNI_EDIT_TYPED_CONTENT` = `text` (default, one
    complete channel) / `json` / `summary`; text-mode reads are a JSON
    metadata line plus `NUMBER|text` lines with an exact-JSON fallback;
    typed reads are budgeted by the serialized result, honor
    `UNI_EDIT_TYPED_MAX_CONTENT_BYTES`, and page instead of failing with
    `response_too_large`.
- [x] The typed surface describes itself to the agent (A90, A91, ADR-0075)
  - Complete 2026-12-05: `initialize` returns workflow `instructions`; the
    tool listing puts the six edit-path tools first within a cut listing,
    drops internal labels, explains every edit-path parameter and spells
    out batch step shapes; typed errors gain next-step wording for proof,
    token, encoding and size failures, and shape errors list what is
    accepted.
- [x] A committed multi-edit apply never panics while deriving its result (A92, ADR-0073)
  - Complete 2026-12-05: `locate_replace_spans` uses checked slicing, so a
    multi-edit CLI or legacy-spec apply on multi-byte text reports its
    committed write instead of panicking after publication.
- [x] The skill is a short core with MCP templates and a separate reference (A93, ADR-0076)
  - Complete 2026-12-05: `SKILL.md` cut from 21.7 KB to 6.4 KB with one
    copyable call per MCP edit tool and a corrected decision table; detail
    moved to `REFERENCE.md`; the setup skill covers the result-channel
    variables; current docs describe the batch and result behavior.
- [x] Encoding damage is reported where it happens (A94, ADR-0077)
  - Complete 2026-12-05: `verify --changed` fails unmanaged files that no
    longer decode, flipped encoding, or gained U+FFFD against the Git
    baseline; reads flag `replacement_characters`; typed decode errors name
    the first bad line; the hook core accepts Devin's tool names and block
    format.
- [x] Telemetry records what the host received, and a host-side audit covers the rest (A95, ADR-0078)
  - Complete 2026-12-05: additive `wire_bytes` / `content` / batch `status`
    event fields and one path spelling per file; the report measures
    recovery, large responses and sessions ending in an error;
    `scripts/host_session_audit.py` counts host-side effects per Devin
    session.
- [x] Git never converts line endings in this repository (A96, ADR-0079)
  - Complete 2026-12-05: a root `.gitattributes` with the single rule
    `* -text` keeps working-tree bytes equal to the committed bytes on
    hosts with `core.autocrlf=true`, so the repository's own LF rules hold
    on a fresh Windows clone.
- [x] The Windows installer upgrades under a running host and runs under Windows PowerShell 5.1 (A97, ADR-0051)
  - Complete 2026-12-05: a completed switch exits 0 and names a copy that a
    running server still holds instead of failing on it, and the next run
    removes that copy; `install.ps1` no longer needs a .NET method that
    Windows PowerShell 5.1 lacks; the installer tests run under every
    installed PowerShell.
- [x] Native archives carry third-party license notices (A98, ADR-0080)
  - Complete 2026-12-05: `THIRD-PARTY-LICENSES.txt` is generated from the
    locked dependency graph, committed, checked in the quality job and
    carried by every native archive next to `LICENSE`; the three crates
    declare `license = "MIT"`.
- [x] The certification gate passes on hosted runners (A99, ADR-0050)
  - Complete 2026-12-05: two Rust tests and the SessionStart budget test no
    longer depend on the checkout or temporary directory path, every CI job
    that runs cargo installs the toolchain file's components up front, and
    a hosted run passed every job on all four targets.
- [x] CLI test helpers accept a child that exits before reading stdin (A100, ADR-0050)
  - Complete 2026-12-05: five helpers accept `BrokenPipe` when the child
    rejected its arguments before the stdin payload was written; the race
    failed the v0.1.0 tag run once on Linux.
- [x] `bootstrap.sh` finishes in a shell without a terminal (A101, ADR-0051)
  - Complete 2026-12-05: the PATH question is asked only when `/dev/tty`
    can be opened, and the POSIX bootstrap script has its first tests.
- [x] The Linux archives are static, and every archive is built for the triple it names (A102, ADR-0081)
  - Complete 2026-12-06: `x86_64-unknown-linux-musl` and
    `aarch64-unknown-linux-musl` replace the gnu archive, every CI row sets
    `CARGO_BUILD_TARGET` to its own triple, and the notices of the Rust
    standard library and musl libc travel with the archives.
- [x] `diff` compares a tracked file in a subdirectory with its baseline on Windows (A103, ADR-0042)
  - Complete 2026-12-06: the path used in Git object names is built with
    forward slashes on every platform.
- [x] `bootstrap.ps1` finishes when PowerShell cannot prompt, and CI installs every archive through its bootstrap script (A104, ADR-0051)
  - Complete 2026-12-06: the Windows script no longer depends on a prompt,
    on `Get-FileHash` or on `Expand-Archive`, accepts a mirror, and
    `scripts/bootstrap_smoke.py` runs the README command without a terminal
    on all five targets.
- [x] The reference package builds with a patched build backend (A106, ADR-0022)
  - Complete 2026-12-06: `setuptools==84.2.1` and `wheel==0.48.0` replace the
    versions named by five advisories; builds stay reproducible.
- [ ] A write to the active configuration file reports its completed write as completed (A105)

Each checked item requires focused tests, relevant full regression, an ADR or ADR amendment, documentation/status updates, and a dedicated commit.
