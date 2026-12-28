# RedForge DSL 入门指南

这份文档写给**没学过 Verilog、也没学过编程**的人。你只需要知道“输入决定输出”，
就能写出第一块红石电路。

> 更省事的办法：打开 Studio 的「学习」标签页，勾选真值表，点“载入编辑器”，
> 再按 `Ctrl+Enter`。你甚至不需要先看懂下面所有语法。

## 1. 一句话理解

电路就是一个**函数**：给几个输入（0 或 1），算出一个输出（0 或 1）。

```text
输入 a ─┐
        ├─→ [ 逻辑 ] ─→ 输出 y
输入 b ─┘
```

我们要做的，就是用几行文字把这个“逻辑”写清楚，工具再把它变成真正的红石。

完全不想写代码也可以：打开 Studio，点右上角「积木」，添加输入、输出和逻辑门，
连线后点「生成代码」，会自动得到一份可编译的 DSL。下面的语法仍然值得了解，
因为生成的代码就是这些内容。

## 2. 最小电路

```verilog
module my_logic (
  input  a,
  input  b,
  output y
) {
  assign y = a and b;
}
```

逐行读：

| 写法 | 意思 |
| --- | --- |
| `module my_logic (...)` | 定义一个叫 `my_logic` 的电路 |
| `input a` | 有一个输入叫 `a` |
| `output y` | 有一个输出叫 `y` |
| `assign y = a and b;` | 让 `y` 等于“a 与 b” |

`and` 就是“两个都开才开”，和红石里的**与门**一样。

## 3. 运算符：符号和白话都行

| 作用 | 白话 | 符号 | 什么时候为 1 |
| --- | --- | --- | --- |
| 与 | `a and b` | `a & b` | a、b 都为 1 |
| 或 | `a or b` | `a \| b` | a、b 有一个为 1 |
| 异或 | `a xor b` | `a ^ b` | a、b 不同 |
| 非 | `not a` | `~a` | a 为 0 |
| 相等 | `a == b` | 同左 | a、b 相同 |
| 二选一 | `c ? x : y` | 同左 | c 为 1 取 x，否则取 y |

白话写法和符号写法**完全等价**，可以混用。建议初学先用 `and` / `or` / `xor` /
`not`，读起来就是英文。

## 4. 多位信号

一位只能表示 0 或 1。要表示一个数，用位宽：

```verilog
module add1 (
  input  [3:0] a,   // 4 位，能表示 0..15
  input  [3:0] b,
  output [4:0] sum  // 4 位相加可能进位，所以是 5 位
) {
  assign sum = a + b;
}
```

`[3:0]` 表示“第 3 位到第 0 位”，共 4 位。取某一位写 `a[0]`，取一段写 `a[3:0]`。
下标不一定是常量：`a[i]` 会按 `i` 的值动态取出对应位，越界时读出 0。

### 4.1 数组：一排同宽的小格子

需要存好几个同样宽度的数（比如显存、寄存器堆）时，可以声明 unpacked 数组：

```verilog
reg [7:0] mem [0:15];   // 16 个 8 位格子，下标 0..15

always @(posedge clk) {
  if (we) mem[addr] <= data;   // 按下标写其中一个格子
}

assign q = mem[raddr];         // 按下标读
```

- 数组维度写在名字后面，目前只支持一维；元素总位宽上限 128 位；
- 数组不能整体赋值或整体读取，必须带下标，如 `mem[addr]`；元素内部还能继续
  取位或位段（如 `mem[addr][3]`、`mem[addr][6:2]`），读写都支持动态下标；
- 常量下标写错范围会报 `W3002`，动态下标越界时读出 0、写入不改变任何格子；
- 编译器会把动态读写展开成多路选择器（`Mux`），所以数组越大、综合出的门越多。

## 5. 两种写法：assign 和 always

### 5.1 assign：一行一个公式

适合简单逻辑，直接写“输出 = 表达式”。

```verilog
assign y = a and not b;
```

### 5.2 always @(*)：像写流程一样

适合有多个分支的逻辑。花括号 `{ }` 里是语句，每条以 `;` 结尾。

