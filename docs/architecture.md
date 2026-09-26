# uni-edit 架构方案

## 目标

`uni-edit` 的目标不是做一个“更聪明的文本编辑器”，而是做一个供 AI 调用的、**保留原始字节语义**的编辑层。

要解决的问题是：

1. agent 只改一行，但底层实现常常是整文件重写。
2. 整文件重写会顺带改变编码、BOM、换行、末尾换行和混合换行分布。
3. 不同 agent 的原生写工具行为不一致，靠 prompt 约束不稳定。

因此，本项目把职责拆成三层：

1. `uni-edit` CLI：唯一允许的文件读写入口。
2. agent adapter：把“必须通过 `uni-edit`”注入 Claude Code、Codex、OpenCode 等工具。
3. project policy：通过配置、文档和测试把行为固定下来。

用户默认 CLI 与 adapter hook 均由 Rust 实现，不依赖 Python。发行归档把
`bin/uni-edit[.exe]` 与 `share/uni-edit` 作为同版本 payload 安装；稳定入口切换
时二者保持配对，旧 payload 留作显式离线回滚。四个受支持 target 必须在匹配
原生主机上通过归档安装、完整 corpus、doctor 和无 Python hook 冒烟。

Python 实现仅以 `uni-edit-reference` 存在，作为夹具录制和差分 oracle；产品
`uni-edit`、hooks 与安装器没有 reference dispatch 或自动 fallback。

## 设计原则

### 1. bytes 才是真相

工具内部先读原始 bytes，再推导：

- 编码
- BOM
- 换行风格
- 混合换行分布
- 文件哈希

所有验证都以 bytes 为准，不以编辑器看到的“文本外观”为准。

### 2. 给 AI 的永远是 UTF-8 视图

无论原始文件是 `ascii`、`utf-8`、`utf-8-sig`、`gbk` 还是 `utf-16`，都向 agent 暴露 UTF-8 字符串视图。

这样 agent 不需要在上下文中处理编码问题，只处理文本意图。

### 3. 写回时保留文件画像

写回时恢复或遵守：

- 原编码
- 原 BOM
- 原换行策略
- 原文件路径

如果 agent 新插入的文本包含 `\n`，工具会将其规范化为目标文件的换行风格，而不是让调用方自己处理。

新文件没有可继承画像。`create` 从生效规则以及不冲突的显式
`--encoding` / `--newline` 选择建立画像；`auto` 下仍然模糊的 candidate
必须先增加持久配置规则。

### 4. 失败优于猜测

以下情况默认拒绝写入：

- 编码识别不明确且没有配置规则
- 目标文本命中 0 次
- 目标文本命中多次但调用方没有明确指定 occurrence
- `expect_hash` 不匹配
- 文件无法按锁定编码重新编码
- `create` 的父目录不存在或目标已有任意目录项
- `create` 的命令行编码/换行选择与生效规则冲突
- `patch` 的 revision、坐标、计数、上下文或 EOF marker 不精确
- `patch` 包含多文件、create/delete、rename/copy、mode 或 binary 操作
- `read --find` 的 literal 命中 0 次、多次但未指定 occurrence，或完整
  match 行跨度超过内容预算

## CLI 协议

写入闭环提供六个核心命令：

1. `inspect FILE`
2. `read FILE`
3. `create FILE`
4. `replace FILE`
5. `patch FILE PATCH_SOURCE`
6. `apply SPEC.json`

验证与诊断命令：

1. `verify FILE`
2. `verify --changed`
3. `init --scan`
4. `config check`
5. `explain FILE`
6. `doctor`
7. `preview SPEC.json` / `apply SPEC.json --dry-run` / `patch ... --dry-run`
8. `diff FILE`

### inspect

职责：只看文件画像，不输出全文。

输出内容：

- `sha256`
- `encoding`
- `encoding_candidates`
- `ambiguous_encoding`
- `bom`
- `newline`
- `mixed_newlines`
- `size`
- `text_like`

### read

职责：输出 UTF-8 文本视图和文件画像。

适合 agent 先读取再生成 edit spec。

