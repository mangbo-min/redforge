# ADR-0011：v1.0 DSL 前端（编译期 `for`、组合函数、标准单元实例、`@redstone` 选项）

- 状态：已采纳（v1.0 阶段 0–1）
- 日期：2026-12-26
- 决策者：RedForge 项目组
- 依赖：ADR-0001（DSL 子集）、ADR-0002（单元库）、ADR-0003（布局）、ADR-0004（导出）、ADR-0005（物理布线）、ADR-0006（时序与仿真）、ADR-0010（点阵屏）

> English summary: v1.0 adds four front-end features without changing any
> accepted artifact. Compile-time `for` loops must have constant init/cond/step
> expressions, a 32-bit integer loop variable, at most 4096 iterations per loop
> and a non-constant-identifier scope boundary; module-level loop bodies get
> iteration-suffixed wire/cell names. Combinational `function`s are inlined with
> isolated local environments, cannot recurse or use nonblocking assignments,
> and return through the function name. `cell <rs_*>` instantiates one of the
> nine embedded standard cells with strict 1-bit port checks; explicit cells
> override style-based auto selection. `@redstone(style="compact|readable",
> output="columns|seven_seg", layout="auto|layered|linear")` supplies defaults
> for mapping/physical output/layout; explicit CLI/Studio/MCP arguments win
> over module attributes, which win over automatic defaults. Unknown keys or
> invalid values warn (`W3010` / `W3011`) and are ignored. Baseline artifacts
> are frozen by `scripts/check_baseline.ps1`.

## 背景

阶段 0 冻结了 4×4 / 8×8 / 16×16 点阵屏的九份已验收产物（`.schem` / `.json` /
`.litematic`）。阶段 1 的目标是补齐日常写电路最需要的四类 DSL 能力，同时保证
既有示例和已验收板卡的产物逐字节不变。所有新逻辑只改变“新源码如何解释”，
不改变既有源码的映射选择与布线结果。

## 关键约束

- **既有产物冻结。** `scripts/check_baseline.ps1` 以完整 SHA-256 核对九份基线；
  任何质量门禁或发布流程都必须先通过它。
- **不越出既有边界。** 除法/取模（`E5001`）、动态移位（`E5002`）、超 16 位乘法
  （`E5003`）、32×32 及以上点阵屏、灰度/彩色、通用显存编译器仍不在范围内。
- **纯前端扩展。** 新语法在 `unroll` → `flatten` → `elaborate` 阶段降级为现有
  IR 门运算与 `Cell` 映射；物理后端只新增输出夹具/布局策略的默认值入口。
- **诊断可行动。** 新错误码给出具体原因，未知属性键/值只告警不静默吞掉。

## 决策

### 1. 编译期 `for` 展开

展开发生在模块内联之前（`unroll::unroll_modules`），覆盖三类位置：

1. 模块级 generate 式循环（循环体可包含 `wire`/`reg`、`assign`、`always`、`cell`、
   嵌套 `for` 与循环变量声明）；
2. `always` 过程块内的 `for`；
3. 组合函数体内的 `for`。

规则：

- 循环头统一为 `for (i = init; cond; i = step)`，允许 SystemVerilog 风格的
  `for (integer i = 0; ...)` / `genvar i` 前缀；
- 初值、条件与步进必须是编译期常量表达式：只接受字面量、当前/外层循环变量名、
  一元与二元算术/位/比较/逻辑运算与三元表达式；出现信号标识符报 `E2014`，
  步进没有改变循环变量报 `E2015`；
- 初始化与步进必须更新同一个变量，否则报 `E2011`；循环变量与端口/模块级声明
  重名报 `E2012`；
- 单次 `for` 展开上限为 4096 次（`MAX_UNROLL_ITERATIONS`），超出报 `E2013`；
- 循环变量在替换时作为 32 位 `Int` 字面量内联，`for` 结束后不保留为硬件信号；
- 模块级循环体内声明的 `wire` 与 `cell` 实例名按 `__{var}_{value}` 加后缀避免
  重名；过程块内的局部 `integer` 声明在展开后被丢弃；函数体内的局部声明保留；
- 展开后若仍有 `for`/循环变量残留（非法嵌套等）报 `E2016`。

### 2. 组合函数

- 语法：`function [hi:lo] name(input [hi:lo] p, ...) { <stmt>* }`，函数必须定义在
  模块内、只允许组合体（`assign` 风格阻塞赋值、`if`/`case`/`for` 与局部声明）；
