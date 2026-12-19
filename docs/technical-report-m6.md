# M6 技术报告：MCP Server 与 AI 集成

- 版本：`v0.2.0-m6`
- 日期：2026-12-19
- 相关：[ADR-0008](adr/0008-mcp-server.md)、[MCP 使用指南](mcp.md)、[v0.2.0-m6 发布说明](announcement-v0.2.0-m6.md)

## 1. 目标

M6 要让 AI 客户端真正参与 RedForge 的开发闭环，而不是只在聊天里“猜”DSL：

1. AI 能读入门文档和示例；
2. AI 能写 `.rf` 文件并编译；
3. AI 能读结构化诊断，定位到文件和行列；
4. AI 能对组合逻辑求真值、对时序逻辑跑逐拍波形；
5. AI 能触发真实红石布局布线并导出 `.schem`；
6. 构建失败时，AI 能拿到失败网络/坐标和每种布局的尝试记录，换策略重试；
7. 可选调用 `redstone-harness` 跑原版验收。

## 2. 形态

`redforge mcp [--dir DIR]` 是一个 stdio MCP Server：

- 每行一个 JSON-RPC 2.0 消息；
- stdout 只写协议消息，stderr 留给日志；
- 支持 `initialize`、`ping`、`shutdown`、`tools/list`、`tools/call`；
  `shutdown` 回复后进程退出，不继续读取 stdin；
- 不监听端口，不需要鉴权；
- 与 Studio 共用 `crates/cli/src/engine.rs`，编译/诊断/统计/端口完全同源。

没有新增 crate 依赖：协议层直接用 `serde_json`，进程调用用标准库。

## 3. 工具

| 工具 | 输入 | 输出 |
| --- | --- | --- |
| `redforge_check` | `source` 或 `files`，可选 `top` | `ok`、`diags`、`stats` |
| `redforge_eval` | 工程参数 + `inputs` | 输入/输出端口值、二进制位 |
| `redforge_wave` | 工程参数 + `ticks`、`stimulus` | 每拍输入/输出、时钟名 |
| `redforge_physical` | 工程参数 + `save`、`out`、`layout` | 尺寸、方块、端口坐标；失败时 `failure` |
| `redforge_list_examples` | — | `examples/` 下的 `.rf` |
| `redforge_read_file` | `path` | 源码 |
| `redforge_write_file` | `path`、`source` | 写入后的相对路径与字节数 |
| `redforge_docs` | `name` | 入门指南 / README / 技术报告 |
| `redforge_harness` | `spec`、`base`、`timeoutMs` | Node 脚本的 stdout/stderr/exit |

工程参数统一支持：

```json
{ "source": "module m(...) { ... }" }
```

或：

```json
{ "files": [{ "name": "a.rf", "source": "..." }], "top": "top" }
```

## 4. 失败定位

物理构建失败时，`redforge_physical` 返回与 Studio 相同的结构：

```json
{
  "ok": false,
  "error": "物理构建失败：网络 `g7` 从 (3, 4) 到 (80, 6) 布线失败",
  "failure": {
    "kind": "route_failed",
    "message": "网络 `g7` 从 (3, 4) 到 (80, 6) 布线失败",
    "net": "g7",
    "from": [3, 4],
    "to": [80, 6],
    "hint": "换一种布局策略重跑；仍失败时拆分模块。",
    "attempts": [
      { "index": 1, "layout": "线性 · 每行 8 门 · 间距 16×11", "message": "..." }
    ]
  }
}
```

`kind` 是稳定分类，AI 可以据此分支：`route_failed` 换布局/拆模块，
`sequential_unsupported` 改用波形，`too_large` 减少门数，
`display_needs_seven_outputs` 调整输出位宽。

## 5. 安全边界

- `--dir` 是工程根，文件工具只能读写其内部；
- 读写只接受 `.rf`，拒绝绝对路径、`..`、隐藏文件和非 ASCII 特殊字符；
- `.schem` 只允许写到工程内；
- `redforge_harness` 只执行固定的 `node vanilla/run_vanilla_spec.js`，
  不接受任意命令；
- harness 目录由 `REDFORGE_HARNESS_DIR` 显式指定；
- MCP Server 本身不持有模型或密钥。

## 6. 验收

单元测试（`crates/cli/src/mcp.rs`）：

| 测试 | 覆盖 |
| --- | --- |
| `initialize_reports_tools_capability` | 协议版本、tools 能力、serverInfo |
| `tools_list_contains_the_core_tools` | 工具注册完整性 |
| `check_tool_compiles_a_source` | 编译 + 统计 |
| `eval_tool_returns_output_bits` | 组合求值 |
| `wave_tool_ticks_a_dff` | 时钟翻转、DFF 逐拍输出 |
| `physical_tool_returns_port_coordinates` | 物理构建与端口 |
| `unknown_tool_is_marked_as_an_error` | 错误工具 |
| `path_guard_rejects_escapes` | 路径穿越与扩展名 |
| `file_tools_stay_inside_the_project_root` | 示例列表、读写、路径越界拒绝 |
| `docs_tool_serves_the_mcp_guide_and_m6_report` | 内置 MCP/M6 文档与未知文档错误 |

手工冒烟测试见 [MCP 使用指南 § 手工冒烟测试](mcp.md#手工冒烟测试)。

## 7. 边界与后续

M6 的范围是**本机 stdio 集成**。`redforge mcp` 不监听端口、不引入 HTTP/SSE，
也不做远程鉴权和并发调度；需要远程访问时，应由客户端或桥接层负责，并另立 ADR。

- 只有 stdio，没有 HTTP/SSE；远程使用需要客户端或桥接层；
- 单线程顺序处理，物理构建期间其他 MCP 请求会等待；
- harness 依赖外部已启动的 MCHPRS / 官方 1.20.4 服务端；
- 工具集没有做权限分级，默认信任本机客户端；
- 完整 0–9 七段译码器已能在 `--layout layered` 下物理布通（拆线重布，约 212 s）；
  8 位加法器现由默认 `auto` 的协商式布线兜底布通并通过官方 1.20.4 验收，详见
  [M5-b 技术报告 §7.2](technical-report-m5b.md)。
