# Claude Code 接入方案

本文档同时保留现行集成设计和已完成 rollout 的历史记录。活动 backlog 与
优先级只在 [`findings/2026-07-23-deep-audit-and-roadmap.md`](findings/2026-07-23-deep-audit-and-roadmap.md)
维护；下方 Phase 1/1.5 checklist 是历史证据，不是未完成计划。

当前运行时边界由 ADR-0051 覆盖：用户 `uni-edit`、PreToolUse 与
PostToolUse 判定全部由 Rust 执行；版本化原生归档同时安装 binary 与 adapter
tree，hooks 不调用 Python，也不自动构建或 fallback。Python 只以
`uni-edit-reference` 作为维护者差分 oracle。历史表格中关于早期 Python
hook、plugin-cache launcher 或旧安装脚本的描述只记录当时 rollout。

本文档整理 uni-edit 与 Claude Code 的集成设计，基于：

- uni-edit 当前实现（CLI、plugin、skill、hooks）
- Claude Code 提取源码（`readFileState`、`FileEditTool`、`PreToolUse` hooks 等）
- 讨论中形成的分层方案（可叠加，非互斥）

## 图表速览

| 图 | 标题 | 说明 |
|----|------|------|
| 图 1 | [CC Edit 检查顺序](#图-1-claude-code-editwrite-检查顺序) | `readFileState` → mtime → `old_string` |
| 图 2 | [两条写路径对比](#图-2-两条写路径对比) | CC 原生 vs uni-edit |
| 图 3 | [写路径与 read 检查关系](#图-3-写路径与-read-检查关系) | 谁更新 `readFileState`、谁绕过 |
| 图 4 | [方案层叠](#图-4-方案层叠可组合) | A/B/C/D 叠加顺序 |
| 图 5 | [仅拦 Edit 的漏洞](#图-5-仅拦-editwrite-的漏洞-vs-完整闭环) | 为何需要 Bash 拦截 + verify |
| 图 6 | [PreToolUse 时序](#图-6-pretooluse-时序) | hook 挂给谁、何时触发 |
| 图 7 | [受管文件判定](#图-7-受管文件判定流程) | `pre-tool-guard` 决策树 |
| 图 8 | [总体架构](#图-8-总体架构) | plugin + CC + CLI 关系 |
| 图 9 | [三层职责](#图-9-uni-edit-项目内三层职责) | CLI / adapter / policy 分层 |


## 背景：两套不同的「先读后写」

Claude Code 与 uni-edit 各自有写前约束，目的不同，**不能互相替代**。

| 机制 | 防什么 | 在哪 enforced |
|------|--------|---------------|
| CC `read-before-write` | 会话里未用 Read 读过、或磁盘已变，仍用 Edit/Write | `readFileState` LRU，仅在 **Edit/Write** 工具内 |
| Edit 的 `old_string` | 替换片段是否与磁盘内容精确匹配 | Edit 工具内，在 read 检查之后 |
| uni-edit 既有文件工作流 | 编码/BOM/换行被整文件保存破坏 | `read --lines ... --agent` / `read --find ... --agent` → `replace`/`patch`/`apply --agent` + `expect_hash`；写入内置 verify |
| uni-edit 新文件工作流 | 为获得 revision 而先建不安全占位文件 | `create --content-file - --agent`；OS 独占判定 absent，写入内置 verify |

### Claude Code 源码要点

- `readFileState` 是会话内 LRU 缓存（`utils/fileStateCache.ts`）。
- `FileEditTool` / `FileWriteTool` 在 `checkPermissions` 中检查：
  - 无缓存或 `isPartialView` → `File has not been read yet...`
  - mtime 变化 → `File has been modified since read...`
- 只有 **Read 工具**（及 Edit/Write 自身成功后）会写入 `readFileState`。
- 普通 **Bash**（含 `./uni-edit read`）**不**更新 `readFileState`。
- Bash 子进程写文件（`./uni-edit replace`、`sed -i` 等）**不经过** Edit/Write 的 read 检查。

### `old_string` 与 read-before-write 的关系

- `old_string` 让「完全不知道内容」的瞎改很难成功，但是**内容级**约束。
- CC 仍要求先用 **Read** 暖 `readFileState`，这是**会话级**约束。
- 内容可能来自 Grep、用户粘贴、过期上下文，不等于 Read 过当前文件。
- **Write** 无 `old_string`，覆盖已有文件同样要先 Read。
- 即使 `old_string` 正确，Edit 仍可能破坏 GBK/BOM/换行（整文件保存路径问题）。

uni-edit 的 `replace` 同样有 `old` 文本要求，并额外用 **`expect_hash`** 绑定「读过之后、磁盘仍是该版本」。

### 图 1：Claude Code Edit/Write 检查顺序

CC 在 `FileEditTool` / `FileWriteTool` 的 `checkPermissions` 中按顺序执行（源码：`FileEditTool.ts`）：

```mermaid
flowchart TD
    Start([Agent 调用 Edit 或 Write]) --> RFS{readFileState
有记录且非 isPartialView?}
    RFS -->|否| E1[拒绝: File has not been read yet]
    RFS -->|是| MTIME{磁盘 mtime
大于读取时?}
    MTIME -->|是且内容也变| E2[拒绝: File has been modified since read]
    MTIME -->|否或内容未变| EditOnly{是 Edit?}
    EditOnly -->|是| Match{old_string
精确匹配?}
    EditOnly -->|否 Write| Write[整文件写入]
    Match -->|否| E3[拒绝: String to replace not found]
    Match -->|是| Patch[替换并写盘]
    Write --> Done([更新 readFileState])
    Patch --> Done
```

### 图 2：两条写路径对比

```mermaid
flowchart TB
    subgraph cc_path [路径 A — CC 原生 Edit/Write]
        direction TB
        R1[Read 工具] --> RFS[(readFileState LRU)]
        RFS --> EW[Edit / Write]
        EW --> D1[(磁盘文件)]
        Note1[检查: 会话是否 Read 过
风险: 整文件保存可能破坏编码/BOM/换行]
    end

    subgraph ue_path [路径 B — uni-edit CLI / MCP]
        direction TB
        RD[read --lines / --find --agent
得 full-file revision + exact decoded snapshot] --> P[replace / patch / apply --agent
带 expect_hash]
        P --> V[写前预检 + 写后 verify]
        C[create --agent
目标必须 absent] --> V
        V --> D2[(磁盘文件)]
        Note2[检查: 既有文件 full-file revision + exact anchor
新文件 exclusive absence
写回: 保留原字节画像]
    end

    Agent([Agent 想改文件]) --> cc_path
    Agent --> ue_path
```

### 图 3：写路径与 read 检查关系

```mermaid
flowchart LR
    subgraph warms [会更新 readFileState]
        ReadT[Read 工具]
        EditOk[Edit 成功后]
        WriteOk[Write 成功后]
    end

    subgraph bypass [不经过 readFileState 检查]
        BashWrite[Bash: sed / echo / python]
        UniEdit[Bash: ./uni-edit create / replace / patch / apply]
        MCPWrite[MCP uni-edit 工具]
    end

    subgraph blocked [受 readFileState 门闩约束]
        EditT[Edit 工具]
        WriteT[Write 工具]
    end

    ReadT --> RFS[(readFileState)]
    EditOk --> RFS
    WriteOk --> RFS
    RFS --> EditT
    RFS --> WriteT

    BashWrite --> Disk[(磁盘)]
    UniEdit --> Disk
    MCPWrite --> Disk

    style bypass fill:#fff3cd
    style blocked fill:#f8d7da
```

要点：

- `./uni-edit read` **不**写入 `readFileState`；不能让后续 Edit/Write 直接可用。
- `./uni-edit create` / `replace` / `patch` / `apply` **绕过** Edit/Write 的 read
  门闩，改走 exclusive absence 或 revision-bound 字节保真路径（**intentional**）。


## 集成原则

1. **不改 Claude Code 源码**；通过 plugin hooks、MCP、skill 扩展。
2. **方案 A/B/C/D 可叠加**，不是四选一。
3. 目标不是「保住 CC 的 read-before-write」，而是**禁止错误的写路径**，并**强制执行 uni-edit 工作流**。
4. 只拦 Edit/Write **不够**；须配合 Bash 写盘拦截与 PostToolUse verify。

## 方案总览（可组合）

### 图 4：方案层叠（可组合）

```
SessionStart 最小摘要 + 按需 Skill（软约束，已有）
        ↓
PreToolUse 拦截 Edit/Write（A，硬约束）
        ↓
PreToolUse 拦截 Bash 直写（A+，补洞）
        ↓
MCP 工具 / Bash 调 uni-edit（C 或 CLI，正确写路径）
        ↓
PostToolUse verify（B，事后兜底）
```

```mermaid
flowchart TB
    L0[SessionStart 最小摘要 + 按需 Skill
软约束 · 已有]
    L1[PreToolUse: Edit|Write
方案 A · 硬拦截]
    L2[PreToolUse: Bash 直写
方案 A+ · 补洞]
    L3[MCP / Bash uni-edit
方案 C / CLI · 正确写路径]
    L4[PostToolUse verify
方案 B · 事后兜底]

    L0 --> L1 --> L2 --> L3 --> L4

    D[方案 D: plugin skills 声明] -.->|打底| L0
```

### 图 5：仅拦 Edit|Write 的漏洞 vs 完整闭环

```mermaid
flowchart TD
    Goal([Agent 想改受管文件])

    Goal --> OnlyEW{只拦 Edit|Write?}

    OnlyEW -->|是| Bypass[Bash: sed -i / echo / python]
    Bypass --> Bad[绕过 uni-edit
可能破坏编码 ❌]
    Bad --> NoVerify[无 verify 则漏检]

    OnlyEW -->|否| Full{完整方案}
    Full --> BlockEW[PreToolUse deny Edit|Write]
    Full --> BlockBash[PreToolUse deny Bash 直写]
    BlockEW --> AllowUE[放行 ./uni-edit / MCP]
    BlockBash --> AllowUE
    AllowUE --> Good[byte-preserving 写入 ✓]
    Good --> PostV[PostToolUse verify]
    PostV --> OK{verify ok?}
    OK -->|否| Feedback[additionalContext 反馈模型]
    OK -->|是| Done([完成])
```

| 层 | 作用 | 改谁 | 与其他的关系 |
|----|------|------|--------------|
| SessionStart 最小摘要 + 按需 skill（已有） | 会话注入规则；详细说明按需加载 | uni-edit plugin | 软约束，与下述均可并存 |
| D：plugin skills 声明 | CC 自动发现 skill | `.claude-plugin/plugin.json` | 打底 |
| A：PreToolUse | 阻止受管文件走 Edit/Write | plugin `hooks/` 脚本 | 不挡 MCP/Bash uni-edit |
| A+：PreToolUse Bash | 阻止 sed/重定向等直写 | 同上 | 与 A 配合闭环 |
| C：MCP server | 原生工具入口 | `uni_edit.mcp` + plugin | 替代手写 Bash |
| B：PostToolUse | 改完后 verify | plugin `hooks/` 脚本 | 抓漏网 |

**E（不建议）**：hack `readFileState`、用 `seed_read_state` 骗过 Edit、fork CC 改 `FileEditTool`。

---

## 方案 A：PreToolUse 硬拦截 Edit/Write

### 挂给谁

挂在 **uni-edit Claude Code plugin** 的 `hooks/hooks.json`，**不是**改 CC 源码。

用户在本机启用 plugin 后，CC 内置 hook 调度器在每次 **Edit/Write** 执行前运行 `pre-tool-guard.sh`。

### 图 6：PreToolUse 时序

```mermaid
sequenceDiagram
    participant Agent as Agent 模型
    participant CC as Claude Code 宿主
    participant Hook as pre-tool-guard.sh
    participant UE as uni-edit CLI
    participant Edit as FileEditTool

    Note over CC,Hook: plugin 启用后自动注册；不改 CC 源码

    Agent->>CC: tool_use Edit(file)
    CC->>Hook: PreToolUse stdin JSON
    Hook->>UE: inspect file（判定受管）
    alt 受管文件
        Hook-->>CC: permissionDecision deny
        CC-->>Agent: 拒绝 + 请用 uni-edit
        Agent->>CC: tool_use Bash(./uni-edit replace ...)
        Note over CC,UE: 不经过 readFileState
    else 非受管 / 无 .uni-edit.toml
        Hook-->>CC: exit 0 放行
        CC->>Edit: checkPermissions
        Edit->>Edit: readFileState 检查
        Edit-->>Agent: 执行结果
    end
```


### hooks.json 示例

```json
{
  "hooks": {
    "PreToolUse": [
      {
        "matcher": "Edit|Write",
        "hooks": [
          {
            "type": "command",
            "command": "\"${CLAUDE_PLUGIN_ROOT}/hooks/run-hook.cmd\" pre-tool-guard",
            "async": false
          }
        ]
      }
    ]
  }
}
```

### Hook stdin（CC 注入）

```json
{
  "hook_event_name": "PreToolUse",
  "tool_name": "Edit",
  "tool_input": { "file_path": "...", "old_string": "...", "new_string": "..." },
  "tool_use_id": "..."
}
```

### 受管时 deny 的 stdout

```json
{
  "hookSpecificOutput": {
    "hookEventName": "PreToolUse",
    "permissionDecision": "deny",
    "permissionDecisionReason": "Managed file: use uni-edit. Read the smallest view with --agent, then write with its revision as expect_hash."
  }
}
```

### 「受管文件」定义

**受管路径** = 在本 uni-edit 项目中、按路径策略必须用 uni-edit 修改的文件。非 CC 内置术语，hook 自行判定；判定不读取或解码文件字节。

#### 检查步骤

1. **项目是否启用**：从 `file_path` 向上查找 `.uni-edit.toml`（同 `discover_config`）。找不到 → 放行 Edit/Write。
2. **路径范围**：解析后的路径须在 config 所在 `root_dir` 下；越界或经 symlink 逃逸属于 `policy_error`，核心写入拒绝。
3. **规则策略**：`defaults.managed` 提供默认值，首个匹配 `[[rules]]` 可用 `managed = true/false` 覆盖。
4. **失败策略**：配置无效、策略命令失败或无法判定时 fail closed；不存在或不可解码的受管路径仍受管。

| 策略 | 条件 | 适用 |
|------|------|------|
| **策略 1（宽）** | `[defaults] managed = true` | 根目录内所有路径受管，规则可显式排除 |
| **策略 2（窄，当前新项目默认）** | `[defaults] managed = false` + 显式规则 `managed = true` | 仅 proposal 或人工确认的高风险路径 |
| **策略 3** | 仅扩展名规则 | 快但可能漏掉无扩展名文件，不推荐单独使用 |

`uni-edit policy FILE --json` 返回 `managed`、`unmanaged` 或 `policy_error`，以及 `root_dir`、`relative_path` 与 `matched_rule`。它可用于不存在或已损坏的路径。

#### 图 7：受管文件判定流程

```mermaid
flowchart TD
    Start([PreToolUse: Edit|Write]) --> Parse[从 stdin 取 file_path]
    Parse --> Empty{路径为空?}
    Empty -->|是| Allow1[exit 0 放行]
    Empty -->|否| Config{向上找到
.uni-edit.toml?}
    Config -->|否| Allow2[非 uni-edit 项目 · 放行]
    Config -->|是| Resolve[uni-edit policy --json]
    Resolve --> State{state}
    State -->|unmanaged| Allow3[放行]
    State -->|managed| Deny[deny · 请用 uni-edit]
    State -->|policy_error| DenyClosed[fail closed · 修复配置]
```

#### pre-tool-guard 伪代码

```bash
FILE=$(jq -r '.tool_input.file_path // empty')
[ -z "$FILE" ] && exit 0

POLICY=$(./uni-edit policy "$FILE" --json)
STATE=$(echo "$POLICY" | jq -r '.state')

[ "$STATE" = "unmanaged" ] && exit 0

# managed 与 policy_error 都 deny（fail closed）
emit_pre_tool_deny "Use ./uni-edit instead of Edit/Write for this path."
```

### 方案 A 扩展：PreToolUse 拦截 Bash 直写

只拦 Edit/Write 时，agent 仍可用 `sed -i`、`echo >`、`python open(w)` 等绕过。须增加：

```json
{
  "matcher": "Bash",
  "hooks": [{ "type": "command", "command": "... pre-tool-bash-guard" }]
}
```

`pre-tool-bash-guard` 逻辑：

- 解析 `tool_input.command`。
- 若对**受管路径**存在明显写盘操作 → deny。
- **放行**：`./uni-edit`、`uni-edit` 子命令。
- 可参考 CC 源码 `BashTool/pathValidation.ts`、`readOnlyValidation.ts` 的解析思路。

---

## 方案 B：PostToolUse 验证（安全网）

无论通过何种路径修改文件，事后用 uni-edit 检查字节语义是否仍正确。

```json
{
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Edit|Write|Bash",
        "hooks": [
          {
            "type": "command",
            "command": "\"${CLAUDE_PLUGIN_ROOT}/hooks/run-hook.cmd\" post-tool-verify",
            "async": false
          }
        ]
      }
    ]
  }
}
```

`post-tool-verify`：

- **Edit/Write**：对 `tool_input.file_path` 执行 `./uni-edit verify FILE --json`。
- **Bash**：仅在写操作后执行 `uni-edit verify --changed --json`（`create`/`replace`/`patch`/`apply` 或 shell 写模式）；`patch --dry-run` 与其他只读 Bash（`inspect`/`read`/`ls` 等）跳过。
- 失败时通过 `additionalContext` 将 issues 反馈给模型。

两条 verify 语义不同：`verify FILE` 只做单文件画像校验（编码、换行、BOM 是否
符合规则），不依赖 Git；`verify --changed` 与 `diff` 依赖 Git，在非 Git 目录以
`not_git_repository` 失败，而不是静默退化成别的比较。

---

## 方案 C：MCP 原生工具（已落地，路径契约见 ADR-0058）

产品二进制 `uni-edit-mcp`（ADR-0056）以 newline-delimited JSON-RPC stdio
挂载。Host 配置示例（路径与命令按本机安装位置调整）：

```json
{
  "mcpServers": {
    "uni-edit": {
      "command": "uni-edit-mcp"
    }
  }
}
```

路径契约（ADR-0058 / A68）：typed 工具的 `file` / `config` 以及 apply/preview
spec 内的每个目标路径**必须是绝对路径**。相对路径以
`relative_path_rejected` fail-closed，不会回退到 MCP 进程 CWD。成功结果会带回
`resolved_path` 供核对。不要把 MCP `cwd` 设成 `${CLAUDE_PLUGIN_ROOT}` 并指望
相对路径指向消费者仓库。

注意：

- MCP 工具同样**不更新** `readFileState`。
- 受管文件**不应**再走 Edit/Write；MCP + 方案 A 是正确组合。
- CLI 相对路径语义保持不变；绝对路径要求仅约束 typed MCP 表面。
- 行内片段替换（起止都不在行首行尾）后不签发 `successor_proof`，响应带
  `successor_proof_omitted.reason = non_line_aligned_observed_scope`。这不是
  「必须重读」：直接用返回的 `revision` 作为下一次编辑的 `expect_hash` 即可，
  只是不能免读链式编辑。

### 结果通道与宿主上限（ADR-0074、ADR-0075）

`initialize` 会返回一段 `instructions`（约 700 字节的完整工作流）。会展示
server instructions 的宿主在每个会话里都能看到它，不依赖 skill 是否加载。

结果怎么回给模型由 server 进程的环境变量决定：

| 变量 | 取值 | 作用 |
|------|------|------|
| `UNI_EDIT_TYPED_CONTENT` | `text`（默认） | 只发 `content` 文本、不发 `structuredContent`。read 是一行 JSON 元数据加 `行号\|正文`，其它结果是紧凑 JSON |
| | `json` | `content` 文本与 `structuredContent` 各带一份完整 JSON（旧的 `UNI_EDIT_TYPED_LEGACY_TEXT=1` 等价于它） |
| | `summary` | `structuredContent` 带完整 JSON，`content` 只有一行摘要；仅适用于确定会把 `structuredContent` 转给模型的宿主 |
| `UNI_EDIT_TYPED_MAX_CONTENT_BYTES` | 字节数，下限 2048 | 宿主会截断工具结果时设置。read 超过它就分页（`truncated` + `continuation`），不再由宿主拦腰切断 |

各宿主的建议（Kiro、Devin 来自 2026-11/12 的现场会话；其余来自公开报告，
未在本仓库复现）：

| 宿主 | 行为 | 建议 |
|------|------|------|
| Devin | 只转发 `content`，结果约 10,000 字符处截断 | 默认 `text`，另设 `UNI_EDIT_TYPED_MAX_CONTENT_BYTES=8000` |
| Kiro、Cursor、OpenCode | 只转发 `content` | 默认 `text`，不需要其它变量 |
| Claude Code | 有 `structuredContent` 时只转发它，没有时转发 `content` | 默认 `text` |
| Codex | 两个通道都转发 | 默认 `text`（避免双份） |
| 读取 `structuredContent` 的程序化客户端 | - | `json` 或 `summary` |

改完 env 需重启该宿主的 server 实例。用 `uni_edit_doctor` 核对：结果里的
`result_channel` 会回显当前的 `content` 模式与 `max_content_bytes`。

### Devin 的 hooks（ADR-0077，尚未在真实 Devin 会话里验证）

Devin 的工具名是 `edit` / `write` / `exec`，输入字段与 Claude Code 的
`Edit` / `Write` / `Bash` 相同，所以现有 hook 可以直接复用。在消费者仓库放
`.devin/hooks.v1.json`，把路径换成本机安装前缀下的 `share/uni-edit/hooks`：

```json
{
  "SessionStart": [
    {"hooks": [{"type": "command", "command": "\"C:/abs/share/uni-edit/hooks/run-hook.cmd\" session-start"}]}
  ],
  "PreToolUse": [
    {"matcher": "^(edit|write)$",
     "hooks": [{"type": "command", "command": "\"C:/abs/share/uni-edit/hooks/run-hook.cmd\" pre-tool-guard"}]},
    {"matcher": "^exec$",
     "hooks": [{"type": "command", "command": "\"C:/abs/share/uni-edit/hooks/run-hook.cmd\" pre-tool-bash-guard"}]}
  ],
  "PostToolUse": [
    {"matcher": "^(edit|write|exec)$",
     "hooks": [{"type": "command", "command": "\"C:/abs/share/uni-edit/hooks/run-hook.cmd\" post-tool-verify"}]}
  ]
}
```

- 拦截结果同时带 Claude Code 的 `hookSpecificOutput.permissionDecision` 和
  Devin 文档规定的顶层 `decision: "block"`；
- 和 Claude Code 一样，只有仓库里存在 `.uni-edit.toml` 且路径受管时才拦截；
- Devin 的 `apply_patch` 工具没有单一的 `file_path`，目前不在拦截范围内；
- `doctor --adapter` 还没有 `devin` 这一项，这份配置需要手工放置。

### 遥测（适用于所有 MCP 宿主，ADR-0067）

给 MCP server 进程加一个环境变量即可开启旁路遥测（协议响应零变化，
事件不含任何文件内容）：

```json
{
  "mcpServers": {
    "uni-edit": {
      "command": "uni-edit-mcp",
      "env": {"UNI_EDIT_TELEMETRY": "1"}
    }
  }
}
```

- `UNI_EDIT_TELEMETRY=1`（或 `true` / `ndjson`）写入平台默认目录：
  Windows `%LOCALAPPDATA%\uni-edit\telemetry\`，Linux/macOS
  `~/.local/state/uni-edit/`；
- `UNI_EDIT_TELEMETRY=ndjson:<绝对目录>` 指定自定义目录，多宿主可共用；
- 可选 `UNI_EDIT_AGENT_ID=<模型/宿主标注>` 补充 `clientInfo` 分不出的维度；
- VS Code 的 `mcp.json`、ZCode 的 MCP 配置同样支持 env 字段，写法一致。

验证与读数（改完 env 需重启对应宿主的 server 实例）：

```bash
# 状态一眼可见：active / dir / events
# （MCP: uni_edit_doctor；CLI: uni-edit doctor --json）
python scripts/telemetry_report.py "%LOCALAPPDATA%/uni-edit/telemetry"      # Windows
python scripts/telemetry_report.py ~/.local/state/uni-edit                  # Linux/macOS
```

报告分三节：proof 经济学（利用率、链式占比、机械重读、字节占比——E8 瘦身
决策的供数）、工具健康度（延迟分位、错误分布、恢复成功率）、agent 记分卡
（按宿主分组的观察性对比，默认匿名）。详见
`docs/telemetry-observability-plan.md`。

不想手动走这些步骤的用户：直接让 agent「按 `skills/uni-edit-setup` 帮我装好
并配置 uni-edit」。该 skill 会代劳安装与配置，只在安装方式、宿主选择、工作区
策略、遥测授权四个决策点询问，遥测默认关闭、必须明确同意才会开启。

---

## 方案 D：补齐 Plugin 元数据

当前 `.claude-plugin/plugin.json` 较精简。建议对齐 `.cursor-plugin/plugin.json`：

```json
{
  "name": "uni-edit",
  "description": "...",
  "version": "0.1.0",
  "skills": "./skills/",
  "hooks": "./hooks/hooks.json"
}
```

使 CC 自动发现 `skills/using-uni-edit/SKILL.md`。SessionStart 只注入低于 1,000 字节的最小策略；完整 skill 在复杂锚点、风险或排障时按需加载。

---

## 图表

### 图 8：总体架构

```mermaid
flowchart TD
    subgraph cc [Claude Code 内置]
        Edit[Edit / Write]
        Bash[Bash]
        MCP[MCP 工具]
        RFS[readFileState]
    end

    subgraph plugin [uni-edit Plugin]
        SS[SessionStart + Skill]
        PreE[PreToolUse: Edit|Write]
        PreB[PreToolUse: Bash]
        Post[PostToolUse: verify]
        MCPsrv[MCP Server]
    end

    subgraph cli [uni-edit CLI]
        inspect[inspect]
        read[read]
        create[create]
        replace[replace]
        patch[patch]
        apply[apply]
        verify[verify]
    end

    SS -->|软约束| Edit
    PreE -->|deny 受管文件| Edit
    Edit --> RFS
    PreB -->|deny 直写| Bash
    Bash -->|uni-edit 命令| cli
    MCP --> MCPsrv --> cli
    Edit --> Post
    Bash --> Post
    Post --> verify
```

### 图 9：uni-edit 项目内三层职责

与 `docs/architecture.md` 一致，Claude Code 接入落在第 2 层（agent adapter）：

```mermaid
flowchart TB
    subgraph L1 [第 1 层 — uni-edit CLI]
        CLI[inspect / read / create / replace / patch / apply / verify]
    end

    subgraph L2 [第 2 层 — agent adapter · 本文档]
        Plugin[Claude Code Plugin]
        Hooks[Pre/PostToolUse hooks]
        Skill[using-uni-edit skill]
        MCPnode[MCP server 候选（未批准）]
    end

    subgraph L3 [第 3 层 — project policy]
        Toml[.uni-edit.toml]
        ClaudeMd[CLAUDE.md / AGENTS.md]
        Tests[单元测试]
    end

    Agent([Claude Code Agent]) --> L2
    L2 --> L1
    L3 --> L1
    L3 --> L2
```

---

## 已定决策（grill session）

以下决策来自 Claude Code 硬约束集成的讨论，术语见根目录 `CONTEXT.md`，`readFileState` 绕过见 `docs/adr/0001-managed-files-bypass-readfilestate.md`。

| # | 议题 | 决定 |
|---|------|------|
| 1 | 受管范围 | **路径策略**：`defaults.managed` + 首个匹配规则；无需读取文件字节（ADR-0012） |
| 2 | Bash 拦截 | **引号感知词法守卫** + 目标路径策略；仅作 guardrail，不是 shell sandbox |
| 3 | verify 失败 | **软反馈**（`additionalContext`，不阻断） |
| 4 | verify 触发 | Bash：**仅写操作后** `verify --changed` + **受管过滤** + **会话去重**；Edit/Write：每次 `verify FILE` |
| 5 | CLI 路径 | **版本匹配的已安装 Rust binary** → PATH 上的原生 `uni-edit`；缺失时可见失败，不转 Python |
| 6 | plugin.json | **skills** 声明；Claude Code **自动加载** `hooks/hooks.json`，manifest 中勿重复声明 `hooks` |
| 13 | MCP 时机 | ADR-0002 的验证门槛已满足；MCP 仅获得独立提案资格，并未自动进入路线图（ADR-0020） |
| 7 | 平台范围 | **仅 Claude Code**（Cursor 暂不纳入） |
| 8 | readFileState | **故意绕过**；既有文件 Read proof = anchor + `expect_hash`；新文件 = exclusive absence proof |
| 9 | deny 消息 | 既有文件给出聚焦 read + verified write；absent path 给出一条可执行 `create --content-file - --agent`；诊断时才 inspect/verify |
| 10 | Bash 黑名单 | **标准集**（重定向、复制/移动/截断、脚本写入、嵌套 shell 与替换表达式等） |
| 11 | 多重匹配消歧 | **上下文优先** + `occurrence` 退路，不新增行号 |
| 12 | 消歧文档落点 | **skill + deny 双写** |
| 14 | unified patch | **CLI target authoritative + revision-bound + zero-fuzz**；hunk-only 是节省 token 的正式输入形式（ADR-0028） |
| 15 | 聚焦 literal read | `read --find` 在 **exact decoded snapshot** 上查找，歧义位置有界，重复匹配必须显式 `--occurrence`（ADR-0029） |
| 16 | 截断续读 | 线性截断使用 `read --continue TOKEN --agent`；`uec2` token 绑定 canonical path、raw revision、剩余实际范围、effective policy/config mode、limits 与 budget scope（ADR-0030/0031） |
| 17 | agent 输出预算 | 64 KiB / 8192 默认限制覆盖 exact compact UTF-8 stdout、全部 metadata/token 与唯一末尾 LF；详细 JSON 保留 content 语义（ADR-0031） |
| 18 | 既有文件 batch | explicit version 2、同一 real config root、每文件 read revision、all-target preflight、per-path ordered replace 与 reverse conditional rollback；结果明确 `committed` / `rolled_back` / `partial_commit`，不宣称 cross-path/kernel-CAS/crash atomicity（ADR-0032） |

### 受管文件判定（策略 1）

1. 从 `file_path` 向上找不到 `.uni-edit.toml` → `unmanaged`，放行。
2. `policy` 命中 `managed = false` → `unmanaged`，放行。
3. `policy` 命中 `managed = true` → 受管，PreToolUse deny Edit/Write 与 Bash 直写。
4. 配置、根目录或判定出错 → `policy_error`，fail closed。

### Bash 写模式标准集

守卫按引号感知方式拆分 `;`、`&&`、`||`、管道、`&`、换行和分组符号，并识别输出重定向、`cp` / `mv` / `install` / `truncate` / `touch` / `rm` / `ln`、`dd of=`、`sed -i`、Perl inplace、`curl` / `wget` 输出、Python/Node/Ruby 常见写 API、嵌套 `shell -c`，以及命令、进程和反引号替换。目标路径判定只检查写入效果，所以从受管源复制到非受管目标仍可放行。

`uni-edit` 只在每个命令段的可执行位置被识别；若命令中出现任何 `uni-edit`
调用，则所有可执行段都必须是允许的 `uni-edit` 操作。混入其他命令、输出
重定向或替换表达式都会拒绝。安全的 `uni-edit patch FILE -`、
`uni-edit apply -` 和 `uni-edit create --content-file -` heredoc 输入仍可使用，
但 delimiter 必须显式加引号（例如 `<<'PATCH'`）；未加引号的 heredoc
会发生 shell 展开，因此守卫拒绝。

同一引号感知规则把单引号包裹的 `read --find` literal 中的 `>`、`;`、`|`
等元字符视为数据；真实的未引号输出重定向，以及活动的命令、进程或反引号
替换仍然 fail closed。

同一只读分类允许 shell-safe 的
`uni-edit read --continue TOKEN --agent|--json`。续读不带 FILE，也不能覆盖
config、selection 或 limits，并且必须沿用 token 的 `compact`/`content`
输出模式；scope、path、policy 或 revision 漂移由 core 在返回任何续页文本前
fail closed。真实重定向或替换表达式仍被守卫拒绝。

#### 安全边界

该守卫是启发式纵深防御，不是完整 shell AST、进程沙箱或针对恶意用户的安全边界。别名、函数、任意脚本/解释器、动态展开和其他间接副作用仍可能绕过分类。因此必须同时依赖最小权限、核心写前预检、乐观并发校验，以及写后/Git 基线验证。

### Anchor text 消歧

- 仅知道精确锚文本时，先运行 `read FILE --find 'LITERAL' --agent`；查找在当前 exact decoded snapshot 上进行，区分大小写、非重叠，并返回完整文件 revision。
- 零匹配返回 `target_not_found`；唯一匹配直接成功；多匹配且未指定 occurrence 返回 `ambiguous_match`，只报告前八个位置，并用 `locations_truncated` 标记其余位置。
- 重复匹配先扩大 literal 或读取更宽结构；仍需选择时显式传 `--occurrence N`（1-based），绝不默认选择第一项。
- 以连字符开头的 literal 使用等号形式，例如 `--find=-literal`，避免被参数解析器当成选项。

### Unified patch 边界

已知行位置的编辑可使用：

```bash
uni-edit patch FILE - --expect-hash REVISION --agent <<'PATCH'
@@ -10 +10 @@
-before
+after
PATCH
```

`PATCH_SOURCE` 为 UTF-8 文件或 stdin `-`。hunk-only 省掉冗余路径头、JSON
字段与转义、old/new 临时文件；因此仍是两次 agent 调用，但第二次调用的
token 和权限摩擦更低。标准 `---` / `+++` 头也可出现，但不会解析为磁盘
目标；唯一写入目标始终是 CLI `FILE`。

核心不调用系统 `patch` 或 `git apply`。old/new 坐标、count、顺序、
context、删除文本和 `\ No newline at end of file` 必须精确匹配 read
返回的 revision，不做 offset、空白宽容或 fuzz。第二文件、create/delete、
rename/copy、mode-only 与 binary patch 在写盘前拒绝。

patch transport 始终是 UTF-8；目标仍按自身 GBK、UTF-16、BOM 与 newline
规则编码。未触及/context 行保留原 LF、CRLF、CR 或 EOF 状态，新增行使用
生效 newline，EOF marker 显式控制无末尾换行。`--dry-run` 经过相同的
revision、解析和 candidate preflight，但跳过原子替换与写后 verify。

## 推荐实施顺序

以下 Phase 1/1.5 条目记录已经完成的 rollout。未来工作以活动登记表为准。

### Phase 1（优先）

- [x] `hooks/pre-tool-guard` — PreToolUse，matcher `Edit|Write`
- [x] `hooks/pre-tool-bash-guard` — PreToolUse，matcher `Bash`
- [x] `hooks/post-tool-verify` — PostToolUse
- [x] `hooks/lib.sh` — 共享 `uni_edit_cmd`、`is_managed_file`、写模式检测
- [x] 更新 `hooks/hooks.json`
- [x] 补全 `.claude-plugin/plugin.json` 的 `skills` 路径（hooks 由 CC 自动加载 `hooks/hooks.json`）
- [x] 项目采用**策略 1（宽）**
- [x] `skills/using-uni-edit/SKILL.md` 增加 Anchor text 小节
- [x] 本仓库 **project scope** 安装 plugin（`.claude/settings.json`）
### Phase 1 使用反馈修复（session `session-a`）

consumer-repo-b 实测：编码保护有效，但 agent 效率与 PostToolUse 噪声需修。

| 问题 | 修复 |
|------|------|
| `./uni-edit` 在消费仓库不存在，agent 全盘搜索 CLI | `skills/using-uni-edit/SKILL.md` 明确 CLI 解析顺序：`$CLAUDE_PLUGIN_ROOT/uni-edit` → PATH；禁止搜盘与硬编码路径 |
| 单行注释任务触发 ~10 次 Bash | 当时收敛为四步流；ADR-0016 后进一步收敛为聚焦 read + 内置验证 write 两步 |
| 每次只读 Bash 后 PostToolUse 重复注入 ambiguous-encoding 警告 | `post-tool-verify` 仅在写操作 Bash 后跑 `verify --changed`；同会话同类警告去重 |
| 对 GBK 文件跑 `git diff` 误导 | skill 禁止对 legacy 编码文件用 `git diff` 确认；用 `uni-edit read` |
| 输出冗长 | skill 增加简短完成模板（文件 / 改动 / 编码） |

涉及文件：`hooks/lib.sh`、`hooks/post-tool-verify`、`skills/using-uni-edit/SKILL.md`、`tests/test_hooks.py`。
### Phase 1 使用反馈修复（session `session-b`，第二轮）

| 问题 | 修复 |
|------|------|
| Bash 子进程无 `CLAUDE_PLUGIN_ROOT`，`uni-edit` 首条命令 127 | **ADR-0003**：`scripts/install-cli-path.sh` 安装到 `~/.local/bin`；消费仓 `./uni-edit` 包装 |
| Agent 仍 `find` 搜盘、硬编码 cache 路径 | SKILL 改为 PATH 优先；禁止搜盘；SessionStart 注入 hook 解析出的 CLI 路径 |
| `2>/dev/null` 触发 PostToolUse `verify --changed` | `has_write_pattern` 排除 fd 重定向（`2>`、`1>&2`） |
| permission allowlist 碎片化 | consumer-repo-b：`Bash(uni-edit *)`、`Bash(./uni-edit *)`；移除硬编码 cache 路径 |

涉及：`scripts/install-cli-path.sh`、`hooks/lib.sh`、`hooks/session-start`、`skills/using-uni-edit/SKILL.md`、`docs/adr/0003-agent-cli-via-global-path.md`、consumer-repo-b `uni-edit` + `.claude/settings.local.json`。

### Phase 1.5 使用反馈修复（session `session-c`，第三轮）

| 问题 | 修复 |
|------|------|
| SessionStart 已注入 SKILL，agent 仍调 `Skill(uni-edit:using-uni-edit)` | SKILL 明确禁止重复调用 Skill 工具 |
| native `Write` 写 `/tmp` 编辑 spec 触发 PostToolUse verify | PostToolUse 仅对 `is_managed_file` 的 Write/Edit 跑 verify；ADR-0007 后多编辑优先使用 `apply -` stdin |
| `uni-edit replace --help` 触发 `verify --changed`（~8s） | `is_uni_edit_write_command` 将 `--help`/`-h` 视为只读 |
| SessionStart 显示 `uni_edit_tool//uni-edit` | `uni_edit_cmd` 去掉 `CLAUDE_PLUGIN_ROOT` 尾部 `/` |
| Agent 把多条 shell 命令链成「脚本」 | SKILL 要求一次 Bash 只运行一个 `uni-edit` 调用；typed MCP 仍是未批准候选，不是既定 Phase 2 交付 |

详见 `docs/adr/0004-phase1-5-workflow-noise.md`。

### Stage 2 低噪声收敛（ADR-0016 / ADR-0017 / ADR-0018 / ADR-0019）

| 问题 | 当前决策 |
|------|----------|
| SessionStart 全文注入约 13 KB | 读取 662-byte 共享 bootstrap，最终 context 低于 1,000 bytes；完整 skill 按需加载 |
| OpenCode/Gemini 默认加载完整 skill 或独立摘要 | SessionStart、OpenCode、Gemini 共用 `BOOTSTRAP.md`，避免策略和 token budget 漂移 |
| doctor 用 Claude hooks 判断所有 adapter | 各宿主独立检查 transport/artifact/runtime，并分别报告 bootstrap、skill、hook、write guard 与 post verify |
| 每次 hook 串行启动多个 Python/CLI helper | 每个入口只启动一个 Python 决策进程；优先直接调用随插件分发的 core |
| 成功输出也提示下一步 | 成功只返回 `{}`；仅错误或 deny 返回 `next_action` |
| Windows 找不到 Bash 时静默放行 | `run-hook.cmd` 明确报错并返回非零；`doctor` 同时检查完整 hook bundle 与可执行能力 |
| 新仓库复制宽配置导致所有文本进入工作流 | consumer template 改为 `managed = false`；`init --scan` 提供待审核的精确风险规则 |
| legacy 文件难以安全 review | `diff` 解码 Git 基线；`preview` / `apply --dry-run` / `patch --dry-run` 做不落盘 candidate 检查，默认限制 120 行 |
| 多文件逐一 apply 到后段才发现 stale/invalid target | version 2 batch 在首次替换前预检全部 revision/candidate；提交失败只条件回滚本 batch candidate，检测到 external version 则保留并报告 recovery |
| `newline = lf/crlf` 是否迁移全文件不清楚 | 旧短值明确等同 `require-*`；只有显式 `migrate-*` 才规范化完整 candidate |

强约束目前仅指 **Claude Code 成功加载且能执行这些 hooks** 的场景。
Cursor、OpenCode、Gemini 与 Codex 的说明/skill 本身属于 guidance-only，
除非宿主另行接入等价的 Pre/PostToolUse 执行机制。

安装或排障后可运行：

```bash
uni-edit doctor --adapter claude --agent
```

输出会把 adapter 标记为 `hard_guardrail`、`guidance_only` 或
`unavailable`，并给出本宿主实际可用的 bootstrap/skill/hooks/write
guard/post verify；仅有说明文件或别的宿主 hook 不会被误认为强约束。

## 安装 plugin

见 `.claude/INSTALL.md`。发行用户先运行归档内的 `install.sh` /
`install.ps1`，把 native `uni-edit` 放到 PATH，再将稳定的
`share/uni-edit` 注册为 marketplace。

本地开发快速路径必须先构建 Rust binary：

```bash
cargo build --manifest-path crates/Cargo.toml --release --locked
claude plugin marketplace add /path/to/uni_edit_tool
claude plugin install uni-edit@uni-edit-dev --scope project
claude plugin list   # 确认 uni-edit@uni-edit-dev enabled
```

安装后在新会话中执行 `/reload-plugins` 以加载 hooks，并运行
`uni-edit doctor --adapter claude --agent` 验证版本匹配的原生运行时。

### MCP 状态（产品已落地；plugin 挂载仍可选）

产品二进制 `uni-edit-mcp` 已按 ADR-0056 / ADR-0058 落地（见上文「方案 C」）。
Host 自行配置 `mcpServers` 即可；本仓库 **不** 在 plugin 清单里强制挂载
MCP。仍可选的后续工作：

- 在 `.claude-plugin` / `.cursor-plugin` 中按需声明 `mcpServers`（独立批准）；
- 更新 `skills/using-uni-edit/SKILL.md`：明确 MCP 与 Bash fallback。

参考树不得再承载 MCP 实现；禁止新增 `reference/python/**/mcp.py`。

### 其他未批准候选

- `FileChanged` hook：外部改动时触发 verify；
- `verify --changed` 接入 pre-commit；
- `.claude/INSTALL.md` 安装说明已经完成。

---

## 与现有仓库组件的对应

| 已有 | 本方案中的角色 |
|------|----------------|
| `CLAUDE.md` / `AGENTS.md` | 仓库级策略 |
| `skills/using-uni-edit/SKILL.md` | 行为契约 |
| `hooks/session-start` | SessionStart 最小策略软注入（完整 skill 按需） |
| `hooks/hooks.json` | 扩展 Pre/PostToolUse |
| `.uni-edit.toml` | 受管范围与编码规则 |
| `./uni-edit` | hook 脚本与 agent 调用的 CLI |

---

## 常见问题

### Q: PreToolUse deny Edit 后，是否绕过了 CC 的 read-before-write？

是，agent 改走 Bash/uni-edit 时不经过 `readFileState`。这是**刻意的**：
受管路径不应走 Edit/Write。既有文件在行号已知时运行
`read FILE --lines START-END --agent`，仅知道精确锚文本时运行
`read FILE --find 'LITERAL' --agent`；两者都从受控解码快照返回完整文件
revision，作为 `expect_hash`。新文件由 `create` 在 OS 层独占确认 absence。
两条路径都在核心中完成 candidate 预检和写后验证。

### Q: 只提供 old_string 够不够？

对 Edit 的内容匹配有帮助，但不能替代 read-before-write，也不能解决编码破坏。Write 无 old_string。Bash 直写两者都无。

### Q: 没有 `.uni-edit.toml` 的仓库怎么办？

hook 第一步应放行：整个 uni-edit 策略不生效，Edit/Write 行为与未装 plugin 时一致。

### Q: Windows 没有 Git Bash 时是否仍有硬约束？

没有。当前 hook 脚本依赖 Bash；runner 会明确报错并返回非零，不再静默
伪装为已执行。安装 Git Bash 后才能启用该 guardrail；运行
`uni-edit doctor --adapter claude --agent` 可获得结构化能力诊断。

---

## 参考

- CC 源码（提取）：`FileEditTool.ts`、`FileWriteTool.ts`、`fileStateCache.ts`、`utils/hooks.ts`
- CC 官方文档：[Tools reference — Edit tool behavior](https://code.claude.com/docs/en/tools-reference#edit-tool-behavior)
- 本仓库：`docs/architecture.md`、`docs/implementation-plan.md`、`skills/using-uni-edit/SKILL.md`
