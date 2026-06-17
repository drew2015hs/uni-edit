# uni-edit 实施计划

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
- [ ] 增加 MCP / plugin 级直接调用能力
- [x] 增加更细粒度字节范围替换

## 当前实现范围

当前已完成 Phase 1 到 Phase 3，以及 Phase 4 中的结构化插入、歧义编码保护、`verify --changed` 和字节范围替换。MCP server 和更深的平台直接调用能力仍作为后续增强。
