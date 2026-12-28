# RedForge MCP Server

`redforge mcp` 是一个本地 MCP（Model Context Protocol）服务器。它把 RedForge 的
编译、求值、逐拍波形、物理构建、文件读写和 harness 调用暴露给 AI 客户端，
让 AI 可以在同一套 DSL 和编译器上写代码、读诊断、验证并导出真实红石电路。

服务只通过 **stdio** 通信，不监听网络端口；日志写 stderr，stdout 只写 JSON-RPC 消息。
`shutdown` 请求回复后进程退出。

当前版本：`v0.2.0-m6`。发布说明见
[v0.2.0-m6](announcement-v0.2.0-m6.md)。

## 启动

```powershell
redforge mcp --dir C:\path\to\your\project
```

`--dir` 是工程根目录，默认当前目录。文件工具只能读写这个目录内的文件。

### Claude Code / 通用 MCP 客户端

把下面这段加到客户端的 MCP 配置里（`command` 建议写绝对路径）：

```json
{
  "mcpServers": {
    "redforge": {
      "command": "C:/path/to/redforge.exe",
      "args": ["mcp", "--dir", "C:/path/to/your/project"],
      "env": {
        "REDFORGE_HARNESS_DIR": "C:/path/to/redstone-harness"
      }
    }
  }
}
```

不配置 `REDFORGE_HARNESS_DIR` 时，其余工具照常工作，只有 `redforge_harness`
会返回“未设置”的提示。

## 工具

| 工具 | 作用 |
| --- | --- |
| `redforge_check` | 编译单文件或多文件工程，返回诊断、模块表、端口与统计 |
| `redforge_eval` | 组合逻辑求值，返回每个输出端口的值与二进制位 |
| `redforge_wave` | 逐拍功能仿真，时钟自动翻转，返回每拍输入/输出 |
| `redforge_physical` | 真实布局布线；可导出 `.schem`，失败时返回结构化定位 |
| `redforge_dot_matrix` | 生成 P3 4×4 / 8×8 / 16×16 点阵屏；可导出 `.schem` / `.litematic` / 时序 spec；可选内置 64 字符 8×8 字库文本用例 |
| `redforge_list_examples` | 列出工程 `examples/` 下的 `.rf` |
| `redforge_read_file` | 读取工程内 `.rf` |
| `redforge_write_file` | 写入工程内 `.rf`（自动建目录） |
| `redforge_docs` | 读取内置文档：`beginner` / `readme` / `mcp` / `m5b` / `m6` / `physical` |
| `redforge_harness` | 调用 `redstone-harness` 的 Node 验收脚本 |

工程参数有两种写法，任选其一：

```json
{ "source": "module m(input a, output y) { assign y = ~a; }", "top": "m" }
```

```json
{
  "files": [
    { "name": "half_adder.rf", "source": "..." },
    { "name": "top.rf", "source": "..." }
  ],
  "top": "ripple_add2"
}
```

`redforge_physical` 额外支持：

- `save`：是否写出 `.schem`，默认 `false`；
- `out`：相对工程根目录的 `.schem` 路径，默认 `redforge-out/<模块名>.schem`；
- `layout`：`auto` / `layered` / `linear`。

`redforge_dot_matrix` 不依赖 DSL 工程，参数：

- `size`：`4`（4×4，9 个输入位、16 盏灯、200 tick/步）、`8`（8×8，14 个输入位、
  64 盏灯、400 tick/步）或 `16`（16×16，23 个输入位、256 盏灯、400 tick/步），
  默认 `4`；
- `save`：是否写出 `.schem` / `.litematic` / harness 时序 spec（`.json`），默认 `false`；
- `out`：相对工程根目录的输出基名（可省略扩展名），默认
  `redforge-out/dot_matrix_<dim>`；三个产物并排写出；
- `origin`：时序 spec 的粘贴原点 `x,y,z`，缺省取 `RF_SPEC_ORIGIN` 或 `1612,80,2500`；
- `text`：可选字符串，用内置 64 字符 8×8 字库 `RF8x8-64`（ASCII `0x20..=0x5F`，
  6 位索引，小写折叠为大写，最多 32 字符）把逐页文本用例追加到时序 spec；
  8×8 每页 1 字、16×16 每页 2×2 共 4 字，4×4 屏、空文本和不支持的字符直接返回错误
  （在校验阶段失败，不触发布线）。`.schem` / `.litematic` 与不传 `text` 时一致。

返回 `dotMatrix`（`dim` / `rows` / `cols` / `dimensions` / `blocks` / `nets` /
`inputs` / `lamps` / `ticksPerStep` / `elapsedMs`）、`ports`（每个输入拉杆与
像素灯的 `key` 与 `x,y,z` 坐标）、`font`（未传 `text` 时为 `null`；传文本时为
`name` / `chars` / `glyph` / `indexBits` / `range` / `text` / `encoded` /
`cellsPerPage` / `pageCount` / `pages`，每页含 `text` 与 `#`/`.` 位图）和 `saved`
（未保存时为 `null`，保存后为 `schematic` / `spec` / `litematic` 三个相对路径）。
release 下 8×8 构建约 7 秒、16×16 约 18 秒。

失败时返回示例：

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

## AI 工作流

推荐让 AI 按这个顺序走：

1. `redforge_docs` 读 `beginner`，确认运算符和 v1.0 语法（编译期 `for`、组合函数 `function`、`cell` 模块/`rs_*` 标准单元、`@redstone(style/output/layout)` 模块属性）以及点阵屏 64 字符字库 `RF8x8-64` 的 `text` 用法；
2. `redforge_write_file` 写 `.rf`；
3. `redforge_check` 编译，按 `diags` 里的 `file/line/col` 修；
4. 组合逻辑用 `redforge_eval` 验证真值；时序逻辑用 `redforge_wave`；
5. `redforge_physical` 构建并导出，读 `ports` 写进接线说明；
6. 构建失败时读 `failure.net/from/to` 和 `attempts`，换 `layout` 重试；
7. 需要原版验收时用 `redforge_harness`（先手动启动 MCHPRS 或官方服务端）。

一个最小的端到端示例：

```text
redforge_check   { source: "module m(...) { ... }" }
redforge_eval    { source: "...", inputs: { a: 1, b: 0 } }
redforge_physical{ source: "...", save: true, layout: "auto" }
```

## 手工冒烟测试

MCP 是行分隔的 JSON-RPC，可以直接用管道测试：

```powershell
@'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{}}}
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"redforge_check","arguments":{"source":"module m(input a, output y) { assign y = ~a; }"}}}
'@ | redforge mcp --dir .
```

## 边界

- 只支持 stdio，不提供 HTTP/SSE 传输；
- 文件读写限制在工程根目录内，只接受 `.rf`；`.schem` 只能写到工程内；
- `redforge_harness` 只调用固定的 `node vanilla/run_vanilla_spec.js`，不执行任意命令；
- harness 需要外部已启动的 MCHPRS / 官方 1.20.4 服务端，MCP 不负责启停游戏；
- MCHPRS 是 512×512 plot 的快速回归环境，超过边界的宽板（`auto_add3` / `auto_add4` /
  `auto_deco45` / `auto_seven_seg`）在 MCHPRS 全量回归里显式 `SKIP`；`redforge_harness`
  调的官方 1.20.4 服务端没有这个限制，是最终裁决；
- MCP 不包含大模型本身，AI 能力由客户端提供；
- HTTP/SSE、远程鉴权和并发调度不在 M6 范围，如需要应另立 ADR。

相关决策见 [ADR-0008](adr/0008-mcp-server.md)。
