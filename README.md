# uni-edit

> 面向 AI Agent 的字节保真文件编辑工具 —— 在混合编码（GBK / UTF-16 / BOM / CRLF）的仓库里，让 AI 改一行代码时不再悄悄毁掉整个文件。

![Rust](https://img.shields.io/badge/Rust-native%20default-orange) ![Platforms](https://img.shields.io/badge/native-Linux%20%7C%20macOS%20%7C%20Windows-blue) ![License](https://img.shields.io/badge/License-MIT-green)

## 30 秒安装

macOS / Linux（自动识别平台、下载并校验官方归档、按需配置 PATH）：

```bash
curl -fsSL https://raw.githubusercontent.com/drew2015hs/uni-edit/main/packaging/bootstrap.sh | sh
```

Windows PowerShell：

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://raw.githubusercontent.com/drew2015hs/uni-edit/main/packaging/bootstrap.ps1 | iex"
```

装好即用，无需 Python、无需 Rust 工具链：

```bash
uni-edit --version
```

> 不放心管道进 shell？先把脚本下载下来看一眼再运行，或走[手动/离线安装](#手动离线安装)。
>
> Linux x64 归档目前需要 glibc 2.39 或更新版本（例如 Ubuntu 24.04），更早的发行版见[手动/离线安装](#手动离线安装)里的说明。

## 第一次使用

进入你的仓库，让 uni-edit 找出有编码风险的文件并生成保护规则：

```bash
cd your-repo
uni-edit init --scan                                    # 只生成 .uni-edit.proposed.toml 提案，不改任何文件
uni-edit config check --config .uni-edit.proposed.toml  # 校验提案
mv .uni-edit.proposed.toml .uni-edit.toml               # 人工确认后激活
```

之后通过 uni-edit 读写文件，编码、BOM、换行就不会再被悄悄改坏。AI Agent
宿主（Claude Code 等）可再花一分钟接入自动护栏，见 [Agent 集成](#agent-集成)。

## 它解决什么问题

AI Agent 编辑文件时有一个典型的失败模式：

1. Agent 只想改一行；
2. 它的原生编辑工具会重写整个文件；
3. 保存路径悄悄把 `gbk` 变成 `utf-8`、丢掉 BOM、把 `CRLF` 统一成 `LF`。

结果是：diff 里出现成百上千行"没人改过"的变更，遗留系统的构建直接损坏。

`uni-edit` 把这三件事分开处理：

- **Agent 看到的**：统一的 UTF-8 文本视图；
- **文件保持的**：原始字节画像（编码、BOM、换行风格）；
- **写回走的**：唯一受控的 CLI，写前候选校验 + 写后自动验证。

## 核心特性

- **字节保真**：支持 `ascii` / `utf-8` / `utf-8+BOM` / `utf-16-le` / `utf-16-be` / `gbk`，编码检测带证据链，UTF-8/GBK 歧义时拒写并要求显式规则
- **乐观并发**：每次读返回全文件 `revision`（SHA-256），写操作必须携带 `expect_hash`，文件被外部修改立即失败
- **两步工作流**：一次聚焦读 + 一次验证写，为 Agent 的 token 成本专门优化
- **精确输出预算**：`--agent` 模式按最终 compact JSON 字节/token 精确计量，超限按整行边界截断并发续读 token
- **零模糊补丁**：`patch` 是严格 unified diff（无 offset 搜索、无 fuzz），坐标不符即拒绝
- **策略即配置**：`.uni-edit.toml` 按 glob 定义每类路径的编码/换行/托管策略，首条匹配生效
- **原生交付**：Rust 实现全部读写、诊断与 hook 能力；Python 仅保留为显式 maintainer reference，80/80 录制式黄金夹具逐字节锁定双实现契约

## 手动/离线安装

一行命令不可用（离线环境、内网镜像、审计要求）时，从 Release 页面手动安装。
`bootstrap.sh` 也支持 `UNI_EDIT_BASE_URL` 指向内网镜像目录（此时需显式
`--version`）与 `--no-modify-path` 保持 shell profile 不被触碰。

用户侧不需要 Python。发行版提供四个经过原生主机安装认证的归档：

| 平台 | Target | 归档 |
|---|---|---|
| Linux x64 | `x86_64-unknown-linux-gnu` | `.tar.gz` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `.tar.gz` |
| macOS Intel | `x86_64-apple-darwin` | `.tar.gz` |
| Windows x64 | `x86_64-pc-windows-msvc` | `.zip` |

Linux x64 归档里的二进制需要 glibc 2.39 或更新版本（例如 Ubuntu 24.04）。在 Ubuntu 22.04、
Debian 12、Rocky Linux 9、Amazon Linux 2023 以及更早的系统上，它会报
`GLIBC_2.39 not found`，一行安装命令也会在最后一步失败；这些系统目前需要
[从源码构建](#从源码开发)。

从同一 release 下载目标归档、对应 `.sha256` sidecar 和 `SHA256SUMS`，校验后安装。

POSIX：

```bash
tar -xzf uni-edit-<version>-<target>.tar.gz
cd uni-edit-<version>-<target>
./install.sh                         # 默认前缀 $HOME/.local
export PATH="${HOME}/.local/bin:${PATH}"
uni-edit --version
```

Windows PowerShell：

```powershell
Expand-Archive uni-edit-<version>-x86_64-pc-windows-msvc.zip
cd uni-edit-<version>-x86_64-pc-windows-msvc
.\install.ps1                       # 默认 %LOCALAPPDATA%\Programs\uni-edit
& "$env:LOCALAPPDATA\Programs\uni-edit\bin\uni-edit.exe" --version
# 安装器不会修改 PATH；如需直接运行 uni-edit.exe，请自行将上述 bin 目录加入 PATH。
```

安装器保留不可变旧版本，不联网、不改 shell profile。可离线列出并显式回滚：

```bash
./install.sh --list
./install.sh --rollback <version-target>
```

```powershell
.\install.ps1 -List
.\install.ps1 -Rollback <version-target>
```

升级时不需要先关闭 MCP 宿主：正在运行的 `uni-edit-mcp` 会继续使用旧版本，直到宿主
重启该服务。Windows 上安装器完成切换后会在 stderr 提示这一点，并留下一个仍被占用的
旧文件副本，下次安装或回滚时自动清除。`install.ps1` 在 Windows PowerShell 5.1 和
PowerShell 7 下都能运行。

### 从源码开发

仓库根目录的 `./uni-edit` 是 fail-closed Rust 开发入口；它只运行显式、release
或 debug 原生二进制，缺失时提示构建，绝不自动调用 Cargo 或降级到 Python：

```bash
cargo build --manifest-path crates/Cargo.toml --release --locked
./uni-edit --version
```

贡献者需要 Python 参考实现、质量和发布工具时：

```bash
python3 -m pip install -e ".[quality,release]"
uni-edit-reference --version
```

`uni-edit-reference` 仅用于差分、夹具录制和维护诊断，不是用户侧运行时。

## 快速开始

仓库初始化见上文[第一次使用](#第一次使用)。

### 标准两步编辑

第一步：聚焦读，拿到内容和 `revision`：

```bash
./uni-edit read path/to/file --lines 10-20 --agent
```

第二步：带着 `revision` 写回（三选一）：

```bash
# 结构化编辑（JSON spec）
./uni-edit apply - --agent <<'EOF'
{"file":"path/to/file","expect_hash":"REVISION_FROM_READ","edits":[{"type":"replace","old":"before\n","new":"after\n"}]}
EOF

# 已知位置的 unified diff（省去 JSON 转义）
./uni-edit patch path/to/file - --expect-hash REVISION_FROM_READ --agent <<'PATCH'
@@ -10 +10 @@
-before
+after
PATCH

# 单处文本替换
./uni-edit replace path/to/file --old 'before' --new 'after' \
  --expect-hash REVISION_FROM_READ --agent
```

`ok: true` 的结果已通过候选校验与写后验证，无需追加检查。

### 只知道锚点文本时

```bash
./uni-edit read path/to/file --find 'literal anchor' --agent
```

搜索精确、区分大小写、不做正则。零匹配报 `target_not_found`；多处匹配报
`ambiguous_match` 并列出候选位置，要求 `--occurrence N`，绝不默默选第一个。

### 新建文件

不要先用原生工具创建占位文件，一次独占创建并验证：

```bash
./uni-edit create path/to/new.txt --content-file - --agent <<'EOF'
new content
EOF
```

### 诊断

```bash
./uni-edit inspect path/to/file --json    # 完整字节画像（编码证据、BOM、换行分布）
./uni-edit explain path/to/file --json    # 生效规则 + 风险 + 建议动作
./uni-edit verify --changed --agent       # 检查 Git 变更文件是否仍然字节干净
./uni-edit doctor --adapter claude --agent # 检查运行时与 Agent 适配器状态
```

## 命令总览

| 命令 | 作用 | 关键点 |
|---|---|---|
| `read` | UTF-8 文本视图 | `--lines` / `--find` / `--continue`；`--agent` 带精确输出预算与续读 token |
| `inspect` | 文件字节画像 | SHA-256、编码候选与置信度、BOM、换行分布 |
| `create` | 独占新建 | 目标已存在任何目录项即 `path_exists`，绝不覆盖 |
| `replace` | 单处文本替换 | 多处匹配默认失败；内联 `--old`/`--new` 只适合单行短片段 |
| `patch` | 严格 unified diff | 零 fuzz；命令行 FILE 是唯一目标，补丁头不参与寻址 |
| `apply` / `preview` | 结构化编辑 / 干跑 | v1 单文件多编辑；v2 同根多文件批量，全量预检后逐文件原子提交 |
| `diff` | 与 Git 基线比较 | 需要 Git；非 Git 目录报 `not_git_repository`。双方都经策略解码，换行/BOM/编码变化以画像变更呈现 |
| `verify` | 字节健康检查 | `verify FILE` 只做单文件画像校验（编码/换行/BOM 是否符合规则），不需要 Git；`verify --changed` 才依赖 Git，对比 checkout 过滤后的 HEAD/index 画像，非 Git 目录报 `not_git_repository` |
| `uni_edit_resolve_patch`（typed 工具） | 有界补丁修复 | 只能修行号偏移不超过 `RESOLVER_WINDOW_LINES = 10` 行、窗口不超过 `RESOLVER_WINDOW_BYTES = 8192` 字节的补丁；删除行与上下文行必须与文件内容整行逐字相等，内容记错一个字符就救不了。内容不确定时先用 `uni_edit_read` 的 `find` 定向读取，再重写 hunk |
| `init --scan` | 生成策略提案 | 只为检测到的风险文件写精确规则，其余留人工审阅注释 |
| `config check` | 校验配置 | 严格 schema + 不可达规则检测 |
| `explain` | 解释单路径决策 | 根、规则、画像、风险、建议 |
| `policy` | 托管状态 | `managed` / `unmanaged` / `policy_error` |
| `doctor` | 环境自检 | 适配器能力如实分级：`hard_guardrail` / `guidance_only` / `unavailable` |

三种输出模式：默认人类可读；`--json` 详细诊断；`--agent` 单行 compact JSON（为
Agent 上下文成本优化）。错误统一带 `error` 代码与可执行的 `next_action`。

### Agent 读预算与续读

`read --agent` 默认限制最终 compact 输出 ≤ 64 KiB 与 ≤ 8192 估算 token（对
ASCII ≈ 字节/4，对中日韩 ≈ 每字 1 token），按完整行边界截断。截断响应附带
`truncated` / `next_line` / `continuation`，直接续读，无需重建任何状态：

```bash
uni-edit read --continue TOKEN --agent
```

`uec2` 续读 token 绑定规范路径、字节 revision、剩余范围、生效策略与原始限额；
文件或策略发生漂移即失败关闭，回到一次全新聚焦读。它可重放、无状态，但不是
密钥或授权凭证。

## 配置

默认配置文件为 `.uni-edit.toml`，规则按声明顺序首条匹配生效：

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

换行策略语义是显式的：

- `preserve`：只把插入/替换片段调整为文件主导风格，未触碰的行一律保持原样；
- `require-lf` / `require-crlf` / `require-cr`：要求现有整文件已合规，否则拒绝本次局部编辑；
- `migrate-lf` / `migrate-crlf` / `migrate-cr`：在下一次写入时刻意规范化整个候选。

托管状态在解码前就由路径决定；配置内路径无法逃逸项目根（含符号链接），托管
路径的 `expect_hash` 要求无法关闭。

## Agent 集成

本仓库自带多层适配：

所有适配器资产与 native binary 由同一个版本化 payload 发布；Claude 的 enforcing
hooks 直接调用 Rust，其他宿主只声明自身实际具备的引导能力。

| 宿主 | 形态 | 能力 |
|---|---|---|
| Claude Code | 插件（hooks + skill） | 硬护栏：拦截原生写 + 写后验证 |
| Cursor | SessionStart 注入 | 引导 |
| OpenCode | 插件（`.opencode/plugins/uni-edit.js`） | 引导 |
| Gemini / Codex / 通用 | `GEMINI.md` / `AGENTS.md` 策略文件 | 引导 |

共享引导文本只有一份（`skills/using-uni-edit/BOOTSTRAP.md`，<1KB），完整技能
按需加载。`doctor --adapter NAME` 会如实报告当前宿主拿到的是硬护栏还是仅引导，
一个适配器的文件从不为另一个适配器的能力作证（见
[ADR-0033](docs/adr/0033-shared-adapter-bootstrap-and-honest-diagnostics.md)）。

Claude Code 首次安装见 [.claude/INSTALL.md](.claude/INSTALL.md)；改动本仓库
CLI/hooks/skill 后的刷新清单见 [docs/claude-code-integration.md](docs/claude-code-integration.md)。

## 写安全边界

每个写命令（`create` / `replace` / `patch` / `apply`）都在内存中先构建**完整候选**：
必须通过往返解码、文本安全、编码、BOM、换行策略检查后才会触碰目标；失败返回
结构化错误，绝不覆盖现有目录项。

- 现有文件写入采用快照 + 原子替换 + 写后重载验证，观察到并发修改报
  `concurrent_modification`（用户态 compare-then-replace，缩小但不能消灭竞态窗口）；
- 硬链接文件与带平台 flags 的文件拒绝替换（替换会改变其语义）；
- v2 批量 apply 先全量预检再逐文件原子提交，非跨文件事务；中途失败按条件回滚，
  外部变更保留并列入 `recovery_required`（见 [ADR-0032](docs/adr/0032-all-preflight-batch-apply.md)）。

Bash hook 是防御性护栏而非 shell 解析器：对 `sed -i`、重定向、混合命令等按启发式
拦截，配合最小权限与写后验证使用，不应把 hook 放行当作命令安全的证明。

## 原生核心、参考实现与性能

CLI 的 JSON 输出就是 ABI（见 [docs/cli-json-contract.md](docs/cli-json-contract.md)）。
行为由 80 个录制式黄金夹具（`corpus/`）冻结，其中 27 个富写入夹具会核对完整
文件树、原始 stdin、模式与链接；任何实现只要给出可执行路径就能被
`corpus/runner.py` 通过纯 subprocess 验证，纯转换另由五组共享向量锁定。

用户默认入口现为 `crates/` 产出的纯 Rust CLI；Python 实现只以
`uni-edit-reference` 作为独立行为 oracle。两者共同通过 80/80 黄金夹具，Rust
原生覆盖全部命令、编码/换行引擎、安全写入状态机和 adapter hook。四个受支持
target 均在匹配原生主机上完成构建、安装、无 Python hook 与性能认证：

| 场景（macOS，中位数） | Python reference | Rust 默认 CLI | 原生工具参照 |
|---|---:|---:|---:|
| `inspect`（GBK 小文件） | 88.8 ms | 5.5 ms | `cat` 2.4 ms |
| `read --lines`（230KB） | 109.3 ms | 3.6 ms | `sed -n` 3.0 ms |
| `read --find`（230KB） | 98.9 ms | 4.3 ms | `grep -n` 4.8 ms |
| `read --agent` 截断分页（5MB） | 1311.9 ms | 45.8 ms | `cat` 6.2 ms |
| `read --find`（5MB，近末尾） | 1442.9 ms | 28.9 ms | `grep -n` 51.1 ms |

Rust 默认 CLI 的启动开销与 `cat` 同级（约 2.7 ms），搜索场景反超 `grep`；且每次调用
都附带编码检测、SHA-256 revision、换行分析与 JSON 计量这些原生工具不做的保障。

## 开发

```bash
python -m ruff check .            # 静态检查
python -m mypy src scripts/package_native.py scripts/native_archive_smoke.py scripts/native_manifest.py
python scripts/docs_checks.py     # 文档不变量
python -m unittest discover -v    # 全量测试（含 corpus 双核差分）
python scripts/release_checks.py  # 版本一致性
cargo fmt --manifest-path crates/Cargo.toml --all -- --check
cargo clippy --manifest-path crates/Cargo.toml --all-targets --locked -- -D warnings
cargo test --manifest-path crates/Cargo.toml --locked
```

- `reference/python/src/uni_edit/__init__.py` 是唯一版本源，`package.json`、插件清单与
  `crates/uni-edit-core/Cargo.toml` 是受检镜像；Rust 工具链由 `rust-toolchain.toml` 固定；
- CI 在 Linux x64、macOS arm64、macOS Intel、Windows x64 上强制执行 Rust
  fmt、clippy、单元/差分测试、release 构建、归档安装和无 Python adapter/hook
  冒烟；汇总 job 校验完整四目标集合并生成 `SHA256SUMS`，标签发布只消费认证产物；
- 设计文档见 [docs/architecture.md](docs/architecture.md)，决策记录见
  [docs/adr/](docs/adr/)，文档地图与生命周期见 [docs/README.md](docs/README.md)。

## 尚未实现

AST 感知编辑、批量写入的跨进程持久恢复、plugin 清单内自动挂载 MCP server（`uni-edit-mcp`
本身已落地，由宿主自行配置），以及发行签名/平台 notarization。

## License

[MIT](LICENSE)

原生归档另附 [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt)：二进制静态链接的 Rust 依赖的许可声明，由
`python scripts/third_party_licenses.py --write` 从 `crates/Cargo.lock` 生成。
