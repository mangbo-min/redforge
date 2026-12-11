# RedForge LSP 语言服务

`redforge lsp` 是一个最小的 LSP（Language Server Protocol）服务器，让编辑器在写
`.rf` 时实时看到编译器诊断，而不是先保存再跑命令行。

它只通过 **stdio** 通信，不监听端口。stdout 只写协议消息，日志写 stderr。

## 启动

```powershell
redforge lsp --dir C:\path\to\your\project
```

`--dir` 是工程根目录，用于把文件路径转成工程内相对名；省略时用当前目录。

## 编辑器配置

### VS Code（通用 LSP 客户端）

需要安装一个通用 LSP 客户端扩展（例如 `LSP-client`），然后新增服务器：

```json
{
  "redforge": {
    "command": "C:/path/to/redforge.exe",
    "args": ["lsp", "--dir", "${workspaceFolder}"],
    "filetypes": { "verilog": [".rf"] }
  }
}
```

不同扩展的字段名略有差异，核心是 `command = redforge`、`args = ["lsp", "--dir", ...]`。

### Neovim（内置 LSP）

```lua
vim.lsp.start({
  name = "redforge",
  cmd = { "redforge", "lsp", "--dir", vim.fn.getcwd() },
  root_dir = vim.fn.getcwd(),
})
```

## 支持的能力

| 能力 | 状态 |
| --- | --- |
| `initialize` / `shutdown` | ✅ |
| `textDocument/didOpen` / `didChange` / `didSave` / `didClose` | ✅ |
| `textDocument/publishDiagnostics` | ✅ 实时代码错误与警告 |
| `textDocument/completion` | ✅ 关键字 + 当前文件声明的信号 |
| 定义跳转 / 引用查找 | ⏳ 后续 |
| 重命名 / 代码操作 / 格式化 | ⏳ 后续 |

同步方式是 **全量同步**（`textDocumentSync = 1`）：每次修改都会把整段文本发给
服务器重新编译，对当前规模的 `.rf` 文件足够快。

## 诊断映射

编译器内部把所有文件拼成一个编译单元，诊断先落在合并源码的全局行号上；LSP
服务器再用 `FileMap` 把全局行号映射回「文件 + 文件内行号」，最后转成 LSP 的
0-based 行列。多文件工程里每个打开的文件都会收到自己的诊断。

编译器的默认行为只检查一个顶层模块（通常是最后一个）。为了让每个模块都得到
反馈，LSP 会先取得模块表，再逐个把模块当顶层编译一遍，最后按「文件 + 行列 +
错误码」去重合并。模块很多时这会有额外开销，但换来了“编辑任意模块都能看到
错误”。

没有位置信息的全局诊断（例如找不到顶层模块）会挂到当前最近编辑的文件上，
避免在编辑器里被静默丢弃。

## 手工冒烟测试

LSP 使用 `Content-Length` 头加 JSON 正文。可以用任意脚本按帧发送：

```text
Content-Length: 91\r\n\r\n
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}
```

仓库没有内置 LSP 客户端；`crates/cli/src/lsp.rs` 的单元测试覆盖了初始化、
诊断推送、补全和消息编解码。

## 边界

- 只做诊断与补全，不做语义级跳转或重构；
- 全量同步，超大文件会有编译开销；
- 只编译当前打开的文件，未打开的文件不会自动纳入工程；
- 每个模块都会单独当顶层编译一次，模块很多时有额外开销；
- 补全是基于声明的粗略扫描，不区分作用域。

相关决策见 [ADR-0009](adr/0009-lsp-server.md)。
