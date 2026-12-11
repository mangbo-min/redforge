# M5-b 技术报告：多文件工程、模块实例化、可视化积木与逐拍波形

- 版本：开发中（M5-b）
- 日期：2026-12-09
- 相关：[M5-a 技术报告](technical-report-m5a.md)、[ADR-0007](adr/0007-local-web-studio.md)

## 1. 目标

M5-a 的 Studio 只能编辑一个文件，编译器也只接受一个顶层模块。真实电路一旦变大，
就必须拆文件、分模块、复用子电路；完全不会写代码的人还需要更直观的入口；
时序电路还需要逐拍激励。M5-b 的这一部分解决五件事：

1. **多文件工程**：一个工程由多个 `.rf` 组成，可以传目录或文件列表；
2. **模块实例化**：`cell` 可以调用另一个文件里的模块，支持递归与多实例；
3. **文件级诊断**：报错能定位到具体文件和文件内行号，而不是合并后的行号；
4. **可视化积木**：在画布上拼逻辑门并生成可编译的 DSL，降低入门门槛；
5. **逐拍波形**：给输入逐拍激励、自动翻转时钟，直接看时序输出；
6. **失败定位与重跑**：物理构建失败时给出结构化定位，并允许切换布局策略重试。

不引入外部 Verilog 工具链，仍然使用自研 DSL 与编译器。

## 2. 多文件工程

### 2.1 拼接 + 行号映射

编译器内部只接受一个源码字符串。`crates/core/src/project.rs` 把工程文件按顺序拼接：

```text
a.rf ─┐
b.rf ─┼─► 合并源码 ─► 词法/语法 ─► 语义 ─► 网表
c.rf ─┘        │
               └─ FileMap: 合并行号 → (文件, 文件内行号)
```

`FileMap` 只记录每个文件的 `first_line..=last_line`，诊断时用
`locate(line)` 反查。这样 AST 节点不需要额外携带文件号，词法、语法、语义、位级
展开和布局阶段的诊断都能复用同一套映射。

拼接规则：

- 文件之间只补一个换行，不插入空行；
- 文件末尾的换行保留，文件内行号与编辑器一致；
- 空文件占一行，避免下一个文件的行号重叠。

### 2.2 API

```rust
pub struct ProjectFile { pub name: String, pub source: String }
pub struct FileMap { /* ... */ }
pub fn join(files: &[ProjectFile]) -> (String, FileMap);
pub fn compile(files, top) -> (Vec<Module>, Netlist, DiagBag, FileMap);
pub fn synthesize(files, top) -> (..., BitDesign, MappedDesign, ..., FileMap);
pub fn synthesize_layout(files, top) -> (..., MappedDesign, Layout, ..., FileMap);
```

CLI 与 Studio 都调用同一套 `project` API，避免两条编译路径行为不一致。

## 3. 模块实例化

### 3.1 为什么在 AST 层展开

`cell` 在 M1 里被保留给标准单元。现在同一个关键字也用于模块实例。实现选择在
**语义分析之前**把子模块内联进父模块（`crates/core/src/flatten.rs`），而不是在网表
层拼接。原因：

- 位宽推断、常量折叠、DFF 识别都在语义阶段完成，展开后它们自然工作；
- 位级展开、NAND 降级、布局布线完全不需要知道模块层次；
- 诊断仍然指向原始源码行，不需要为内联代码伪造行号。

### 3.2 展开规则

对每个模块实例 `cell child u(.a(expr), .y(lhs));`：

1. 为 `child` 的每个端口生成实例私有 wire：`u__a`、`u__y`，宽度取端口宽度；
2. 输入端口在实例开头生成 `assign u__a = expr;`；
3. 输出端口在实例结尾生成 `assign lhs = u__y;`；
4. 子模块内部信号与语句统一加 `u__` 前缀；
5. 子模块里如果还有模块实例，递归展开；
6. 用模块名调用栈检测循环，报 `E4101`。

展开后的模块仍然是一个普通 `Module`，后续流程不变。

### 3.3 诊断码

| 码 | 含义 |
| --- | --- |
| `E4101` | 模块实例化循环 |
| `E4103` | 输入/输出端口未连接 |
| `E4104` | 连接到子模块不存在的端口 |
| `E4105` | 敏感列表信号只能连接到标识符 |

## 4. CLI

`redforge` 的位置参数现在接受多个文件或目录：

```powershell
redforge check  examples/multi --top ripple_add2
redforge report examples/multi --top ripple_add2
redforge physical examples/multi --top ripple_add2 -o ripple_add2.schem
redforge check  a.rf b.rf c.rf --top top
```

