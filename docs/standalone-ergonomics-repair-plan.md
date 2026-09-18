# Standalone 体验与错误反馈修复方案（2026-09-18）

本文件是交付给修复执行者（可以是另一个模型）的完整工作说明。它来自两份
独立的 MCP 实测报告，并已逐条对照源码核实。每个问题都包含：通俗解释、
代码证据、修复方案、跨平台注意事项、测试与校验、验收标准。

执行者阅读顺序：先读「全局约定」，再按 P1 → P5 顺序逐项实施，每项独立提交。
P6 只做文档与文案，不改行为。

---

## 全局约定

### 分支与提交

- 基于 `codex/agent-ergonomics-roadmap` 开新分支，例如
  `fix/standalone-ergonomics-2026-09`。
- 每个 P 项一个提交；提交信息格式沿用仓库惯例：
  `fix: <一句话> (A80, ADR-00xx)`。A 编号与 ADR 编号见「文档同步」。
- 不要合并多个 P 项到一个提交，方便逐项回滚。

### 编辑工具约束

仓库根 `CLAUDE.md` 要求托管文件必须通过 `./uni-edit read/patch/replace`
编辑，不要用编辑器直接保存。Rust 源码与 Markdown 都适用。

### 跨平台总则

CI 在四个原生目标上跑（`.github/workflows/ci.yml` 的 `native-product`）：
Linux x86_64、macOS arm64、macOS x86_64、Windows x86_64 MSVC。
每一项改动都要满足：