- 调用 `name(arg, ...)` 在调用方环境对实参求值、按参数位宽裁剪，然后在隔离的
  局部环境中内联函数体；函数名本身作为返回变量（初始为 0，位宽为返回位宽）；
- 函数体内局部变量声明收集到函数私有作用域，重名报 `E3013`；参数个数不匹配报
  `E3012`；未知函数报 `E3010`；递归/互相递归通过调用栈检测并报 `E3011`；
- 函数体禁止非阻塞赋值 `<=`（`E3014`）与对模块信号的隐式写入；过程块内的
  局部声明仅允许出现在 `function` 中，否则报 `E3006`；
- 模块内联时函数名、参数与局部变量统一加实例前缀，避免多个实例冲突。

### 3. 标准单元实例化

- 语法：`cell <单元 ID> <实例名>(.端口(表达式), ...);`，单元 ID 来自内置 9 单元
  库：`rs_not`、`rs_buf`、`rs_and2`、`rs_or2`、`rs_xor2`、`rs_nand2`、`rs_nor2`、
  `rs_mux2`、`rs_dff`；
- 所有输入端口必须连接且只连接一次、每个端口表达式必须为 1 位（否则 `E3021` /
  `E3022` / `E3023`）；输出端口必须连接一次；`rs_dff` 的 `rst` 为可选高有效
  异步复位，未连接即无复位；
- 实例名与端口/线网/其它实例重名报 `E3001`；未知单元 ID 报 `E4100`，不会静默
  降级为自动选单元；
- 每个实例在 IR 中留下 `Gate.cell = Some(单元 ID)`，位级展开透传到 `BitGate.cell`；
  映射阶段按 ID 查找单元库并校验 `CellKind`，缺失或类型不符报 `E5110` / `E5111`；
  不带显式单元的门继续按 `@redstone(style=...)` 或库默认 `pick` 自动选择。

### 4. `@redstone(...)` 模块属性与优先级

- 支持三个键：
  - `style = "compact" | "readable"`：技术映射选择单元风格（由
    `Library::pick_style` 执行，缺省回退到 `pick`）；
  - `output = "columns" | "seven_seg"`：物理后端输出夹具（列式拉杆/灯位或七段
    数码管套件）；
  - `layout = "auto" | "layered" | "linear"`：物理后端默认布局策略；
- 解析结果写入 `Netlist.options: RedstoneOptions`；未知键报 `W3011`，非法值报
  `W3010` 并忽略，不影响编译；
- 优先级统一为：**显式 CLI / Studio / MCP 参数 > 模块 `@redstone(...)` 属性 >
  自动默认（`Auto` 布局与 `detect_output_style` 自动识别）**。CLI 的 `--layout`、
  Studio 请求字段、MCP 参数、示例的 `RF_LAYOUT` 都只覆盖 layout；`output` 与
  `style` 由模块属性提供默认值。物理入口统一走
  `build_report_with_options(design, strategy, net.options.output)`。

### 5. 基线核对

- `scripts/check_baseline.ps1` 嵌入九份点阵屏产物的完整 SHA-256，默认核对
  同级 `..\redstone-harness`，可传 `-HarnessRoot`；任何不一致返回非零退出码。
- 等价的短前缀记录在 `docs/technical-report-p3.md` §4.4。

## 后果

- 新增 `crates/core/src/unroll.rs`、`crates/core/src/options.rs` 与
  `scripts/check_baseline.ps1`；`ast`/`lexer`/`parser`/`flatten`/`elaborate`/
  `ir`/`bitblast`/`map`/`build`/`sim` 与 CLI/Studio/MCP/示例同步接入；
- 新错误码：`E2011`–`E2016`、`E3010`–`E3014`、`E4100`、`E5110`、`E5111`；
  新警告：`W3010`（非法属性值）、`W3011`（未知属性键）；
- 既有示例（含 counter1、reset_rails、full_adder 等）在本阶段不改变物理产物；
  点阵屏九份基线由脚本冻结；
- 阶段 2 复用 `examples/reset_rails.rf` 与 `examples/counter2.rf` 复现布线边界，
  修复常量源并为时序网表启用协商兜底，结论见
  [ADR-0012](0012-routing-boundary-fixes.md)；阶段 3 改造 harness 全量回归，
  阶段 4 更新 LSP/Studio/MCP/文档，阶段 5 发布 v1.0.0。