- 目录会递归收集 `.rf`，跳过 `target`、`redforge-out`、`node_modules` 和隐藏目录；
- 不传 `--top` 时沿用第一个模块；
- 诊断格式为 `文件:行:列: error[码] 消息`；
- 单文件工程的默认输出文件名仍与输入同名，多文件工程用顶层模块名。

## 5. Studio

### 5.1 新 API

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/project` | 列出工程内所有 `.rf` 及内容 |
| POST | `/api/compile` | 接受 `files: [{name, source}]`，兼容旧的 `source` |
| POST | `/api/eval` | 同上，诊断带 `file` 与文件内行号 |
| POST | `/api/physical` | 同上 |
| POST | `/api/save` | 接受 `path`（工程内相对路径）或旧的 `name` |

`/api/save` 会拒绝 `..`、绝对路径、盘符和不是 `.rf` 的扩展名，避免路径穿越。

### 5.2 前端

- 左侧新增「工程文件」树，显示所有 `.rf` 和未保存标记；
- 中间改为多标签编辑器，标签可关闭，关闭前提示未保存修改；
- 诊断显示 `文件:行:列`，点击会切换到对应文件再跳转；
- 「另存为」可以写工程内任意相对路径；
- 统计面板显示文件数、模块表与每个模块所在文件；
- 顶层模块输入框提供模块名补全；
- 刷新工程与离开页面前会提示未保存修改。

### 5.3 可视化积木

「积木」按钮打开一个全屏画布：

- 左侧调色板：输入、输出、AND、OR、XOR、NOT；
- 积木可拖动标题移动，删除按钮移除，双击输入/输出积木改名；
- 连线方式是“先点输出口，再点输入口”，同一个输出可以扇出到多个输入；
- 连线用 SVG 贝塞尔曲线绘制，端口位置按画布坐标实时计算；
- 积木布局与连接写入 `localStorage`，刷新页面后仍在；
- 「生成代码」会做拓扑排序、检测环、检查未连接输入，然后生成：

```verilog
// 由 Studio 积木编辑器生成
module blocks_top (
  input  in1,
  input  in2,
  output out1,
  output out2
) {
  wire g1;
  wire g2;

  assign g1 = (in1 ^ in2);
  assign g2 = (in1 & in2);
  assign out1 = g1;
  assign out2 = g2;
}
```

生成结果会作为新的 `examples/blocks_top.rf`（重名时自动加 `_2`、`_3`）打开并立即
编译。这样积木不是另一套运行时，而是“代码生成器 + 现有编译器”，生成的电路仍然
可以物理构建、导出 `.schem`、交给 harness 验收。

### 5.4 逐拍波形

波形面板走的是语义网表级的**功能仿真**（`crates/core/src/sim.rs`），不是物理 NAND
逐 tick 仿真：

- `Simulator` 直接解释 `Value` / `Gate`，`Op::Dff` 保存寄存器状态；
- 前端每个输入一行，用逗号分隔每拍的值，支持十进制、`0b`、`0x`；
- 数组短于拍数时沿用最后一个值；
- `clk` / `clock` 端口自动翻转，每拍完成一次 0 → 1 上升沿；
- 复位优先于 D，低有效复位按 `active_low` 判断；
- 后端 `/api/wave` 返回每拍的输入/输出，前端用 Canvas 画方波和多比特阶梯线。

密码锁的验收激励：

```text
rst_n: 0,1,1,1,1,1,1,1
key:   0,3,7,0,3,7,0,0
```

输出 `unlock` 为 `0,0,1,1,0,1,1,1`：复位清零 → 输入 3 进入状态 1 → 输入 7
进入状态 2 开锁 → 再输入 3 回到状态 1 关锁。

仿真器不模拟红石延迟、信号强度和更新顺序；这些仍由物理后端与 harness 负责。
它回答的是“逻辑对不对”，不是“红石能不能跑”。

### 5.5 失败定位与重跑

物理后端原本只返回一个字符串错误。M5-b 把它拆成结构化报告
（`physical::build::BuildFailure`）：

- `BuildError::kind()` 提供稳定分类：`route_failed`、`sequential_unsupported`、
  `bad_arity`、`display_needs_seven_outputs`、`too_large`；
- 每次布局尝试都记录 `BuildAttempt`（布局族、每行门数、间距、错误），
  Studio 可以展开看到全部尝试；
- 布线失败额外带 `net`、`from`、`to`，门错误带 `gate` / `op` / 期望与实际输入；
- `LayoutStrategy` 支持 `auto` / `layered` / `linear`，Studio 顶部下拉切换后
  「重跑」会用当前策略重新构建；
- 成功时统计里也记录本次实际采用的策略。

重跑本身是确定性的：同样的源码和策略会得到同样结果。它的价值在于**换策略**、
**改代码后立刻重试**，以及不用重新点开工程。真正要换布线算法时，仍应改
`BuildConfig` 列表并补齐 harness 用例。

### 5.6 大组合设计的尝试顺序

`auto` 早期按固定顺序尝试：先单行线性，再分层/折叠。对小设计没问题，但组合
门数一多（例如 155 门级七段译码器），单行线性板宽会到 2400 格以上，A* 在巨大
空板上要跑好几分钟才失败，然后才轮到本来更合适的折叠布局。

M5-b 末尾调整了 `auto` 的顺序：组合门数超过 48 时，先过滤掉估算宽度超过 512 格
的配置（单行 151 门约 2400 格宽），再按 `estimated_area` 把剩余配置从小到大排序，
优先跑估算板面最小的折叠配置（线性折行或按层折叠）。显式指定 `layered` /
`linear` 时只做过宽过滤，保持原顺序，便于复现和对比。估算只用于排序和过滤，
真实尺寸仍由方块数和布线结果决定。

这不会改变布线的搜索结果，只是减少“先在大空板上白跑一遍”的时间。完整 155 门
七段译码器在分层布局下仍会在 620 秒内试完 4 种配置后布线失败（`Gate(0)` 等网络
无路可走），见 §7；现在 `auto` 不会再先花几分钟去试 2400 格宽的单行板。

release 构建的实测（2026-12）：

| 设计 | 门数 | 策略 | 结果 |
| --- | --- | --- | --- |
| `examples/seven_seg.rf` | 151 NAND | `auto` | 403.5 s，6 种配置全部失败 |
| 4 位加法器 | 39 NAND | `layered` | 153.9 s，4 种配置全部失败 |
| 8 位加法器 | 91 NAND | `layered` | 10 分钟后仍未完成，手动终止 |

失败点集中在端口附近：例如七段译码器的 `Gate(83)` 从 `(37,112)` 到 `(49,101)`
无路可走，4 位加法器的 `Input(0)` 从 `(2,2)` 到 `(9,6)` 无路可走。调试后确认
不是 A* 实现错误，而是**端口通道被先布的网络封死**：每个门输入的西侧只有一格
预置接入红石线，北/南两格被 `blocked` 占住，剩下的一圈通道一旦被先前网络的
红石线或桥面占用，端口就再也接不进去。24 次“换网络顺序”没有一次同时避开所有
端口。

结论：折叠布局解决了“板子太宽、A* 在空板上白跑”的问题，但没有解决端口
拥塞。下一步应优先让路由器**为每个端口保留接近通道**（或做 rip-up & reroute），
而不是继续加宽板面或增加尝试次数。

## 6. 验收

新增测试：

| 位置 | 覆盖 |
| --- | --- |
| `project::tests` | 拼接行号、缺尾换行、跨文件模块、诊断映射、空工程 |
| `flatten::tests` | 基本内联、多实例不冲突、循环、缺端口、未知端口、依赖表 |
| `sim::tests` | 组合求值、DFF 捕获/保持、异步复位优先、激励沿用 |
| `studio::tests` | 多文件编译、诊断文件归属、嵌套路径保存、路径穿越拒绝、工程文件列表、波形接口、构建失败结构化 |

`examples/multi/` 是三层 2 位行波进位加法器：

```text
half_adder.rf  →  half_adder
full_adder.rf  →  full_adder（两个 half_adder 实例）
top.rf         →  ripple_add2（两个 full_adder 实例）
```

运行：

```powershell
cargo run -p redforge-cli -- check examples/multi --top ripple_add2
```

## 7. 边界与后续

- 模块实例目前只支持具名端口连接 `.port(expr)`，暂不支持按位置连接；
- 标准单元 `cell`（如 `nand2`）仍未接入单元库，当前 `cell` 优先按模块名解析；
- 参数化模块、`generate`、`for` 循环尚未实现；
- 失败定位覆盖物理构建阶段；MCHPRS / 原版 harness 的失败重跑仍由
  `redstone-harness` 的 Node 脚本负责，尚未接进 Studio；
- 完整 0–9 七段译码器、4/8 位加法器的物理构建仍受 A* 布线规模限制；实测失败
  点集中在门输入端口附近，端口接近通道被先布网络封死后整条网络无路可走。
  下一步应优先做端口通道保留或 rip-up & reroute，而不是继续加宽板面。