已知坐标使用 `read --lines START-END`。只知道精确 anchor 时使用
`read --find LITERAL [--context N] [--occurrence N]`：搜索在同一次解码快照
上完成，大小写敏感，不解释 regex，不做 Unicode 或换行归一化。0 次命中
返回 `target_not_found`，多次命中返回最多 8 个位置并要求显式 occurrence；
计数规则与 replace 一致，均为从左到右、1-based、非重叠。
literal 必须非空、无 NUL，且 UTF-8 编码不超过 16 KiB（边界值可接受）。
首字符为 `-` 时必须使用 attached form，例如 `--find=--dry-run`；分离写法会
被 CLI 当作另一个 option。首版只接受 argv literal，不增加 `--find-file` 或
stdin 输入合同。

成功响应携带完整 raw bytes 的 revision、总命中数、选中 match 的 1-based
Unicode code-point 行列跨度，以及保留原始 CRLF/LF/CR/EOF 状态的完整行。
read 与 zero-fuzz patch 共用只识别 CRLF/LF/CR 的逻辑行 splitter，U+2028、
NEL、VT 与 FF 作为普通内容，不会产生无法用于 patch 的虚假行号。

`read_file` 的 byte/token 参数默认为 `None`，保持库调用、普通输出和详细
JSON 的兼容行为。CLI 的 `read --agent` 默认施加 64 KiB 与 8192 估算 token
预算；A40 将它们定义为最终 compact UTF-8 stdout 的严格上限，包含 JSON
转义、全部 metadata、continuation token 与唯一末尾 LF。`--json` 为兼容性
仍按 decoded content 计量；`--max-bytes` / `--max-tokens` 可显式调整。

token 数是确定性启发式值
`max(1, ceil((3 × UTF-8 字节数 − 字符数) / 8))`（ASCII 近似字节数/4，多字节
文字近似每字符 1 token；见 ADR-0035），用于控制上下文规模，不等同于任何
特定模型的 tokenizer。agent 路径对最终序列化结果计量，JSON 路径对 decoded
content 计量；两者都不改变完整文件的 revision。

截断只发生在完整行边界，绝不返回可能被误作 anchor 的半行。core 通过 CLI
提供的纯 meter 对完整结果、正进展截断结果和零行结果分别计量，再以二分选择
最大的可容纳前缀。固定 metadata 都放不下时显式失败；首个完整行放不下但
零行 envelope 可容纳时，首读返回无 token 的零进展结果。续读绝不返回零进展，
避免同一预算无限重放。未截断 compact agent 输出不增加字段。

A39/A40 为有进展的线性 full/`--lines` 截断提供
`read --continue TOKEN --agent|--json`。A40 的 `uec2` token 是 canonical
JSON、unpadded Base64URL 与无密钥 SHA-256 checksum 组成的本地无状态便利
协议，绑定 canonical target、raw revision、剩余实际闭区间、
explicit/discovered config、effective-policy fingerprint、原 limits 与
`content`/`compact` budget scope。续读输出模式必须匹配 scope；`uec1`、
scope、path、policy 或 bytes 漂移均 fail closed。token 可重放但不是秘密、
capability 或授权凭据。compact 输出把 token 提升为 `continuation`，详细
JSON 将其放在 `read_limit`；`next_line` 保留兼容，末页不增加字段。

搜索读取将 match 涉及的完整逻辑行和 compact metadata 作为 mandatory
envelope。该结果超限时显式返回 `read_budget_exceeded` 与 content/output
required 指标；能容纳时才从 match 向外确定性加入最多 50 行/侧的可选
context。搜索成功绝不会只返回前置 context 而遗漏 anchor，也不签发线性
continuation token。
成功路径先定位选中的字符 span，再扫描局部逻辑行边界；预算检查前不会把
decoded file split/materialize 成完整行列表。实现只保留 mandatory span 与
最多 context 上限内的局部行结构，因此辅助行内存取决于返回 span，而不是
文件总行数。

### create

职责：在没有既有 revision 的情况下安全创建受管文本文件。

```text
path/config resolution
→ parent and directory-entry checks
→ complete candidate preflight
→ O_EXCL creation
→ reload/version/byte comparison
→ built-in verify
```