```verilog
reg y;

always @(*) {
  if (a) {
    y = 1'b1;
  } else {
    y = b;
  }
}
```

注意：

- `always @(*)` 表示“输入一变就重新算”；
- 在 `always` 里被赋值的信号要声明成 `reg`；
- 组合逻辑用 `=`。

`1'b1` 是“1 位二进制数 1”，`1'b0` 就是 0。

## 6. 真值表：不用想表达式

如果你只知道“什么输入要什么输出”，可以直接列真值表。Studio 的「学习」标签页
会自动帮你生成代码。手写的话用 `case`：

```verilog
module is_equal (
  input  a,
  input  b,
  output y
) {
  reg r;

  always @(*) {
    case ({a, b}) {
      2'b00: r = 1'b1;
      2'b11: r = 1'b1;
      default: r = 1'b0;
    }
  }

  assign y = r;
}
```

`{a, b}` 是把两位拼成一个两位信号，`2'b00` 表示“两位都是 0”。

## 7. 七段数码管示例

`examples/seven_seg.rf` 用 `case` 把 0–9 翻译成 7 段灯的亮灭：

```verilog
case (value) {
  4'd0: out = 7'b0111111;
  4'd1: out = 7'b0000110;
  // ...
  default: out = 7'b0000000;
}
```

`4'd0` 是“4 位十进制 0”，`7'b0111111` 是“7 位二进制”。每一段对应 a–g 一根线。

想把七段灯真正放进红石世界，可以先打开 `examples/seven_seg_kit.rf`：它把
`seg_in[6:0]` 直接接到 `seg[6:0]`，`redforge physical` 会自动把 7 盏灯摆成
a–g 数码管。先用拉杆逐段点亮，确认灯位和接线，再接译码器。

```powershell
redforge physical examples/seven_seg_kit.rf -o seven_seg_kit.schem
```

完整的 `seven_seg.rf` 译码器在 Studio 里可以直接预览数字，物理板子也能由默认
`auto` 布局布通（151 个门、687×4×146），并在官方 1.20.4 上 16/16 通过。因为
板子比 MCHPRS 的 512 格 plot 宽，全量回归会把它列为 `SKIP`；想动手玩实体灯，
仍建议先用套件例子。

## 8. 时序：记住上一个状态

组合电路只看当前输入。要让电路“记住”东西，需要时钟：

```verilog
module toggle (
  input  clk,
  input  rst,
  output q
) {
  reg r;

  always @(posedge clk) {
    if (rst) r <= 1'b0;
    else     r <= not r;
  }

  assign q = r;
}
```

- `posedge clk`：时钟从 0 变 1 的瞬间执行；
- `<=`：时序赋值（“下一拍更新”），组合逻辑仍用 `=`；
- `rst` 用来清零。

先记住模板即可，时序细节可以以后再深入。

## 9. 常见错误对照

| 报错/现象 | 原因 | 怎么改 |
| --- | --- | --- |
| `期望 ;` | 上一句没写分号 | 每条语句末尾加 `;` |
| `期望 }` | 花括号没配对 | 检查 `{` 和 `}` |
| 输出一直是 0 | 输出没被赋值 | 用 `assign` 或在 `always` 里赋值 |
| `reg` 报错 | 在 `always` 外用了 `reg` | 组合输出改用 `assign` |
| 位宽警告 | 赋值的位数对不上 | 用 `[n:0]` 写清宽度 |
| 时序设计不能组合求值 | 设计里有时钟/反馈 | 用「波形」标签页逐拍给激励 |

Studio 的「诊断」标签会给出错误码和行号，点一下就能跳到出错位置。

## 10. 把电路拆成多个文件

电路变大后，可以把模块拆到不同文件。子模块用 `cell` 调用：

```verilog
// half_adder.rf
module half_adder(input a, input b, output sum, output carry) {
  assign sum   = a ^ b;
  assign carry = a & b;
}
```

```verilog
// top.rf
module top(input a, input b, output sum, output carry) {
  cell half_adder h(.a(a), .b(b), .sum(sum), .carry(carry));
}
```