1. 路径拼接一律用 `Path::join`，不要手写 `/` 或 `\`。
2. 路径比较一律先过 `config::resolve_lexical`，不要直接比较 `PathBuf`。
   Windows 下同一路径可能带 `\\?\` 前缀或大小写差异。
3. 测试用 `tempfile::tempdir()` 造工作区，不依赖 `/tmp`。
4. 测试断言文件内容时用字节比较，不要假设行尾是 LF。断言 JSON 输出时
   只比较字段，不比较整段字符串。
5. 断言错误消息里出现的路径时用 `display_path` 的结果或只断言错误码。
6. 新增的 corpus 用例要用现有的 host-portable 掩码机制（见
   `corpus/README.md`），不要把绝对路径写进期望值。

### 全局校验命令

每个 P 项完成后、以及全部完成后，都跑一遍下面的命令，全部通过才算完成。
在 Windows 和至少一个 POSIX 系统各跑一次，或者推到 CI 看四目标结果。

```bash
cargo fmt --manifest-path crates/Cargo.toml --all -- --check
cargo clippy --manifest-path crates/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path crates/Cargo.toml --locked
cargo build --manifest-path crates/Cargo.toml --release
python corpus/runner.py --cli crates/target/release/uni-edit-rs      # POSIX
python corpus/runner.py --cli crates/target/release/uni-edit-rs.exe  # Windows
python scripts/docs_checks.py
```

### 文档同步（docs_checks 会强制检查）

`scripts/docs_checks.py` 对文档有硬约束，改代码后必须同步，否则检查失败：

1. 在活动登记册 `docs/findings/2026-07-23-deep-audit-and-roadmap.md` 的
   问题表新增一行 `A80`，状态先写 `in_progress`，全部落地后改 `done`。
   同时修改 `scripts/docs_checks.py` 里 `expected_issues` 的
   `range(1, 80)` 为 `range(1, 81)`，并在进行中时把 `A80` 加入
   `EXPECTED_IN_PROGRESS_ISSUES`，完成后移除。
2. 在 `docs/implementation-plan.md` 增加对应的执行步骤，用 `- [x]` 勾选。
3. 新建一个 ADR 记录 P1、P2、P4、P5 的决策，编号顺延现有最大编号
   （当前最大为 0064），状态 `Accepted`。文档中引用 ADR 编号时必须指向
   已存在的文件，否则检查失败。
4. `docs/README.md` 的 roadmap 一行末尾追加一句本轮摘要。

---

## P1. `create` 在无配置目录下必定失败（真 bug，最高优先级）

### 通俗解释

`create` 在写文件之前会先"规划"一次（记下当前生效的配置是哪个），写完
之后再"复核"一次，确认配置没被别人中途改掉。问题在于"找配置"的函数
对不存在的路径和存在的路径给出的"根目录"不一样：文件还没创建时它把
文件路径本身当作根目录，文件创建后它把父目录当作根目录。两次结果不同，
`create` 就误以为配置被改了，报 `concurrent_modification`，然后把刚
创建的文件回滚删掉。只要目录里没有 `.uni-edit.toml`，这个错误必现。
与是否 git 仓库无关。

报错文案也误导：它说"configuration changed after planning"，并让用户
"重读目标文件"，但目标文件根本不存在。

### 代码证据

- `crates/uni-edit-core/src/config.rs:224-226`：`discover_config` 只在
  `current.is_file()` 为真时才取父目录。文件不存在时 `is_file()` 为假，
  `current` 保持为文件路径。
- `crates/uni-edit-core/src/config.rs:236-237`：无配置时
  `root_dir: current`，因此两次调用的 `root_dir` 不同。
- `crates/uni-edit-core/src/publication.rs:594-603`：
  `assert_configuration_unchanged` 重新 `discover_config` 并比较
  `root_dir`，不等即报错。
- `crates/uni-edit-cli/src/create_cli.rs:36` 是规划阶段调用，`:68-69`
  是创建后回调里的复核调用。
- `crates/uni-edit-core/src/creation.rs:246-255`：复核失败后回滚删除文件。
- 有配置时 `root_dir` 来自 `config_path.parent()`
  （`config.rs:396-400`），两次一致，所以只有无配置场景触发。
- 现有测试全部预先写入 `.uni-edit.toml`
  （`crates/uni-edit-typed/tests/typed_conformance.rs:21`、
  `crates/uni-edit-cli/tests/ergonomics_baseline.rs:38-41`），没有覆盖。

### 修复方案

在 `discover_config` 里把"起点目录"的判定改为：

```rust
let resolved = resolve_lexical(start_path);
let mut current = if resolved.is_dir() {
    resolved.clone()
} else {
    // 文件存在但不是目录，或者路径尚不存在（create 的目标）：
    // 都从父目录开始向上查找。
    resolved.parent().map(Path::to_path_buf).unwrap_or(resolved.clone())
};
```

这样不管目标文件是否已存在，起点都是同一个父目录，`root_dir` 两次一致。

注意事项：

- `start_path` 是目录时（例如 `init --scan` 或 `doctor` 传目录）行为不变。
- 不要在这里用 `exists()` 判断然后区别处理，因为 `create` 的目标在两次
  调用之间恰好从不存在变为存在，任何依赖"是否存在"的分支都会重现这个 bug。
- `create` 路径的 `next_action` 应当是"检查 .uni-edit.toml 是否在创建
  过程中被修改，然后重试 create"，而不是"重读目标文件"。这条文案改动
  归入 P3，这里只改根因。

### 跨平台注意

- Windows 下 `resolve_lexical` 可能返回带 `\\?\` 前缀的路径，`parent()`
  对这种路径仍然正确，但盘符根 `C:\` 的 `parent()` 是 `None`，
  `unwrap_or` 分支要保留。
- 测试里目标路径要用 `tempdir().path().join("new.txt")`，不能写死分隔符。

### 测试

1. 新增单元测试 `config.rs` 内：对同一个不存在的文件路径调用
   `discover_config`，然后创建该文件，再调用一次，断言两次 `root_dir`
   经 `resolve_lexical` 后相等。
2. 新增 CLI 集成测试 `crates/uni-edit-cli/tests/create_cli.rs`（文件不
   存在则新建）：在没有 `.uni-edit.toml` 也没有 `.git` 的临时目录里执行
   `create new.txt --content-file -`，断言退出码 0、`ok: true`、文件存在
   且内容字节精确。再断言 revision 与随后 `read` 返回的一致。
3. 新增 typed 测试 `crates/uni-edit-typed/tests/typed_conformance.rs`：
   同样的无配置工作区，调用 `uni_edit_create`，断言 `structuredContent.ok`
   为 true。这是报告里实际失败的入口，必须覆盖。
4. 回归保护：在有 `.uni-edit.toml` 的工作区中，创建过程中真的改写配置
   文件，断言仍报 `concurrent_modification` 并且目标文件被回滚删除。这
   保证修复没有把守卫一起删掉。可以复用 `creation.rs` 测试里的
   `CreationIo` 注入回调，在 validate 回调前改写配置。
5. 手工复现步骤（修复前应失败、修复后应成功），Windows 与 POSIX 各做一次：

```bash
mkdir standalone && cd standalone
printf 'hello\n' | ../uni-edit create new.txt --content-file - --agent
```

### 验收标准

- 上述 5 条测试全绿。
- 四个 CI 目标全绿。
- `doctor` 在无配置目录下仍报 `failures: ["config"]`，这是有意为之，
  不要顺手改掉。

---

## P2. `replace` 的歧义与未命中错误缺少上下文

### 通俗解释

当要替换的文本在文件里出现多次，`replace` 只说"匹配了 4 次，请指定
occurrence"，不告诉你这 4 处分别在第几行、长什么样。调用者只能重新读
文件自己数。而 `read --find` 和 `resolve_patch` 在同样情况下已经会附带
候选位置列表，`replace` 只是没接上同一套机制。

未命中时只说"target text not found"，没有任何提示。这一项先不做模糊
匹配建议（属设计变更，见 P6），只补最基础的诊断信息。

### 代码证据

- `crates/uni-edit-core/src/structured_edit.rs:456-459`：
  `resolve_occurrence` 返回的 `ambiguous_match` 没有 details。
- `crates/uni-edit-core/src/structured_edit.rs:440-443`：`target_not_found`
  没有 details。
- `crates/uni-edit-core/src/quick_replace.rs:136-151` 与
  `crates/uni-edit-core/src/transactional_apply.rs:559-578` 是同样的
  两处错误，同样没有 details。
- 对照：`crates/uni-edit-core/src/read.rs:1103-1124` 的 `ambiguous_match`
  带 `locations`、`candidates`、`matches`、`revision`；位置计算函数是
  `read.rs:835` 的 `compact_match_locations` 与 `read.rs:892` 的
  `compact_match_candidates`。

### 修复方案

1. 把 `compact_match_locations` 从 `read.rs` 提升为核心公共函数
   （例如放到 `structured_edit.rs` 或新建 `match_report.rs`），`read.rs`
   改为调用它。不要复制粘贴一份。
2. `structured_edit.rs`、`quick_replace.rs`、`transactional_apply.rs`
   三处 `ambiguous_match` 全部改为 `UniEditError::with_details`，附带：
   - `matches`：总数
   - `locations`：每个候选的 `occurrence`、`line`、`column`，加上该行
     的截断文本预览（沿用 `read.rs` 现有的截断长度）
   - `locations_truncated`：候选超过上限时为 true
   - `revision`：当前 sha256
   上限沿用 `read.rs` 现有常量，不要新造一个数字。
3. `target_not_found` 附带 `revision` 和 `searched_bytes`（文件字节数），
   并且当传入的 `old` 含有前导或尾随空白时，附带
   `hint: "old text has leading/trailing whitespace; check indentation"`。
   这是报告里实际踩到的坑（多缩进 4 格），零成本可以提示。
4. 透传到 typed 层不需要额外改动：`crates/uni-edit-typed/src/lib.rs:132-136`
   已经把 `error.details` 全部塞进响应。
5. 候选 token（`uect1`）是否也要在 replace 歧义时签发：不做。那是
   E7 的 find 侧设计，replace 侧只补位置信息。

### 跨平台注意

- 行号计算要走现有的字节精确行模型（ADR-0064 已把 `within_lines` 改为
  同时识别 CRLF），不要新写按 `\n` 切分的逻辑。
- 预览文本要在 char 边界截断，`read.rs` 已有实现，复用即可。中文与
  GBK 文件的候选预览不能 panic（ADR-0064 的 F 系列教训）。

### 测试

1. `crates/uni-edit-core/tests/apply_spec.rs` 或新文件：构造一个含 3 次
   `data` 的文件（其中一行是中文、文件为 CRLF），执行无 occurrence 的
   replace，断言错误码 `ambiguous_match` 且 `locations` 长度为 3、每个
   `line` 正确、预览不含换行符。
2. 同一文件用 GBK 编码再跑一次，断言不 panic 且行号一致。
3. `target_not_found` 用带尾随空格的 `old` 触发，断言 `hint` 存在。
4. `quick_replace` 与 `apply` 事务路径各补一个歧义用例，保证三处一致。
5. corpus 新增 `replace-ambiguous-reports-locations.json` 用例，期望值
   只固定 `error`、`matches`、`locations[*].line`，不固定路径。
6. 现有 `read --find` 测试必须无改动通过，证明函数提升没有改语义。

### 验收标准

- 报告里的场景（4 次 `data`）一次报错即可拿到全部候选行号，不需要重读。
- 响应体积仍在 `MAX_TYPED_RESULT_BYTES` 之内（`lib.rs:141` 的 65 536），
  用最坏情况（候选上限打满）验证一次。

---

## P3. `next_action` 是 CLI 文案，MCP 场景下不可执行

### 通俗解释

错误响应里有个 `next_action` 字段，本意是告诉调用者"下一步怎么做"。
但它的文案是给命令行用户写的，出现 `--agent`、`--json`、
`uni-edit init --scan` 之类参数。MCP 工具调用里没有这些参数，模型照做只
会再撞一次。另外它有一条兜底文案"Retry with --json and inspect the
reported file profile"，凡是没专门写的错误码都返回这句，跟错误内容无关。

### 代码证据

- `crates/uni-edit-cli/src/entry.rs:556-689`：`error_next_action` 全部
  文案。`:561` "read --agent"，`:688` 兜底文案，`:604`、`:617`、`:624`、
  `:628` 等均为 CLI 参数。
- `crates/uni-edit-typed/src/lib.rs:21` 直接导入，`:129` 以
  `(code, false, false)` 调用，没有 MCP 分支。
- 只有 `relative_path_rejected`（`entry.rs:619-621`）提到 "typed MCP
  surface"，其余一律 CLI 语气。

### 修复方案

1. 把 `error_next_action` 改为接受一个 `Surface` 枚举参数：
   `Surface::Cli` 与 `Surface::Typed`。原有两个 bool 保留语义，可以合并
   进一个 `NextActionContext { surface, find_read, continuation_read }`。
2. 为每条文案维护 CLI 与 Typed 两个版本。Typed 版本用工具名和参数名：
   - `hash_mismatch` / `hash_required`：
     "Call uni_edit_read on this file, then retry with expect_hash set to
     the returned revision."
   - `concurrent_modification`：需要按 reason 细分。P1 修复后正常场景不
     再出现；仍出现时文案改为 "The active .uni-edit.toml changed during
     the operation. Confirm the configuration, then re-read (existing file)
     or retry create (new file)."
   - `ambiguous_match`（replace 侧）：
     "Choose one of the reported locations and retry with occurrence set."
   - `target_not_found`：
     "old text must match the file byte-for-byte including indentation;
     re-read the exact lines with uni_edit_read and copy them verbatim."
   - `not_git_repository`：
     "This directory is not a git repository; diff and verify --changed are
     unavailable. Use uni_edit_read to confirm the current content."
   - `config_not_found`：
     "Run `uni-edit init --scan` in a shell to generate a configuration
     proposal; the typed surface cannot initialize configuration."
     这一条保留 CLI 命令是正确的，因为 MCP 确实没有 init 工具，但要明说。
   - 兜底文案改为
     "Inspect the error and message fields; no automatic recovery applies."
     不要再提 `--json`。
3. `error_json`（`lib.rs:122-137`）改为传 `Surface::Typed`。CLI 路径
   `entry.rs:705` 传 `Surface::Cli`。
4. 检查 `quick_replace` 被拒时的响应：报告指出外层 `next_action` 是兜底
   文案而真正的指引在 message 里。修复方式是为该错误码（找到
   `quick_replace.rs` 返回的具体 code）加一条专门文案，让 `next_action`
   与 message 一致。

### 跨平台注意

无平台差异。但 corpus 里有多个用例固定了 `next_action` 文本
（`corpus/cases/replace-stale-hash.json`、`read-missing-file.json`、
`replace-requires-hash.json` 等，用 `grep -rl "read --agent" corpus`
可全部列出）。这些是 CLI 用例，CLI 文案若不变则不受影响；若调整了 CLI
文案，必须同步更新期望值并在四个平台重跑 corpus。

### 测试

1. 单元测试：对每一个在 `error_next_action` 中出现的错误码，断言
   Typed 版本文案不包含子串 `--agent`、`--json`、`--help`、`--occurrence`。
   用一个遍历表实现，防止以后新增错误码时漏掉。
2. typed 测试：触发 `hash_mismatch`、`ambiguous_match`、
   `target_not_found`、`not_git_repository` 四种错误，断言
   `structuredContent.next_action` 是 Typed 文案。
3. 现有 CLI corpus 全部通过。

### 验收标准

- Typed 层任何错误响应的 `next_action` 不出现 CLI 参数（`config_not_found`
  的 shell 命令除外，且文案已明说需要在 shell 执行）。
- 兜底文案不再提 `--json`。

---

## P4. MCP 响应把同一份 JSON 返回两遍

### 通俗解释

MCP 协议允许工具同时返回"给人看的文本"和"给程序用的结构化数据"。
uni-edit 目前把完整 JSON 原样放进两个位置，模型看到的每个响应都是双份。
读一个文件等于文件内容贴两遍，报错也贴两遍。这是最大的固定开销来源，
每次调用都发生。

需要说明：MCP 规范建议返回 `structuredContent` 时"应当"在 `content`
里也放一份序列化 JSON，用于兼容不支持结构化输出的老客户端。所以这不是
bug，而是取舍。本方案选择让 `content` 变成一行短摘要而不是完整 JSON，
并保留一个开关恢复旧行为。

### 代码证据

- `crates/uni-edit-typed/src/lib.rs:112-120`：`tool_result` 同时写入
  `content[0].text = compact_json(payload)` 与 `structuredContent = payload`。
- `crates/uni-edit-typed/src/lib.rs:139-141`：常量注释承认这个重复，并且
  65 536 字节的响应预算是按含重复的整行计算的。
- `corpus/typed_contract.json` 冻结了预算数值。

### 修复方案

1. `tool_result` 的 `content[0].text` 改为一行摘要，格式固定：
   - 成功：`ok revision=<sha256前12位> changed=<bool> path=<display_path>`，
     read 类响应附 `lines=<n>`，写类响应附 `candidate_revision` 或
     `successor_proof=omitted|present`。
   - 失败：`error=<code> <message>`。
   摘要由各工具的 payload 字段推导，缺字段就省略，不要 panic。
2. `structuredContent` 保持完整，不改任何字段。所有现有 typed 测试读的
   都是 `structuredContent`（`typed_conformance.rs:43-45`），不受影响。
3. 增加环境变量 `UNI_EDIT_TYPED_LEGACY_TEXT=1`，设置后恢复旧行为
   （content 里放完整 JSON），给依赖旧行为的客户端一个退路。默认关闭。
4. `MAX_TYPED_RESULT_BYTES` 数值不变，仍按整行计算。改动后同样的 payload
   占用会下降约一半，属于放宽，不会让原本通过的响应变成超预算。
5. 更新 `corpus/typed_contract.json` 里关于 content/structuredContent 重复
   的说明文字，以及 `lib.rs:139-141` 的注释。

### 跨平台注意

- 摘要里的 `path` 用 `display_path`，不要用原始 `PathBuf`，避免 Windows
  的 `\\?\` 前缀进入文本。
- typed 测试通过真实 stdio 跑（ADR-0064 要求），在 Windows 上要确认
  content 文本没有被 CRLF 污染：摘要必须不含换行符。

### 测试

1. typed 测试：对 read、replace、create、错误四种响应，断言
   `content[0].text` 不含 `{`，长度小于 200 字节，且不含 `\n`。
2. typed 测试：设置 `UNI_EDIT_TYPED_LEGACY_TEXT=1` 后，断言
   `content[0].text` 与 `structuredContent` 序列化一致。
3. 现有 per-response 字节断言（ADR-0064 R 系列）需要刷新基线；新基线
   应当明显低于旧基线，把两组数字写进 ADR 作为证据。
4. `corpus/runner.py` 与 `crates/uni-edit-typed/tests/typed_stdio.rs`
   全部通过。

### 验收标准

- 一次 20 行文件的 `uni_edit_read`，响应总字节数下降至少 40%。在 ADR
  里记录改前改后的实测数字。
- 有开关可以恢复旧行为。

---

## P5. `resolve_patch` 预览返回两份完整文件画像

### 通俗解释

`resolve_patch` 的 dry_run 模式本意是让调用者看一眼"解析后的补丁长什
么样、会改哪几行"。但它把改前和改后两份完整文件画像（编码证据、换行统
计、编码候选等所有字段）都塞进响应，一次单行预览约 4 KB。同一功能的
`patch --dry-run` 在 agent 投影里已经把这些裁掉了，只是 `resolve_patch`
没有走同一个投影。

### 代码证据

- `crates/uni-edit-core/src/candidate.rs:52-90`：`preview_payload` 写入
  `before_profile`（`:66-69`）与 `profile`（`:70-73`），都是 `to_map()`
  全量。
- `crates/uni-edit-core/src/patch_resolver.rs:255-256`：dry_run 走
  `preview_payload`。
- `crates/uni-edit-typed/src/lib.rs:941-942`：非 commit 时
  `projected = payload` 原样返回。
- 对照：`crates/uni-edit-cli/src/patch_cli.rs:346-360` 的
  `agent_patch_preview` 只拷贝 `profile_changes`、`diff` 等精简字段。
- 依赖方：`crates/uni-edit-cli/tests/apply_preview_cli.rs:138` 与
  `crates/uni-edit-cli/tests/semantic_diff.rs:194,236` 断言 `--json` 模式
  下 `before_profile` 存在；`crates/uni-edit-cli/src/apply_cli.rs:515`
  断言 agent 投影里不存在。也就是说"`--json` 全量、agent/typed 精简"
  已经是既定契约，`resolve_patch` 是漏网的。

### 修复方案

1. 把 `agent_patch_preview` 提升为公共投影函数（放到 core 或 cli 的公共
   模块），`patch_cli.rs` 与 `resolve_patch` 的 typed 路径都调用它。
2. `lib.rs:941-942` 的 dry_run 分支改为
   `projected = agent_patch_preview(&payload)`，并额外保留 `resolve_patch`
   特有的字段：`resolved_diff`、`evidence`、`shift`、`candidates` 等
   （以 `patch_resolver.rs` 实际返回的键名为准，先 grep 一遍）。
3. CLI 的 `resolve-patch --json` 保持全量，`--agent` 用精简投影，与
   `patch` 一致。
4. 不新增 `verbose` 开关。既有契约就是"`--json` 全量、agent 精简"，再
   加一个开关会多一条需要维护的路径。

### 跨平台注意

无平台差异。`resolved_diff` 文本里的行尾要保持文件原有行尾，现有逻辑
已处理，改投影时不要重新序列化 diff。

### 测试

1. typed 测试：对一个行号偏移 1 行的 diff 调用 `uni_edit_resolve_patch`
   dry_run，断言响应不含 `before_profile` 与 `profile`，但含
   `profile_changes`、`resolved_diff`、`evidence`、`candidate_revision`。
2. 断言同一请求 commit 后的 `revision` 等于 dry_run 的
   `candidate_revision`（报告验证过这一点，保住它）。
3. CLI 测试：`resolve-patch --json` 仍含 `before_profile`；`--agent` 不含。
4. 现有 `apply_preview_cli.rs`、`semantic_diff.rs` 无改动通过。

### 验收标准

- 报告里的单行预览场景，typed 响应从约 4 KB 降到 1 KB 以内。数字写进 ADR。

---

## P6. 只改文档与文案，不改行为

以下几项报告提出了，但属于设计变更或语义澄清，本轮不动代码逻辑，只把
事实写清楚，避免用户产生错误预期。

### P6.1 `verify` 与 `diff` 在非 git 目录的语义

通俗解释：`verify FILE` 从来只做文件画像校验（编码、换行、BOM 是否符合
规则），不碰 git；`verify --changed` 和 `diff` 才依赖 git。报告误以为
`verify` 静默退化，实际是文档没有把两者分开说。

改动：`README.md` 与 `docs/claude-code-integration.md` 里 verify 的说明
分成两段，明确 `verify FILE` 不需要 git、`verify --changed` 与 `diff`
需要 git 且在非 git 目录报 `not_git_repository`。代码位置供核对：
`crates/uni-edit-core/src/verify.rs:8-14`、
`crates/uni-edit-cli/src/verify_changed.rs:17`、
`crates/uni-edit-core/src/semantic_diff.rs:26`。

### P6.2 `resolve_patch` 的能力边界

通俗解释：它只能修"行号偏了不超过 10 行"的补丁，而且要求删除行和上下
文行与文件内容逐字相等。内容记错一个字符它救不了。这是有意设计（ADR-
0062 的 bounded resolver），但用户不知道边界在哪。

改动：在 `README.md` 的 resolve_patch 段落写明 `RESOLVER_WINDOW_LINES = 10`
与 `RESOLVER_WINDOW_BYTES = 8192`（`crates/uni-edit-core/src/patch_resolver.rs:19-20`），
以及整行相等的要求（`:543-561`）。同时给出恢复路径：内容不确定时先用
`uni_edit_read` 的 `find` 定向读取，再重写 hunk。

### P6.3 `successor_proof` 何时省略

通俗解释：行内片段替换（起止都不在行首行尾）后不签发 proof，响应里有
`successor_proof_omitted.reason = non_line_aligned_observed_scope`。报告
发现直接拿新 revision 继续编辑也行，所以这个省略不是"必须重读"，只是
"不能免读链式编辑"。

改动：`docs/claude-code-integration.md` 增加一句说明，并把
`successor_proof_omitted` 的伴随文案从暗示"必须重读"改为
"continue with expect_hash set to the returned revision; a successor proof
is not available for this edit shape"。文案位置在
`crates/uni-edit-core/src/successor_proof.rs:761-776` 附近，只改字符串。

### P6.4 记入 roadmap 待讨论、本轮不做的项

在 `docs/agent-ergonomics-roadmap.md` 末尾新增一节「E8 候选」，逐条列出：

- `diff` 在非 git 目录与会话首次读取快照比较的降级方案。
- `target_not_found` 的最近邻建议（需要定义相似度阈值与预算）。
- `successor_proof` 与 `selection_token` 瘦身（服务端短引用或压缩）。
- resolver 窗口可配置或全局搜索模式。
- 面向 MCP 的 `init` 工具，让无配置目录不必回到 shell。

每条一句话说明动机和主要风险，不排期。

---

## 执行顺序与时间预估

| 顺序 | 项 | 预估 | 依赖 |
|---|---|---|---|
| 1 | P1 create 根因 | 半天 | 无 |
| 2 | P3 next_action 分面 | 半天 | P1 完成后才能写 concurrent_modification 的新文案 |
| 3 | P2 replace 错误上下文 | 一天 | 无，但 P3 先做可以顺手加对应文案 |
| 4 | P5 resolve_patch 投影 | 半天 | 无 |
| 5 | P4 MCP 摘要文本 | 半天 | 建议最后做，因为它会刷新所有 typed 字节基线 |
| 6 | P6 文档 | 半天 | 全部代码落地后 |
| 7 | 文档同步 + ADR + 四平台 CI | 半天 | 全部 |

---

## 最终交付检查单

- [ ] P1 到 P5 各一个提交，每个提交单独通过全局校验命令。
- [ ] 四个 CI 原生目标全绿，附 CI 运行链接。
- [ ] 新 ADR 含：P1 根因说明、P4 改前改后响应字节数、P5 改前改后响应字节数、P2 候选上限数值。
- [ ] 活动登记册 A80 状态为 `done`，`scripts/docs_checks.py` 的范围与集合已同步。
- [ ] `python scripts/docs_checks.py` 通过。
- [ ] 在一个无 `.uni-edit.toml`、无 `.git` 的临时目录里，用 MCP 客户端
      手工走一遍 create → read → replace（故意歧义）→ resolve_patch dry_run，
      把四个响应保存为附件，确认 create 成功、歧义带 locations、
      next_action 无 CLI 参数、dry_run 不含 before_profile。Windows 与
      POSIX 各一份。
