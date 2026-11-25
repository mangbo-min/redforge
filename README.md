# RedForge（红石工坊）

红石专用 DSL 的一站式开发工具。目标是把逻辑代码直接编译为可在 Minecraft 中使用的红石电路结构。

> 当前状态：**M2-c 布局与布线（完成）**。已完成词法、语法、语义检查、网表 IR、
> 位级展开、标准单元库、技术映射，以及层次化布局与三维网格布线；导出与仿真尚未开始。

## 目录结构

```
redforge/
├── crates/
│   ├── core/           DSL 前端 + 技术映射
│   │   ├── src/lexer.rs
│   │   ├── src/parser.rs
│   │   ├── src/ast.rs
│   │   ├── src/elaborate.rs
│   │   ├── src/ir.rs
│   │   ├── src/bitblast.rs   字级 → 位级展开
│   │   ├── src/cells.rs      标准单元库模型与加载
│   │   ├── src/map.rs        位级门 → 标准单元
│   │   ├── src/layout.rs     层次化布局、三维网格布线
│   │   └── cells/standard.json  内置 MVP 单元库
│   └── cli/            命令行入口 `redforge`
├── examples/           可运行的 DSL 示例
│   ├── adder8.rf       8 位行波进位加法器（组合）
│   ├── seven_seg.rf    七段数码管译码（组合 always + case）
│   └── password_lock.rf 序列密码锁（时序 + 异步复位）
└── docs/adr/           架构决策记录
```

## 快速开始

```powershell
cargo test --workspace

cargo run -p redforge-cli -- check  examples/adder8.rf
cargo run -p redforge-cli -- report examples/adder8.rf
cargo run -p redforge-cli -- map    examples/adder8.rf
cargo run -p redforge-cli -- layout examples/adder8.rf
cargo run -p redforge-cli -- ast    examples/adder8.rf
```

`report` 输出字级端口、门数、触发器数量、组合深度与门类型分布；
`map` 继续做位级展开与技术映射，输出单元实例数、总面积、估算延迟与单元分布；
`layout` 在映射之后做布局布线，输出结构尺寸、布线层数、中继器数量、布线长度与延迟。

内置单元库（`crates/core/cells/standard.json`）包含 9 个 MVP 单元：
`not` / `buf` / `and2` / `or2` / `xor2` / `nand2` / `nor2` / `mux2` / `dff`。

## DSL 当前支持范围

| 能力 | 状态 |
| --- | --- |
| `module` / `input` / `output`（含位宽） | ✅ |
| `wire` / `reg` 声明与初始化 | ✅ |
| `assign` 连续赋值 | ✅ |
| `always @(*)`、`if/else`、`case` | ✅ |
| `always @(posedge clk [or negedge rst_n])` → DFF | ✅ |
| 位选 `a[3]`、`a[7:0]`、拼接 `{a,b}` | ✅ |
| 位宽推断、常量折叠、截断告警 | ✅ |
| `@redstone(...)` 属性解析 | ✅（尚未参与布局） |
| 位级展开（加法 / 比较 / 移位 / ≤16 位乘法） | ✅ |
| 标准单元库加载（JSON）与技术映射 | ✅ |
| 层次化布局 + 三维网格布线（独占层 + 层压缩） | ✅ |
| `cell` 标准单元实例化 | ⏳ 后续（映射已支持内部生成） |
| `for` 循环 / 函数调用 | ⏳ 后续 |
| 多模块层次化实例化 | ⏳ 后续 |

## 报错码

沿用方案书 6.8 节：`E1xxx` 词法、`E2xxx` 语法、`E3xxx` 语义、`E4xxx` 综合、`Wxxxx` 警告。
M2 新增：`E5001` 除法/取模未实现、`E5002` 移位量非常量、`E5003` 乘法超位宽、`E5100` 单元库缺少对应类型。
M2-c 新增：`E5004` 布线冲突或引脚未被网络覆盖、`E5005` 找不到可用布线路径、
`E5101` 占位重叠、`E5102` 引脚落在占位内、`E5103` 网络缺少驱动。

## 质量门禁

CI 执行：`cargo fmt --check` → `cargo clippy -D warnings` → `cargo test`。

## 路线图

- [x] M1-a 词法 / 语法 / AST
- [x] M1-b 语义检查 / 位宽推断 / 常量折叠
- [x] M1-c 网表 IR 与统计报告
- [ ] M1-d LSP 语言服务（补全、跳转、实时诊断）
- [x] M2-a 标准单元库（JSON + 内置 9 单元）
- [x] M2-b 位级展开与技术映射
- [x] M2-c 模板化布局与规则布线
- [ ] M3 `.litematic` / `.schem` 导出
- [ ] M4 事件驱动仿真与波形

## 设计文档

完整方案书见桌面 `红石专用代码编辑器开发方案书_v1.0.docx`。
