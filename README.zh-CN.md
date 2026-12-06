# uni-edit

> 面向 AI 编码 Agent 的字节保真文件编辑工具。在 GBK、UTF-16、带 BOM 或 CRLF 的文件里改一行，其余字节原样不动。

[![CI](https://github.com/drew2015hs/uni-edit/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/drew2015hs/uni-edit/actions/workflows/ci.yml) [![Release](https://img.shields.io/github/v/release/drew2015hs/uni-edit)](https://github.com/drew2015hs/uni-edit/releases/latest) [![License: MIT](https://img.shields.io/badge/License-MIT-green)](LICENSE) ![Platforms](https://img.shields.io/badge/prebuilt-Linux%20%7C%20macOS%20%7C%20Windows-blue)

[English](README.md) | **简体中文**

![同一处单行修改：不用和使用 uni-edit 的对比](docs/assets/demo.svg)

AI 编码 Agent 改文件的方式是：把文件读成文本，再把整个文件写回去。文件不是纯 UTF-8 加 LF 换行时，这次写回可能把它重新编码：GBK 注释变成 U+FFFD，BOM 丢失，CRLF 变成 LF。diff 里出现一片没人想改的行，而被 U+FFFD 替换掉的文字无法从文件里恢复。

uni-edit 是一个 Rust CLI 加一个 MCP server，Agent 用它来完成这类修改：

- Agent 读到和写入的都是普通 UTF-8 文本；
- 文件保持原有的编码、BOM 和换行；
- 每次写入都要指明它基于哪个版本，写之前在内存里完成校验，写之后再验证一遍。

## 安装

macOS 和 Linux：

```bash
curl -fsSL https://raw.githubusercontent.com/drew2015hs/uni-edit/main/packaging/bootstrap.sh | sh
```

Windows（PowerShell）：

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/drew2015hs/uni-edit/main/packaging/bootstrap.ps1 | iex"
```

脚本会下载对应平台的发行归档，校验 SHA-256，然后安装两个可执行文件：`uni-edit`（CLI）和 `uni-edit-mcp`（MCP server）。使用时不需要 Python，也不需要 Rust 工具链。预编译归档覆盖 Linux x64 和 arm64（静态链接，不依赖 glibc）、macOS Apple Silicon 和 Intel、Windows x64。

想先看脚本再运行、从内网镜像安装或回滚版本，见[安装细节](#安装细节)。

## 试一下

```bash
# 一个 GBK 编码、CRLF 换行的文件：注释“// 中文注释”加一行代码
printf '// \xd6\xd0\xce\xc4\xd7\xa2\xca\xcd\r\nint value = 1;\r\n' > legacy.c

uni-edit inspect legacy.c
#   encoding: gbk (gbk)
#   newline: crlf

uni-edit read legacy.c --find 'int value = 1;' --agent
#   {"revision":"2c3add00...","risks":["encoding:gbk","newline:crlf","unmanaged"],
#    "lines":[{"number":1,"text":"// 中文注释\r\n"},{"number":2,"text":"int value = 1;\r\n"}], ...}

uni-edit replace legacy.c --old 'int value = 1;' --new 'int value = 2;' \
  --expect-hash 上一步返回的revision --agent
#   {"ok":true,"changed":true,"revision":"ad47a15a...","matches":1, ...}
```

文件仍然是 GBK 加 CRLF，只变了一行。写入时带的是旧版本号，就会以 `hash_mismatch` 失败，文件不会被改动。

## 接入你的 Agent

### MCP server

`uni-edit-mcp` 是一个 stdio MCP server，任何 MCP 宿主都可以这样接入：

```json
{
  "mcpServers": {
    "uni-edit": { "command": "uni-edit-mcp" }
  }
}
```

在 Claude Code 里是一条命令：

```bash
claude mcp add --scope user uni-edit -- uni-edit-mcp
```

- 宿主不继承你的 `PATH` 时，写绝对路径：`~/.local/bin/uni-edit-mcp`，Windows 上是 `%LOCALAPPDATA%\Programs\uni-edit\bin\uni-edit-mcp.exe`。
- 共 12 个工具：`uni_edit_read`、`uni_edit_replace`、`uni_edit_patch`、`uni_edit_apply`、`uni_edit_batch`、`uni_edit_create`、`uni_edit_preview`、`uni_edit_resolve_patch`、`uni_edit_diff`、`uni_edit_verify`、`uni_edit_explain`、`uni_edit_doctor`。`initialize` 返回的 instructions 里带有完整的工作流，Agent 不加载 skill 也能用。
- 传给工具的文件路径必须是绝对路径，server 不会用自己的工作目录去解析相对路径。
- `uni_edit_batch` 在一次调用里完成一次读和若干次写。每一步都先在内存里校验，任何一步失败都不会写入。
- 会截断长结果的宿主，或者读取 `structuredContent` 的程序，可以用两个环境变量调整返回格式，见[接入指南](docs/claude-code-integration.md)。

### Claude Code 插件

插件带 hooks 和一个 skill。仓库里有经过审阅的 `.uni-edit.toml` 时，hooks 会拦住内置 `Edit`、`Write` 对受管文件的写入，并在每次写入后校验变更的文件。先装好可执行文件，再执行：

```bash
claude plugin marketplace add drew2015hs/uni-edit
claude plugin install uni-edit@uni-edit-dev --scope project
uni-edit doctor --adapter claude --agent
```

安装目录里也有一份与已装二进制版本一致的插件：`~/.local/share/uni-edit`，Windows 上是 `%LOCALAPPDATA%\Programs\uni-edit\share\uni-edit`。细节见 [.claude/INSTALL.md](.claude/INSTALL.md)。

### 其他宿主

| 宿主 | 得到什么 | 接入方式 |
|---|---|---|
| Cursor | 会话开始时注入引导文本 | 安装目录里的 `.cursor-plugin/plugin.json` 和 `hooks/hooks-cursor.json` |
| OpenCode | 注入引导文本并注册 skill 的插件 | [.opencode/INSTALL.md](.opencode/INSTALL.md) |
| Codex | `using-uni-edit` skill 和 `AGENTS.md` 策略 | [.codex/INSTALL.md](.codex/INSTALL.md) |
| Gemini CLI | 导入共享引导文本的 `GEMINI.md` | 安装目录里的 `GEMINI.md` |

只有 Claude Code 插件有强制拦截，其余适配器都只是引导。`uni-edit doctor --adapter 名称` 会如实报告某个宿主拿到的是哪一种。

### 让 Agent 自己装

仓库带两个 [Agent Skills](skills/)：`using-uni-edit` 教 Agent 编辑流程；`uni-edit-setup` 让 Agent 代你安装可执行文件、写入 MCP 配置，并为当前仓库生成策略提案。每一步改动前它都会先问，遥测不经明确同意不会开启。对你的 Agent 说：

```text
按 https://github.com/drew2015hs/uni-edit 里的 uni-edit-setup skill，在这台机器上安装并配置 uni-edit
```

## 保护一个仓库

不做任何配置，uni-edit 也能用于任意文件。`.uni-edit.toml` 用来声明策略：哪些路径受管，各自必须保持什么编码和换行。

```bash
cd your-repo
uni-edit init --scan                                    # 只生成 .uni-edit.proposed.toml，不改其他任何文件
uni-edit config check --config .uni-edit.proposed.toml  # 校验提案
mv .uni-edit.proposed.toml .uni-edit.toml               # 人工确认后激活
```

扫描只为发现有风险的文件各写一条精确规则，其余文件保持不受管。规则按声明顺序匹配，首条命中生效：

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
```

- `preserve`：只把插入或替换的文本调整为文件的主导换行风格，没碰到的行保持原样；
- `require-lf` / `require-crlf` / `require-cr`：整个文件已经合规才允许编辑，否则拒绝；
- `migrate-lf` / `migrate-crlf` / `migrate-cr`：下一次写入时把整个文件规范化。

受管路径的 `expect_hash` 要求无法关闭；配置内的路径无法逃出项目根目录，符号链接也不行。

`uni-edit verify --changed` 检查 Git 报告为已变更的每个文件。即使没有任何配置，它也会报出相对 Git 基线已无法解码、编码被改变或新出现 U+FFFD 的文件，就像上图那样。

## 一次写入是怎么完成的

1. **读。** `read` 返回 UTF-8 文本和文件的 `revision`，即文件字节的 SHA-256。`--lines` 和 `--find` 只返回一个小窗口，大小按 Agent 的上下文成本设计。
2. **写。** `replace`、`patch`、`apply`、`create` 先在内存里按文件自己的编码、BOM 和换行构造出完整的候选文件。候选必须能解码回预期文本并通过策略检查，之后才会碰目标文件。
3. **发布。** 原子替换文件，重新读回并验证。`ok: true` 的结果已经通过这两道检查。

拿不准的时候，写入会失败，并给出错误码和 `next_action`：

- 版本号过期：`hash_mismatch`；
- 锚点文本出现多次：`ambiguous_match`，并列出候选位置，绝不默认取第一处；
- 文件既能按 UTF-8 也能按 GBK 解码：拒绝写入，直到有规则指明编码；
- `create` 的目标已存在：`path_exists`。

这套模型的边界写在明处：

- 并发修改靠用户态的“比较后替换”来发现，只能缩小竞态窗口，不能消除；
- 硬链接文件和带平台 flags 的文件拒绝替换，因为替换会改变它们的性质；
- 跨多个文件的批量 `apply` 先全部预检，再逐个文件提交。它不是跨文件事务，中途失败时会列出需要恢复的路径（见 [ADR-0032](docs/adr/0032-all-preflight-batch-apply.md)）；
- shell hook 靠启发式识别 `sed -i`、重定向之类的命令。它是护栏，不是沙箱。

## 命令

| 命令 | 作用 | 说明 |
|---|---|---|
| `read` | 文件的 UTF-8 视图 | `--lines`、`--find`、`--continue`；`--agent` 有精确的输出预算和续读 token |
| `inspect` | 字节画像 | SHA-256、编码候选与置信度、BOM、换行分布 |
| `create` | 新建文件 | 目标位置已有任何东西就以 `path_exists` 失败 |
| `replace` | 替换一处文本 | 多处匹配时失败，除非给出 `--occurrence N` |
| `patch` | 应用严格的 unified diff | 不做 fuzz、不搜索偏移；命令行里的文件是唯一目标 |
| `apply`、`preview` | 结构化编辑，以及干跑 | 单文件多处编辑，或多个文件一起预检 |
| `diff` | 与 Git 基线的解码后 diff | 编码、BOM、换行的变化以画像变更呈现 |
| `verify` | 字节健康检查 | `verify FILE` 按规则检查单个文件；`verify --changed` 检查 Git 的变更文件 |
| `init --scan` | 生成策略提案 | 只为发现有风险的文件写精确规则 |
| `config check` | 校验配置 | 严格 schema，并报告不可达的规则 |
| `explain`、`policy` | 解释某个路径为何被这样对待 | 根目录、规则、画像、风险、建议动作 |
| `doctor` | 环境自检 | 把每个适配器如实分级为 `hard_guardrail`、`guidance_only` 或 `unavailable` |

每个命令默认输出人类可读文本，`--json` 输出详细 JSON，`--agent` 输出单行紧凑 JSON。错误都带 `error` 代码和 `next_action`。

`read --agent` 把输出限制在 64 KiB 和约 8192 token 以内，并在整行边界截断。被截断的响应带 `continuation` token，`uni-edit read --continue TOKEN --agent` 直接续读，不需要重建任何状态；期间文件或策略变了，续读会失败。

## 怎么测的

- CLI 的 JSON 输出就是它的接口（见 [docs/cli-json-contract.md](docs/cli-json-contract.md)）。`corpus/` 里 81 个录制用例把它冻结下来：Rust 二进制在每个平台上都必须通过，另有一份独立的 Python 参考实现，对其中两者都实现的 55 个用例做对照。
- CI 在对应的原生主机上构建并测试五个 target：Linux x64 和 arm64、macOS arm64 和 Intel、Windows x64。每个任务都跑 Rust 测试、录制用例、在没有 Python 的环境里安装打好的归档，并在没有终端的情况下执行本 README 里的安装命令。
- 只有通过这些任务的产物才会被发布。

Rust CLI 的启动只要几毫秒。macOS 上的中位数：

| 场景 | Rust CLI | Python 参考实现 | 原生工具（作参照） |
|---|---:|---:|---:|
| `inspect`，GBK 小文件 | 5.5 ms | 88.8 ms | `cat` 2.4 ms |
| `read --lines`，230 KB | 3.6 ms | 109.3 ms | `sed -n` 3.0 ms |
| `read --find`，230 KB | 4.3 ms | 98.9 ms | `grep -n` 4.8 ms |
| `read --agent` 截断分页，5 MB | 45.8 ms | 1311.9 ms | `cat` 6.2 ms |
| `read --find` 命中在文件末尾附近，5 MB | 28.9 ms | 1442.9 ms | `grep -n` 51.1 ms |

## 安装细节

| 平台 | Target | 归档 |
|---|---|---|
| Linux x64 | `x86_64-unknown-linux-musl` | `.tar.gz` |
| Linux arm64 | `aarch64-unknown-linux-musl` | `.tar.gz` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `.tar.gz` |
| macOS Intel | `x86_64-apple-darwin` | `.tar.gz` |
| Windows x64 | `x86_64-pc-windows-msvc` | `.zip` |

Linux 二进制是静态链接的，glibc 和 musl 发行版上都能运行。

**安装脚本的选项。** `bootstrap.sh` 接受 `--version vX.Y.Z`、`--prefix DIR`、`--yes`（不询问，直接把 `bin` 目录加入 `PATH`）和 `--no-modify-path`。`bootstrap.ps1` 作为文件运行时接受 `-Version`、`-Prefix`、`-Yes` 和 `-NoModifyPath`。两者都读取 `UNI_EDIT_VERSION` 和 `UNI_EDIT_PREFIX`。没有终端时，两个脚本都不会改 `PATH`，只打印需要添加的那一行。

**镜像。** 把 `UNI_EDIT_BASE_URL` 设为存放归档及其 `.sha256` 文件的目录，并显式指定版本，脚本就不会访问 GitHub。

**手动安装。** 从[发布页](https://github.com/drew2015hs/uni-edit/releases/latest)下载对应 target 的归档、它的 `.sha256` 文件和 `SHA256SUMS`，核对哈希后运行归档里的安装器：

```bash
tar -xzf uni-edit-<version>-<target>.tar.gz
cd uni-edit-<version>-<target>
./install.sh                         # 默认前缀 $HOME/.local
```

```powershell
Expand-Archive uni-edit-<version>-x86_64-pc-windows-msvc.zip
cd uni-edit-<version>-x86_64-pc-windows-msvc
.\install.ps1                        # 默认前缀 %LOCALAPPDATA%\Programs\uni-edit
```

安装器离线工作，不改 shell profile，并保留旧版本：

```bash
./install.sh --list
./install.sh --rollback <version>-<target>
```

升级时不需要先关闭 MCP 宿主。正在运行的 `uni-edit-mcp` 会继续提供旧版本，直到宿主重启它。

## 尚未实现

- ASCII、UTF-8（带或不带 BOM）、UTF-16 LE/BE、GBK 之外的编码。GB18030、Big5、Shift-JIS 和旧的西文代码页目前不支持。
- 语法感知的编辑。
- 批量写入的跨进程持久恢复。
- 由插件清单自动挂载 MCP server；目前各宿主按上文自行配置。
- 发行二进制的签名或 notarization。

## 开发

```bash
cargo build --manifest-path crates/Cargo.toml --locked
cargo test --manifest-path crates/Cargo.toml --locked
python -m pip install -e "./reference/python[quality,release]"
python -m unittest discover -v
python scripts/docs_checks.py
```

完整的检查清单，以及本仓库对自己执行的编辑规则，见 [CONTRIBUTING.md](CONTRIBUTING.md)。设计见 [docs/architecture.md](docs/architecture.md)，每个决策都记录在 [docs/adr/](docs/adr/)，其余文档的位置见 [docs/README.md](docs/README.md)。

## License

[MIT](LICENSE)。发行归档另附 [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt)，即链接进二进制的各个库的许可声明。
