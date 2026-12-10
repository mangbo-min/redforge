# ADR-0008：MCP Server 作为 `redforge mcp` 子命令

- 状态：已采纳
- 日期：2026-12-10

## 背景

M6 要把编译、映射、布局、验证、导出和 harness 暴露给 AI 客户端，让 AI 能写 DSL、
读诊断、跑原版验收并自动修复。可选的接入方式包括：

1. 新建独立 crate / 二进制；
2. 在 `redforge` CLI 里加 `mcp` 子命令；
3. 做一个 HTTP 服务，再用适配器转 MCP。

## 决策

选择 **方案 2：`redforge mcp` 子命令**，使用 stdio + 行分隔 JSON-RPC 2.0。

- MCP 客户端通常以子进程方式启动服务器，`command = redforge, args = ["mcp"]` 最直接；
- 复用 CLI 已有的工程加载、编译和物理构建路径，不需要再造一套进程边界；
- 不引入新的 crate 依赖，协议层只用 `serde_json`；
- 与 Studio 共享新的 `engine` 模块（分析、诊断、统计、端口），避免两个入口行为漂移；
- stdout 只写协议消息，日志写 stderr，方便客户端解析；
- 文件工具限制在 `--dir` 工程根目录内，只允许 `.rf`；`.schem` 也只能写到工程内；
- `redforge_harness` 只调用固定的 Node 脚本，harness 目录由
  `REDFORGE_HARNESS_DIR` 指定，不接受任意 shell 命令。

## 后果

**收益**

- 同一台机器上，AI 与人类使用完全相同的编译器和物理后端；
- MCP 工具返回结构化诊断/失败定位，AI 可以直接根据 `file/line/col` 或
  `net/from/to` 修复；
- 不需要额外服务进程或端口，离线可用。

**代价**

- 不支持 HTTP/SSE 传输；远程客户端需要自行做 stdio 桥接；
- stdio 服务器是单线程顺序处理，物理构建期间不会响应其他请求；
- harness 仍依赖外部启动的 Minecraft 服务端，MCP 不负责生命周期管理；
- 协议版本默认 `2024-11-05`，并回显客户端请求的版本。

## 备选方案

- **独立 crate**：依赖边界更干净，但需要重复 CLI 的路径解析和工程加载，
  发布也要多一个二进制，收益不足。
- **HTTP 服务**：便于远程调用，但引入端口、鉴权和并发问题，与“本地优先”不符。