既有文件写入使用 read proof 与 `expect_hash`；创建使用 exclusive absence
proof。`lexists` 只改善早期错误，最终竞争由 `O_CREAT | O_EXCL` 裁决。
任何已有文件、目录或符号链接都不会覆盖，父目录也不会自动创建。捕获的
写入/验证失败只在目录项仍是本次创建的普通文件版本时清理；外部替换必须
保留并报告人工恢复。此边界不承诺崩溃恢复或对其他进程不可见的发布。

### replace

职责：执行单文件、单替换动作。

适合 shell 直接调用：

```bash
uni-edit replace path/to/file \
  --old-file /tmp/old.txt \
  --new-file /tmp/new.txt \
  --occurrence 1 \
  --expect-hash SHA256
```

### patch

职责：把一个 UTF-8 unified diff 严格应用到命令行指定的既有文件，同时
消除 JSON spec、old/new 临时片段和重复转义带来的 token 与工具调用开销。

```bash
uni-edit patch path/to/file - --expect-hash SHA256 --agent <<'PATCH'
@@ -10 +10 @@
-before
+after
PATCH
```

`PATCH_SOURCE` 是 UTF-8 文件或 stdin `-`。标准 `---` / `+++` 文件头可选；
hunk-only 是正式支持的紧凑形式。无论头部写什么，唯一目标始终是 CLI
`FILE`；头部不会参与路径解析或文件访问。

patch 不是 `patch(1)` 的兼容包装。核心使用自有解析器并要求：

- old/new 坐标、count、hunk 顺序和不重叠关系完全一致；
- context、删除文本和 `\ No newline at end of file` 精确匹配；
- 不做 offset 搜索、空白宽容或 fuzz；
- 在构造任何 candidate 前拒绝第二文件、create/delete、rename/copy、
  mode-only 与 binary 输入。

目标文本按“正文 + 原 terminator”拆行。未触及和 context 行沿用各自原始
LF、CRLF、CR 或无末尾换行状态；新增行使用生效 newline，EOF marker
明确表示对应 old/new 行没有 terminator。随后仍执行完整
`preserve` / `require-*` / `migrate-*` policy、编码/BOM round-trip 和
candidate 验证。

`--dry-run` 复用相同的 revision、解析、精确匹配和 candidate preflight，
只停在原子替换前，返回 candidate revision、画像变化和有界 decoded diff。

### apply

职责：从 JSON 读取结构化编辑请求，适合各 agent 统一对接。

从文件读取 spec 时，spec 内相对 `file` 路径以 spec 所在目录为基准；
`apply -` 从 stdin 读取时则以当前工作目录为基准。这样可移植的文件型
spec 不依赖调用者从哪个目录执行，同时 stdin 的临时请求保持 shell
直觉。

当前支持以下编辑类型：

- `replace`：按文本片段替换
- `insert_before`：在锚点前插入
- `insert_after`：在锚点后插入
- `replace_span`：按 UTF-8 文本视图中的字符范围替换
- `replace_bytes` / `replace_byte_span`：按当前编码后的字节范围替换

示例：

```json
{
  "file": "legacy/sample.txt",
  "expect_hash": "9a7b...",
  "edits": [
    {
      "type": "replace",
      "old": "before",
      "new": "after",
      "occurrence": 1
    }
  ]
}
```

版本 2 把 `file`/`expect_hash`/`edits` 移入非空 `files` 数组，用于同一真实
config root 内的既有文件批量编辑。每个目标都必须提供 canonical lowercase
SHA-256 revision；config 文件本身、canonical/symlink 重复、hard link、
cross-root、无 config、unsupported metadata、stale hash 与非法 candidate
均在首次替换前拒绝。

批量执行阶段为：

```text
all schema/path/revision/candidate preflight
→ stage every candidate and rollback image
→ all-original snapshot barrier
→ per-path replacements in spec order
→ reload / byte comparison / verify / final barrier
→ success, or reverse conditional rollback
```

