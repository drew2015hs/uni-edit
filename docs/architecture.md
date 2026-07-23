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

### 4. 失败优于猜测

以下情况默认拒绝写入：

- 编码识别不明确且没有配置规则
- 目标文本命中 0 次
- 目标文本命中多次但调用方没有明确指定 occurrence
- `expect_hash` 不匹配
- 文件无法按锁定编码重新编码

## CLI 协议

写入闭环提供四个核心命令：

1. `inspect FILE`
2. `read FILE`
3. `replace FILE`
4. `apply SPEC.json`

验证与诊断命令：

1. `verify FILE`
2. `verify --changed`
3. `init --scan`
4. `config check`
5. `explain FILE`
6. `doctor`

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
- `doctor` 检查 Python/CLI/config/Git/adapter，并明确报告
  `hard_guardrail`、`guidance_only` 或 `unavailable`。

CLI 参数错误、缺失 fragment/spec 与预期内的文件系统错误也进入同一
结构化错误协议；`--agent`/`--json` 不应退化为 traceback。

## 配置模型

第一版使用 `.uni-edit.toml`，原因是 Python 标准库自带 `tomllib`，避免 YAML 依赖。

示例：

```toml
[defaults]
encoding = "auto"
newline = "preserve"

[[rules]]
glob = "legacy/**/*.cpp"
encoding = "gbk"
newline = "crlf"

[[rules]]
glob = "src/**/*.ts"
encoding = "utf-8"
newline = "lf"
```

规则语义：

- `encoding = "auto"`：允许检测
- `encoding = "gbk"`：强制按该编码读写
- `newline = "preserve"`：保留原文件换行
- `newline = "lf"` / `crlf`：写回时统一为指定风格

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
3. ASCII
4. UTF-16 启发式
5. UTF-8
6. GBK

当前实现采用确定性优先级读取，但会返回 `encoding_candidates` 和 `ambiguous_encoding`。当 UTF-8 / GBK 自动检测同时可行且没有配置规则锁定时，`verify` 会报告问题，写入命令会拒绝执行。对历史目录中的高风险文件，应通过配置规则锁定编码。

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

1. `preserve`：优先使用原文件主换行
2. 强制规则：统一替换为指定换行

## Agent 适配策略

### Claude Code

提供：

- `CLAUDE.md`
- `skills/using-uni-edit/SKILL.md`
- `.claude-plugin/plugin.json`
- `hooks/session-start`

作用：

- 会话开始时注入“必须通过 `uni-edit` 修改文件”的上下文
- 暴露本仓库 skill

### Codex

提供：

- `AGENTS.md`
- `.codex/INSTALL.md`

作用：

- 明确禁止直接使用原生写工具修改受管文件
- 指导通过 shell 调用 `uni-edit`

### OpenCode

提供：

- `.opencode/plugins/uni-edit.js`
- `.opencode/INSTALL.md`

作用：

- 注册 skills 目录
- 注入 bootstrap context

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
