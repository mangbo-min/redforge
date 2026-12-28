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
| `textDocument/completion` | ✅ 关键字 + 标准单元 + `@redstone` + 模块名 + 当前文件声明的信号/函数/循环变量 |
| `textDocument/definition` | ✅ 模块、端口、实例、信号、函数与函数参数、`integer`/`genvar` 循环变量，可跨已打开文件 |
| `textDocument/references` | ✅ 模块、端口、实例、信号、函数、循环变量（端口键会关联实例实参） |
| `textDocument/prepareRename` / `rename` | ✅ 同作用域重命名，拒绝非法标识符与作用域内重名 |
| `textDocument/formatting` | ✅ 按花括号层级缩进，支持空格或 Tab 选项 |

所有位置使用 LSP 规定的 0-based 行号与 **UTF-16 code unit** 列号；诊断范围由源码
行文本换算，包含中文注释或字符串时也能对齐编辑器光标。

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
诊断推送与 UTF-16 列换算、补全（含 v1.0 关键字、标准单元与 `@redstone`）、
定义跳转（含跨文件端口与实参端口键）、引用查找、重命名及冲突/关键字拒绝、
函数与 `integer`/`genvar` 循环变量的定义与重命名、格式化、URI 路径解码和消息编解码。

## v1.0 语法支持

补全关键字与 `redforge-core` 词法器保持一致：`module`、`input`、`output`、`wire`、
`reg`、`assign`、`always`、`posedge`、`negedge`、`or`、`and`、`not`、`xor`、`if`、
`else`、`case`、`default`、`for`、`cell`、`signed`、`function`、`integer`、`genvar`。
补全还会提供 9 个内置标准单元 ID（`rs_not`、`rs_buf`、`rs_and2`、`rs_or2`、
`rs_xor2`、`rs_nand2`、`rs_nor2`、`rs_mux2`、`rs_dff`）和模块属性 `@redstone`
（触发字符包含 `@`）。

词法索引会把以下声明登记为模块内符号，供定义跳转、引用查找和重命名使用：

- `function [hi:lo] name(input [hi:lo] p, ...) { ... }` 的函数名和参数；函数体里
  给函数名赋值的返回变量按函数名引用处理；
- `integer i, j;` / `genvar i;` 以及 `for (integer i = 0; ...)` 里的循环变量。

函数与循环变量按模块级**扁平**符号处理：索引不做函数作用域隔离，函数内局部
变量（在函数体内声明的 `reg`/`wire`/`integer`）也归到所在模块。

## 边界

- 跳转、引用和重命名基于词法与声明扫描建立索引，不是完整语义分析；只覆盖当前
  已打开的文件，未打开文件不会自动纳入工程；
- 端口实参（`.port(sig)`）会解析到被实例化模块的端口；被实例化模块未打开时按
  未解析端口键保留并提示；
- 重命名只检查同一模块内的信号重名、同一模块内的实例重名以及模块重名，不检查
  跨模块端口映射改名后的连带影响，也不重命名端口声明本身在被实例化模块里的连接；
- 函数名、函数参数与循环变量是模块级扁平符号，函数作用域内的同名局部变量在
  索引里会并到一起，跨函数/循环的同名局部变量也可能被一起重命名；
- 格式化只按花括号深度调整行首缩进并统一行尾换行，不重排表达式、不拆分长行，
  块注释与字符串内的花括号会被忽略；
- 补全是基于声明的粗粒度扫描，不区分作用域，也不会过滤与上下文无关的关键字；
- 只编译当前打开的文件；每个模块都会单独当顶层编译一次，模块很多时有额外开销。

相关决策见 [ADR-0009](adr/0009-lsp-server.md)。