每个 `os.replace` 只对单一路径原子，其他进程可以观察中间顺序，不存在
cross-path atomic visibility。捕获到提交失败后，只在当前 bytes 与 file
version 仍等于本 batch candidate 时逆序恢复；检测到 external version 则保留
现场，结果为 `partial_commit` 并列出 `recovery_required`。全部 candidate
消失时为 `rolled_back`，全部写入并复验后为 `committed`。

snapshot comparison + replace 是 userspace optimistic check，不是 kernel
compare-and-swap，无法消除最后的窄 race interval。首版也不提供 crash/power
loss journal、create/delete/rename 或 config 变更。完整合同见 ADR-0032。

### preview / diff

`preview SPEC` 与 `apply SPEC --dry-run` 复用真实写入的 schema、revision、
顺序编辑、编码、换行和 candidate preflight，但停在原子替换之前。结果
包含 candidate revision、画像变化与有上限的 UTF-8 unified diff。

`diff FILE` 读取 checkout-filtered HEAD/index 基线，并用当前生效规则解码
基线与工作区文件。文本比较先把换行规范成 UTF-8/LF 视图，因此换行、
BOM 或编码的纯画像变化单独输出，不靠不可见字符制造噪声。默认最多
输出 120 行 diff，调用方可显式提高上限。

### verify

职责：验证文件当前状态是否满足规则。

`verify FILE` 验证单个文件；`verify --changed` 通过 git 收集工作区改动、暂存改动和未跟踪文件后逐个验证。

用于：

- agent 执行后的自检
- pre-commit / CI
- 人工排查“是不是被直接保存过”

### init / config check / explain / doctor

这组命令构成 proposal-first 的接入与排障面：

- `init --scan` 有界扫描仓库，只为检测到的风险文本生成精确规则，
  默认保持全局 `managed = false`，且只写不覆盖
  `.uni-edit.proposed.toml`；
- `config check` 严格校验 schema，并报告 first-match 语义下被前序规则
  遮蔽的规则；
- `explain FILE` 汇总配置根、命中规则、managed 决策、文件画像、风险与
  建议，不执行编码迁移；
- `doctor` 检查原生 executable、安装布局、config、Git 与 adapter，并明确报告
  `hard_guardrail`、`guidance_only` 或 `unavailable`；adapter 证据按宿主
  分离为 bootstrap、skill、hook、native-write guard、post-write verify
  及精确 artifact issue，不能用 Claude 文件替别的宿主证明能力。缺少
  `.uni-edit.toml` 只报 `warn`（所有路径 unmanaged，编辑与 verify 照常
  可用，但不执行托管策略）；已存在或经 `--config` 指定却无法加载的配置
  仍报 `fail`；`--agent` 与 typed 投影携带检查根目录 `root` 以及全部非
  `pass` 检查的 `findings`（name/status/message/action），见 ADR-0071。

CLI 参数错误、缺失 fragment/spec 与预期内的文件系统错误也进入同一
结构化错误协议；`--agent`/`--json` 不应退化为 traceback。

## 配置模型

第一版使用 `.uni-edit.toml`，原因是 Python 标准库自带 `tomllib`，避免 YAML 依赖。

示例：

```toml
[defaults]
encoding = "utf-8"
newline = "preserve"
managed = false

[[rules]]
glob = "legacy/**/*.cpp"
encoding = "gbk"
newline = "require-crlf"
managed = true

[[rules]]
glob = "src/**/*.ts"
encoding = "utf-8"
newline = "require-lf"
managed = true
```

规则语义：

- `encoding = "auto"`：允许检测
- `encoding = "gbk"`：强制按该编码读写
- `managed = false`：新接入默认不扩大受管面，仅显式风险规则 opt in
- `newline = "preserve"`：保留未触及文本的换行分布
- `newline = "require-lf"` / `require-crlf` / `require-cr`：完整文件必须
  已符合目标风格，否则 verify 与本地写入失败
- `newline = "migrate-lf"` / `migrate-crlf` / `migrate-cr`：下一次写入
  明确迁移完整 candidate
- 旧值 `lf` / `crlf` / `cr` 是对应 `require-*` 的兼容别名

