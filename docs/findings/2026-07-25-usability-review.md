# Findings — 实测可用性评审（2026-07-25）

<!-- docs-status: archived -->

**状态**：会话证据存档。问题状态与优先级以
[`2026-07-23-deep-audit-and-roadmap.md`](2026-07-23-deep-audit-and-roadmap.md)
为准；本文仅记录本次实测证据与建议，待并入活动登记册。

**来源**：2026-07-25 会话 — 在 `/tmp/ue-sandbox` 沙盒（GBK+CRLF、UTF-8 BOM、
纯 UTF-8、184KB ASCII 大文件）完整走查 `init --scan` → `read --find` /
`--lines` → `patch` / `replace` / `apply` / `create`，含 5 类故意错误场景与
续读链实测。

---

## 验证通过项

- GBK+CRLF 文件经 `patch` 后字节级校验无污染（编码、换行符、BOM 均保真）。
- 两步工作流（`read --find` → `patch - --expect-hash`）无临时文件、无 JSON
  转义，为最顺路径。
- 错误响应全部结构化且带 `next_action`：`hash_mismatch`（附当前 revision）、
  `hash_required`、`ambiguous_match`（附候选位置）、`patch_context_mismatch`、
  `parent_not_found`。agent 可零思考自恢复。
- new==old 的 `replace` 返回 `ok:true, changed:false`，幂等处理干净。
- `--find=--dry-run` 连写形式解析正确；`init --scan` 准确识别 GBK 与 BOM
  文件并生成窄提案。
- CLI 启动约 83ms，`doctor --agent` 在 standalone 无 Git 环境下诚实报告
  `guidance_only` 与 warnings。

## 发现清单

### G1. token 估算约 4 倍虚高，大文件线性读需 33 次调用 — 高

`estimate_read_tokens_from_counts`（`src/uni_edit/core.py`）取
`max(char_count, bytes/4)`，对 ASCII 文本等于 1 字符 = 1 token。实测
184KB ASCII 文件默认预算下每页仅约 7KB / 78 行，读完需 33 次
`--continue`；`max_tokens=8192` 永远先于 `max_bytes=65536` 触顶，byte
预算形同虚设。agent 需自知加 `--max-tokens 60000` 才能一页读 58KB，属隐性
知识。

建议：ASCII 主导文本改用接近 `bytes/4` 的估算（如
`max(non_ascii_chars, bytes/4)` 变体），或将默认 `max_tokens` 提高至
16-32K；保留确定性（ADR-0031 约束）。

### G2. `replace` 内联 `--old` / `--new` 存在但文档不提 — 中

`replace --help` 显示支持内联参数，但 `AGENTS.md` 与 README 仅教
`--old-file` / `--new-file` 临时文件路径。单行小改动写两个临时文件明显
繁琐。建议：文档放开单行场景内联用法，或明示不推荐原因（shell 转义
风险），消除"隐藏能力"状态。

### G3. `read --find` 默认上下文 ±2 行偏小 — 中

确认"是否目标函数"时常需二次 `--context 10` 或转 `--lines`。find 已返回
完整 revision，提高默认 context 至 4-5 行边际成本低。

### G4. README quick start 的 `apply` 示例为占位符 — 低

第 35 行示例 JSON 写 `"edits":[...]`，完整 v1 spec 例子在约 200 行之后；
首次上手 agent 需要翻找。建议：quick start 处内联一个最小完整 spec。

### G5. `create` 不自动建父目录 — 低（可接受）

`parent_not_found` 提示清楚，属刻意设计；代价是 agent 多一轮 `mkdir -p`。
不建议改，仅记录。

## 结论

日常"读一小段-改一处"主路径不卡手，错误恢复体验优于多数原生编辑工具；
唯一显著硌手点是 G1 大文件线性读取，建议优先处理。