- `cell 模块名 实例名(.端口(信号), ...);`
- 同一个模块可以实例化多次，实例名不能重复；
- 子模块内部信号会自动加实例前缀，不会和父模块重名；
- 模块不能循环调用自己，否则报 `E4101`。

命令行传目录即可编译整个工程：

```powershell
redforge check  examples/multi --top ripple_add2
redforge report examples/multi --top ripple_add2
```

Studio 左侧「工程文件」会列出所有 `.rf`，可以同时打开多个标签；诊断会标出
`文件:行:列`，点击自动切换文件。完整例子见 `examples/multi/`。

## 11. 进阶写法：循环、函数与标准单元（v1.0）

### 11.1 编译期 `for` 循环

同样的连线要写很多遍时，用 `for` 让编译器展开：

```verilog
genvar i; // 也可以写 integer i
for (i = 0; i < 8; i = i + 1) {
  assign y[i] = a[i] ^ b[i];
}
```

`for` 在编译期展开，循环边界必须是常量，最多展开 4096 次；循环变量不能和已有
信号重名。

### 11.2 组合函数 `function`

把常用表达式包成函数，调用处会内联展开：

```verilog
function [3:0] add4(input [3:0] x, input [3:0] z) {
  add4 = x + z;
}
assign sum = add4(a, b);
```

函数只能写组合逻辑（用 `=`，不能写 `<=` 或时钟），不能递归；函数名就是返回值。

### 11.3 标准单元 `cell`

除了 `cell 模块名 实例名(...)`，还可以直接选内置标准单元（`rs_not`、`rs_buf`、
`rs_and2`、`rs_or2`、`rs_xor2`、`rs_nand2`、`rs_nor2`、`rs_mux2`、`rs_dff`）：

```verilog
cell rs_nand2 u(.a(a), .b(b), .y(y));
```

### 11.4 模块属性 `@redstone`

在 `module` 前加一行，控制物理构建的偏好：

```verilog
@redstone(style = "compact", output = "lamp", layout = "auto")
module my_logic(input a, input b, output y) {
  assign y = a and b;
}
```

属性值写错会给出 `W3010` / `W3011` 警告并被忽略，不影响编译。

### 11.5 点阵屏与内置字库（P3）

Studio 顶部「点阵屏」、命令行或 MCP 可以直接生成 4×4 / 8×8 / 16×16 单色点阵屏。
8×8 / 16×16 可以附带一段文字（`--text "HI"`），用内置 64 字符 8×8 字库
`RF8x8-64`（ASCII `0x20..=0x5F`，小写自动转大写，最多 32 字符）生成逐页字形
验收用例；4×4 屏太小，不支持字库。

## 12. 从代码到红石

1. 在 Studio 里编译，确认「诊断」为空；
2. 点「I/O」，填输入、点“求值”，确认输出符合预期；
3. 点「物理构建」，得到真实 `.schem`，文件在 `redforge-out/`；顶部「布局」可选
   自动 / 分层 / 线性，默认自动会依次尝试；
4. 如果构建失败，「诊断」页会显示失败的网络和坐标，展开能看到每种布局的尝试；
   换一种布局再点「重跑」即可；
5. 在「I/O → 物理端口」里看每个拉杆和红石灯的坐标，进游戏接线。

命令行也可以：

```powershell
redforge physical examples/xor1.rf -o xor1.schem
```

## 13. 让 AI 一起写（MCP）

RedForge 自带一个 MCP Server。配好之后，AI 客户端可以直接调用编译器，而不是
“猜”代码能不能过：

```powershell
redforge mcp --dir .
```

在客户端的 MCP 配置里把它加成 `redforge`，AI 就能用 `redforge_check` 读诊断、
用 `redforge_eval` / `redforge_wave` 验证、用 `redforge_physical` 导出。
完整配置和工具列表见 [MCP 使用指南](mcp.md)。

## 14. 小练习

1. 把第 2 节的 `and` 改成 `or`，观察输出变化。
2. 用真值表生成器做一个“三输入多数表决”电路（三个里至少两个为 1 才输出 1）。
3. 改 `examples/seven_seg.rf`，让数字 6 多亮一段，看看预览哪里变了。

做完这三个，你已经能读写大部分组合逻辑了。