## 编码策略

第一版支持：

- `ascii`
- `utf-8`
- `utf-8` with BOM
- `utf-16-le`
- `utf-16-be`
- `gbk`

识别优先级：

1. 配置规则
2. BOM
3. UTF-16 无 BOM 启发式
4. ASCII
5. UTF-8
6. GBK

检测结果同时返回 `encoding_candidates`、`encoding_confidence`、
`encoding_requires_rule` 和结构化 `encoding_evidence`。配置/BOM 是
`certain`；纯 ASCII 是可安全保持字节的 `compatible`；唯一解码器是
`certain`；UTF-8/GBK 同时可解码是 `ambiguous`；无 BOM UTF-16 的 NUL
lane 判定仅为 `probable`，evidence 包含样本长度、奇偶 lane NUL 数量/比例、
阈值和两种 endian 的解码结果。

`ambiguous` 和 `probable` 都允许只读检查，但在 `encoding = "auto"` 下会使
`verify` 失败并拒绝写入。用户必须审核 evidence 并用配置规则锁定编码。
这避免把启发式猜测升级成静默写回授权。

## 换行策略

检测统计：

- `crlf_count`
- `lf_count`
- `cr_count`

导出字段：

- `newline = lf | crlf | cr | none | mixed`
- `dominant_newline`
- `mixed_newlines = true | false`

写入策略：

1. `preserve`：新片段使用原文件主换行，未触及文本保持原样
2. `require-*`：新片段使用目标换行，但不暗中迁移旧内容；完整文件不
   合规则拒绝写入
3. `migrate-*`：在 candidate preflight 前规范化完整文本；这是显式、
   可通过 `preview` 预览的全文件迁移

## Agent 适配策略

### 共享 bootstrap 与详细 skill

`skills/using-uni-edit/BOOTSTRAP.md` 是低于 1,000 UTF-8 bytes 的常规策略
单一来源，只包含受管写约束、两调用编辑、单调用创建、自动验证和按需
升级入口。`SKILL.md` 保留配置、shell quoting、复杂锚点、continuation、
batch recovery、风险编码和排障细节，不再默认注入。

| 宿主 | 策略 transport | 当前可证明 hook | enforcement |
|------|----------------|-----------------|-------------|
| Claude Code | SessionStart 读取共享 bootstrap，并注册 skill | Session/Pre/Post | 完整 artifact + Bash 时 `hard_guardrail` |
| Cursor | SessionStart 读取共享 bootstrap，并注册 skill | SessionStart | `guidance_only` |
| OpenCode | system transform 读取共享 bootstrap，并注册 skill | 无 | `guidance_only` |
| Gemini | `GEMINI.md` import 共享 bootstrap | 无 | `guidance_only` |
| Codex | `AGENTS.md` repo policy，skill 可发现 | 无 | `guidance_only` |
| standalone | CLI | 无 | `guidance_only` |

`doctor` 对每行使用独立的 artifact/runtime 清单。缺失本宿主必需文件时
报告 `unavailable`；存在别的宿主 hooks 不能提升能力。只有 Claude 完整
Session/Pre/Post 链可报告 write guard 与 post-write verify。

### 宿主文件

- Claude：`CLAUDE.md`、`.claude-plugin/plugin.json`、`hooks/`
- Cursor：`.cursor-plugin/plugin.json`、`hooks/hooks-cursor.json`
- Codex：`AGENTS.md`、`.codex/INSTALL.md`
- OpenCode：`.opencode/plugins/uni-edit.js`、`.opencode/INSTALL.md`
- Gemini：`GEMINI.md`

### 其他 agent

第一版提供通用接入文档，不强行实现每个平台的插件系统。对 Grok、Kiro CLI 等先走两条最稳定路径：

1. shell 调用 `uni-edit`
2. 读取仓库内规则文件

## 非目标

第一版不做：

1. AST 级别改写
2. 三方 diff/merge UI
3. 自动修复所有历史文件编码
4. 跨文件事务提交
5. 完整 MCP server
6. 平台插件级直接调用 API

这些可以后续加，但不属于当前 CLI 闭环。
