# RedForge v0.2.0-m6：MCP Server 与 AI 集成

发布日期：2026-12-19

M5 让 RedForge 有了图形工作台和真实红石验收，但 AI 仍然只能通过聊天“猜”DSL。
M6 把编译、求值、逐拍波形、物理构建、文件读写、文档和 harness 调用暴露成
MCP 工具，AI 客户端可以在同一套编译器和物理后端上写代码、读诊断、验证并导出。

## 一条命令启动

```powershell
redforge mcp --dir C:\path\to\project
```

在 MCP 客户端里配置：

```json
{
  "mcpServers": {
    "redforge": {
      "command": "C:/path/to/redforge.exe",
      "args": ["mcp", "--dir", "C:/path/to/project"],
      "env": {
        "REDFORGE_HARNESS_DIR": "C:/path/to/redstone-harness"
      }
    }
  }
}
```

服务只通过 **stdio** 通信，不监听网络端口；stdout 只写 JSON-RPC 消息，日志写
stderr。`shutdown` 请求回复后进程退出。

## 这次能做什么

| 工具 | 作用 |
| --- | --- |
| `redforge_check` | 编译单文件或多文件工程，返回诊断、模块、端口和统计 |
| `redforge_eval` | 组合逻辑求值，返回输出值和二进制位 |
| `redforge_wave` | 逐拍功能仿真，时钟自动翻转 |
| `redforge_physical` | 真实布局布线；可导出 `.schem`，失败时返回结构化定位 |
| `redforge_list_examples` | 列出工程 `examples/` 下的 `.rf` |
| `redforge_read_file` | 读取工程内 `.rf` |
| `redforge_write_file` | 写入工程内 `.rf` |
| `redforge_docs` | 读取内置文档：`beginner` / `readme` / `mcp` / `m5b` / `m6` / `physical` |
| `redforge_harness` | 调用 `redstone-harness` 的 Node 原版验收脚本 |

推荐工作流：

1. `redforge_docs` 读 `beginner`，确认语法；
2. `redforge_write_file` 写 `.rf`；
3. `redforge_check` 编译，按 `diags` 里的 `file/line/col` 修；
4. 组合逻辑用 `redforge_eval`，时序逻辑用 `redforge_wave`；
5. `redforge_physical` 构建并导出，读 `ports` 写接线说明；
6. 构建失败时读 `failure.net/from/to` 和 `attempts`，换 `layout` 重试；
7. 需要原版验收时用 `redforge_harness`（先手动启动 MCHPRS 或官方服务端）。

## 失败定位

物理构建失败时返回稳定分类，AI 可以直接分支：

```json
{
  "ok": false,
  "error": "物理构建失败：网络 `g7` 从 (3, 4) 到 (80, 6) 布线失败",
  "failure": {
    "kind": "route_failed",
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

`kind` 包括 `route_failed`、`sequential_unsupported`、`too_large`、
`display_needs_seven_outputs` 等。

## 安全边界

- `--dir` 是工程根，文件工具只能读写其内部；
- 读写只接受 `.rf`，拒绝绝对路径、`..`、隐藏文件和非 ASCII 特殊字符；
- `.schem` 只允许写到工程内；
- `redforge_harness` 只执行固定的 `node vanilla/run_vanilla_spec.js`，
  不接受任意命令；
- harness 目录由 `REDFORGE_HARNESS_DIR` 显式指定；
- MCP Server 本身不持有模型或密钥。

## 验收

新增 MCP 单元测试覆盖协议初始化、工具列表、编译、求值、逐拍波形、物理端口、
未知工具、路径越界、示例列表/读写和内置文档。完整结果：

```powershell
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

M6 不改变编译器和物理后端；M3–M5 的官方 1.20.4 验收结论继续有效，包括
3/4/8 位加法器、46/151 门译码器和七段显示套件。

## 边界

- 只有 stdio，没有 HTTP/SSE；远程使用需要客户端或桥接层；
- 单线程顺序处理，物理构建期间其他 MCP 请求会等待；
- 工具集没有做权限分级，默认信任本机客户端；
- harness 依赖外部已启动的 Minecraft 服务端，MCP 不负责启停游戏；
- MCP 不包含大模型本身，AI 能力由客户端提供。

HTTP/SSE、远程鉴权和并发调度不在 M6 范围内；如需要应另立 ADR，而不是把
本地 stdio 服务直接暴露到网络。

细节见 [M6 技术报告](technical-report-m6.md)、[MCP 使用指南](mcp.md) 与
[ADR-0008](adr/0008-mcp-server.md)。
