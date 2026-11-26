# RedForge（红石工坊）

红石专用 DSL 的一站式开发工具。目标是把逻辑代码直接编译为可在 Minecraft 中使用的红石电路结构。

> 当前状态：**M3-a 结构导出（完成）**。已完成词法、语法、语义检查、网表 IR、
> 位级展开、标准单元库、技术映射、层次化布局与三维网格布线，以及 `.litematic` /
> `.schem` 结构导出。当前导出是**结构可视化**（单元为彩色占位方块），
> 真实红石单元与合法换层留待 M3-b。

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
│   │   ├── src/nbt.rs        自研 NBT 读写
│   │   ├── src/export.rs     `.litematic` / `.schem` 导出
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
cargo run -p redforge-cli -- export examples/adder8.rf -o adder8.litematic
cargo run -p redforge-cli -- export examples/adder8.rf -o adder8.schem
cargo run -p redforge-cli -- ast    examples/adder8.rf
```

`report` 输出字级端口、门数、触发器数量、组合深度与门类型分布；
`map` 继续做位级展开与技术映射，输出单元实例数、总面积、估算延迟与单元分布；
`layout` 在映射之后做布局布线，输出结构尺寸、布线层数、中继器数量、布线长度与延迟；
`export` 再把布局写成结构文件：`-o` 扩展名为 `.schem` 时输出 Sponge Schematic v3，
否则输出 Litematica `.litematic`（省略 `-o` 时生成同名 `.litematic`）。

内置单元库（`crates/core/cells/standard.json`）包含 9 个 MVP 单元：
`not` / `buf` / `and2` / `or2` / `xor2` / `nand2` / `nor2` / `mux2` / `dff`。

## 导出说明

`export` 当前输出的是**结构可视化**文件，不是可运行的红石电路：

| 对象 | 方块 |
| --- | --- |
| 输入 / 输出端口 | 黄绿色 / 绿色混凝土 |
| 常量 1 / 0 | 红石块 / 黑色混凝土 |
| 标准单元 | 一种单元一种颜色的混凝土 |
| 线网 | 按布线层着色的染色玻璃（16 色循环） |
| 中继器 | 中继器方块，仅标记位置 |
| 基板 | 平滑石头（y=0 整层） |

两种格式共用同一体素网格与坐标映射，写出的文件可用 Litematica、WorldEdit 等工具
直接加载查看。格式细节（NBT 自研、坐标变换、位宽、调色板）见
`docs/adr/0004-export.md`。导出的 `.litematic` 已用 litemapy、`.schem` 已用 nbtlib
独立回读校验，方块计数一致。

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
| `.litematic` / `.schem` 结构导出 | ✅（结构示意，M3-b 换真实红石单元） |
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
- [x] M3-a `.litematic` / `.schem` 结构可视化导出
- [ ] M3-b 真实红石单元模板与合法换层规则
- [ ] M4 事件驱动仿真与波形

## 设计文档

完整方案书见桌面 `红石专用代码编辑器开发方案书_v1.0.docx`。
