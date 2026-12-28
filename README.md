# RedForge（红石工坊）

[![CI](https://github.com/mangbo-min/redforge/actions/workflows/ci.yml/badge.svg)](https://github.com/mangbo-min/redforge/actions/workflows/ci.yml)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-red.svg)](LICENSE)

红石专用 DSL 的一站式开发工具。目标是把逻辑代码直接编译为可在 Minecraft 中使用的红石电路结构。

> 当前状态：**v1.0.0 已发布**（M1–M6、P3 点阵屏与 v1.0 阶段 0–5 全部完成）。
> 在 M5 工作台、多文件工程、可视化积木、逐拍波形与 M6 MCP Server 的基础上，
> v1.0 补齐了编译期 `for`、组合函数、`cell rs_*` 标准单元、`@redstone` 模块属性、
> 64 字符 `RF8x8-64` 字库、常量源夹具与时序网表协商式布线兜底，并同步 LSP/Studio/
> MCP/文档与 harness 全量回归。发布说明见 [v1.0.0](docs/announcement-v1.0.0.md)。
>
> 真实红石验收仍以官方 1.20.4 为准：`register1`（异步复位寄存器）**3/3**、
> `counter1`（同步复位翻转计数器）**2/2**、`dff_simple`（无复位 DFF）**2/2**；
> `reset_rails` 诊断板 MCHPRS 8/8；实体七段套件 **18/18**；46 门译码器
> **16/16**；151 门七段译码器 **16/16**（687×4×146、3.9 万方块，见 §7.1）；
> 3 位加法器 **64/64**、4 位加法器 **256/256**；8 位加法器 **64/64**
> （177×4×211、35 983 方块，默认 `auto` 的协商式布线兜底，见 §7.2）。
> P3 4×4 / 8×8 / 16×16 单色点阵屏（独立帧缓冲 + 扫描显示控制器）在 MCHPRS 与官方
> 1.20.4 均 **2/2** 通过：4×4 为 143×4×167、10 781 方块、200 tick/步；
> 8×8 为 271×4×341、34 617 方块、104 条网络、400 tick/步；16×16 采用低延迟
> 分半布局与显示消隐链，334×4×405、71 624 方块、166 条网络、400 tick/步
> （详见 [P3 技术报告](docs/technical-report-p3.md)）。
>
> v1.0 阶段 2 修复了 M4 遗留的两条布线边界：常量网络改用独立源夹具（不再与
> `Input(0)` 共用 `(2,2)` 源格），时序网表在正常布局/拆线重布全部失败后进入协商式
> 布线兜底。`async_toggle_cells`、`counter2_async` 与 `password_lock` 现已布通并
> 通过 `verify()`（见 [ADR-0012](docs/adr/0012-routing-boundary-fixes.md)）。
> 协商兜底仍受 80 000 格面积与 150 轮上限约束，复杂时序板单次数十秒。
> MCP 只提供工具和结构化诊断，模型能力由客户端提供。

## 目录结构

```
redforge/
├── crates/
│   ├── core/           DSL 前端 + 技术映射 + 物理布线
│   │   ├── src/lexer.rs
│   │   ├── src/parser.rs
│   │   ├── src/ast.rs
│   │   ├── src/elaborate.rs
│   │   ├── src/ir.rs
│   │   ├── src/bitblast.rs        字级 → 位级展开
│   │   ├── src/cells.rs           标准单元库模型与加载
│   │   ├── src/map.rs             位级门 → 标准单元
│   │   ├── src/layout.rs          层次化布局、三维网格布线（结构可视化）
│   │   ├── src/physical.rs        真实红石物理网格、方块规则、verify()
│   │   ├── src/physical/cells.rs  可复用真实红石单元模板
│   │   ├── src/physical/route.rs  A* 布线、桥/阶梯、中继器插入
│   │   ├── src/physical/adder.rs  9 门全加器验收电路
│   │   ├── src/physical/build.rs  DSL → NAND → 自动布局布线（含 DFF 降级）
│   │   ├── src/physical/sim.rs    逐 tick 网表仿真
│   │   ├── src/project.rs         多文件拼接与行号映射
│   │   ├── src/flatten.rs         模块实例递归展开
│   │   ├── src/sim.rs             功能级逐拍仿真 / 波形
│   │   ├── src/nbt.rs             自研 NBT 读写
│   │   └── src/export.rs          `.litematic` / `.schem` 导出
│   └── cli/            命令行入口 `redforge`（含 `physical`、`gui` 与 `mcp`）
│       ├── src/studio.rs  本地图形工作台 HTTP 服务
│       ├── src/engine.rs  Studio 与 MCP 共用的分析引擎
│       ├── src/mcp.rs     MCP Server（stdio JSON-RPC）
│       ├── src/lsp.rs     LSP Server（stdio，诊断/补全/跳转/重命名/格式化）
│       └── assets/        内嵌的编辑器页面（HTML/CSS/JS，无外部 CDN）
├── examples/           可运行的 DSL 示例
│   ├── adder4.rf       4 位行波进位加法器（大设计布线基线，可物理布通）
│   ├── adder8.rf       8 位行波进位加法器（组合）
│   ├── xor1.rf         2 输入异或（自动生成红石）
│   ├── parity3.rf      3 位奇偶校验（自动生成红石）
│   ├── full_adder.rf   1 位全加器（自动生成红石）
│   ├── seven_seg.rf    七段数码管译码（组合 always + case）
│   ├── seven_seg_kit.rf 实体七段套件（7 段输入直连 7 盏灯）
│   ├── majority3.rf    三输入多数表决（白话运算符 and/or）
│   ├── mux1.rf         二选一（三目运算符 ? :）
│   ├── register1.rf    1 位寄存器（时序 + 异步复位）
│   ├── counter1.rf     1 位翻转计数器（时序 + 同步复位）
│   ├── counter2.rf     2 位同步复位计数器（折叠线性布局）
│   ├── counter2_async.rf 2 位异步复位计数器（时序协商兜底回归）
│   ├── dff_simple.rf   最简 D 触发器（逐边沿捕获/保持）
│   ├── reset_rails.rf  复位轨诊断电路
│   └── password_lock.rf 序列密码锁（时序 + 异步复位）
├── docs/
│   ├── adr/            架构决策记录（ADR-0005 物理布线 / 0006 时序与仿真 / 0007 图形工作台）
│   ├── technical-report-m3b.md    M3-b 技术报告
│   ├── announcement-v0.2.0-m3b.md M3-b 发布说明
│   ├── technical-report-m3c.md    M3-c 技术报告
│   ├── announcement-v0.2.0-m3c.md M3-c 发布说明
│   ├── technical-report-m4.md     M4 技术报告
│   ├── announcement-v0.2.0-m4.md  M4 发布说明
│   ├── technical-report-m5a.md    M5-a 图形工作台技术报告
│   ├── technical-report-m5b.md    M5-b 多文件工程与物理布线技术报告
│   ├── technical-report-m6.md     M6 MCP Server 技术报告
│   ├── mcp.md                     MCP 使用指南
│   ├── announcement-v0.2.0-m5a.md M5-a 发布说明
│   ├── announcement-v0.2.0-m6.md  M6 发布说明
│   └── announcement-v1.0.0.md     v1.0.0 发布说明
├── deploy/             网站试点部署包（Docker Compose + Caddy / 已有反代接入）
└── .github/workflows/  CI：fmt → clippy → test
```

配套的 [redstone-harness](https://github.com/mangbo-min/redstone-harness) 是独立仓库：
用 MCHPRS 和官方 1.20.4 服务端验证导出的 `.schem` 是否真的能工作。

## 快速开始

```powershell
cargo test --workspace

cargo run -p redforge-cli -- check  examples/adder8.rf
cargo run -p redforge-cli -- report examples/adder8.rf
cargo run -p redforge-cli -- map    examples/adder8.rf
cargo run -p redforge-cli -- layout examples/adder8.rf
cargo run -p redforge-cli -- export examples/adder8.rf -o adder8.litematic
cargo run -p redforge-cli -- export examples/adder8.rf -o adder8.schem
cargo run -p redforge-cli -- physical examples/counter1.rf -o counter1.schem
cargo run -p redforge-cli -- gui
cargo run -p redforge-cli -- ast    examples/adder8.rf

# 多文件工程：传入多个文件或一个目录，用 --top 选择顶层模块
cargo run -p redforge-cli -- check  examples/multi --top ripple_add2
cargo run -p redforge-cli -- report examples/multi --top ripple_add2
cargo run -p redforge-cli -- physical examples/multi --top ripple_add2 -o ripple_add2.schem

# 从 DSL 直接生成真实红石 .schem 与 harness spec
cargo run -p redforge-core --example physical_from_dsl -- examples/full_adder.rf `
  ..\redstone-harness\schems\auto_full_adder.schem `
  ..\redstone-harness\specs\auto_full_adder.json
```

`report` 输出字级端口、门数、触发器数量、组合深度与门类型分布；
`map` 继续做位级展开与技术映射，输出单元实例数、总面积、估算延迟与单元分布；
`layout` 在映射之后做布局布线，输出结构尺寸、布线层数、中继器数量、布线长度与延迟；
`export` 再把布局写成结构文件：`-o` 扩展名为 `.schem` 时输出 Sponge Schematic v3，
否则输出 Litematica `.litematic`（省略 `-o` 时生成同名 `.litematic`）。

内置单元库（`crates/core/cells/standard.json`）包含 9 个 MVP 单元：
`not` / `buf` / `and2` / `or2` / `xor2` / `nand2` / `nor2` / `mux2` / `dff`。

## 真实红石导出（M3-b）

M3-b 新增了一层独立于“结构可视化”的物理模型：

- 逻辑平面在 `y=1`，石头地板在 `y=0`；每段红石线都有实心支撑。
- 换层只用双向、非反相的阶梯；同层交叉用两阶桥（跨线爬到 `y=3`）。
- 长线和桥段每 10 格自动插入中继器，避免信号衰减。
- 单元输入从西侧接入：端口西侧预埋 stub，`route_tree` 以 stub 为终点。
- 每个反相级都是 `dust → repeater → stone → wall_torch`，由中继器强充能石头，
  原版才会熄灭火把。

当前可导出的验收电路：

```powershell
# 9 个真实 NAND 单元组成的 1 位全加器
cargo run -p redforge-core --example physical_full_adder -- ..\redstone-harness\schems\full_adder.schem

# 单个 NAND 单元
cargo run -p redforge-core --example physical_nand_cell -- ..\redstone-harness\schems\nand_cell.schem

# 布线原语
cargo run -p redforge-core --example physical_bridge   -- ..\redstone-harness\schems\bridge_rust.schem
cargo run -p redforge-core --example routed_bridge    -- ..\redstone-harness\schems\routed_bridge.schem
cargo run -p redforge-core --example physical_nand     -- ..\redstone-harness\schems\nand.schem
cargo run -p redforge-core --example physical_long_line -- ..\redstone-harness\schems\long_line.schem
cargo run -p redforge-core --example physical_fanout   -- ..\redstone-harness\schems\fanout.schem
```

全加器导出为 **2072 个方块、212×4×77**。验证结果：

| 验证 | 范围 | 结果 |
| --- | --- | --- |
| 官方 1.20.4 服务端 | 手写全加器 8 种输入组合 | **8/8** |
| 官方 1.20.4 服务端 | 自动生成 `xor1` / `parity3` / `full_adder` | **4/4 · 8/8 · 8/8** |
| 官方 1.20.4 服务端 | NAND 单元 4 种输入组合 | **4/4** |
| 官方 1.20.4 服务端 | QC / 更新顺序 / 0-tick / 烧毁 / 锁存 | **16/16** |
| MCHPRS v0.5.3 | 阶段 3 全量回归 34 个 spec（32 正例 + 2 负例） | **30/30 可执行符合预期**；4 个超 512 格 plot 显式 `SKIP`（交官方 1.20.4，见 [ADR-0013](docs/adr/0013-harness-full-regression.md)） |

细节见 [M3-b 技术报告](docs/technical-report-m3b.md)、
[M3-c 技术报告](docs/technical-report-m3c.md) 与 [M4 技术报告](docs/technical-report-m4.md)，
以及 [ADR-0005](docs/adr/0005-physical-routing.md) / [ADR-0006](docs/adr/0006-sequential-and-simulation.md)。

## DSL 自动生成（M3-c）

M3-c 把物理后端从“手写坐标”推进到“通用组合逻辑”：

- `lower_to_nand`：`Not` / `And` / `Or` / `Xor` / `Mux` 全部降到 NAND，并做常量折叠与门复用。
- 自动布局：每个门独占一列，按拓扑顺序排布；多组 `pitch` 配置失败后自动换更宽通道。
- 自动布线：确定性网络顺序 + 行代价带 + 失败时拆线重布（rip-up & reroute）；
  单轮拆线有上限，死锁配置会快速放弃；同一输入结果可复现。
- 输出引线：单元端口 → 中继器（恢复满功率 15）→ 路由源；输出灯前保证直通。
- 时序单元不再被静默忽略：M4 起 DFF 降级为 9 门主从 DFF（见下文「时序逻辑」）。

三块验收板完全由 DSL 生成，没有手写坐标：

| 电路 | 输入位 | NAND | 尺寸（X×Y×Z） | 方块数 | 官方 1.20.4 |
| --- | --- | --- | --- | --- | --- |
| `xor1` | 2 | 4 | 79×4×13 | 480 | **4/4** |
| `parity3` | 3 | 8 | 143×4×14 | 1132 | **8/8** |
| `full_adder` | 3 | 14 | 239×4×14 | 2421 | **8/8** |

生成 `.schem` 与 harness spec：

```powershell
cargo run -p redforge-core --example physical_from_dsl -- examples/xor1.rf `
  ..\redstone-harness\schems\auto_xor1.schem `
  ..\redstone-harness\specs\auto_xor1.json
```

细节见 [M3-c 技术报告](docs/technical-report-m3c.md)。

## 时序逻辑（M4）

M4 把物理后端扩展到**时序电路**：

- **真实 DFF**：NAND 主从门控 D 锁存器，每级 4 门 + 1 个 `!clk`，共 9 个 NAND。
- **异步复位**直接压到两级低有效 `s/r` 轨，复位释放后不会漏出旧值。
- **时序网表布线**：线性布局 + `per_row` 折行，缩短反馈线并适配 MCHPRS plot。
- **逐 tick 仿真**（`physical::sim`）：就地更新 NAND，非法振荡明确报错。
- **CLI 物理导出**：`redforge physical` 直接产出可运行的真实红石 `.schem`，
  把 `-o` 扩展名写成 `.litematic` 时导出 Litematica 投影。

验收电路与结果：

| 电路 | 类型 | 尺寸（X×Y×Z） | 方块 | MCHPRS | 官方 1.20.4 |
| --- | --- | --- | --- | --- | --- |
| `register1` | 1 位寄存器 + 异步复位 | 175×4×24 | 3212 | **3/3** | **3/3** |
| `counter1` | 1 位翻转计数器 + 同步复位 | 223×4×17 | 2495 | **2/2** | **2/2** |
| `dff_simple` | 无复位 DFF，逐边沿捕获/保持 | 159×4×13 | 1207 | **2/2** | **2/2** |
| `reset_rails` | 13 门复位轨诊断 | 223×4×13 | 2197 | **8/8** | 诊断板 |

```powershell
redforge physical examples/register1.rf -o register1.schem
redforge physical examples/counter1.rf  -o counter1.litematic
# 指定布局策略（默认 auto 会依次尝试分层/线性）
redforge physical examples/seven_seg_kit.rf -o kit.schem --layout layered
```

构建失败时 CLI 会列出每种布局的尝试与失败网络/坐标；`--layout auto|layered|linear`
与 Studio 顶部下拉、MCP 的 `layout` 参数是同一套策略。

已知边界（详见技术报告 §7 与 [ADR-0012](docs/adr/0012-routing-boundary-fixes.md)）：
组合设计方面，拆线重布已让 4 位加法器和 151 门七段译码器布通并通过真机验收；
8 位加法器（140 NAND）在正常布局与拆线重布全部失败后由协商式布线（PathFinder）
兜底布通，并通过官方 1.20.4 验收。时序方面，v1.0 阶段 2 修复了常量源与
`Input(0)` 共用 `(2,2)` 的短接缺陷，并让时序网表在正常路径全部失败后进入同一
协商兜底：`counter2_async`（2 位异步复位计数器）与 `password_lock` 已可布通，
`reset_rails`、`counter1`、`register1` 等既有示例几何逐字节不变。协商兜底只在
正常布局失败后触发，仍受 80 000 格估算面积与 150 轮迭代上限约束，复杂时序板
单次构建可能需要数十秒；最终裁决仍是官方 1.20.4 服务端。

细节见 [M4 技术报告](docs/technical-report-m4.md) 与
[ADR-0006](docs/adr/0006-sequential-and-simulation.md)。

## 图形工作台（M5-a / M5-b）

一条命令启动本地面板：

```powershell
redforge gui
# 或
cargo run -p redforge-cli -- gui
```

- 只监听 `127.0.0.1`，默认端口 `7878`；`--port` 换端口，`--no-open` 不自动开浏览器。
- 左侧「工程文件」列出工程内所有 `.rf`，中间是多标签编辑器；文件树、标签和诊断会
  标出未保存修改。
- **编译**：一次编译整个工程，诊断显示 `文件:行:列`，点击会切换到对应文件并跳转；
  统计显示模块、文件数、信号、位级门、DFF、NAND 与端口。
- **物理构建**：真实布局布线，右侧按 Y 层查看方块、可叠加全层；`.schem` 写入
  `redforge-out/`。顶部「布局」下拉可选自动 / 分层 / 线性三种策略。
- **失败定位与重跑**：构建失败时诊断页显示失败类型、网络名与坐标（或门名），
  展开可查看每种布局的尝试记录；换一种布局策略后点「重跑」即可。
- **I/O 面板**：给输入端口填激励，组合电路一键求值并显示输出值与二进制位；
  七段输出（`seg[6:0]`）额外画出数码管预览。
- **学习面板**：内置真值表生成器、运算符速查、最小模板和常见错误；勾选真值表即可
  生成可编译代码，不需要先学语法。
- **积木编辑器**：点「积木」打开画布，添加输入/输出/AND/OR/XOR/NOT，拖拽移动、
  点端口连线，一键生成 `examples/blocks_top.rf`；积木布局存在浏览器本地。
- **物理端口**：物理构建后列出每个输入拉杆 / 输出红石灯的坐标，方便在游戏里接线。
- **点阵屏面板**：顶部「点阵屏」按钮配合尺寸下拉（4×4 / 8×8 / 16×16）与可选文本输入框
  独立生成 P3 帧缓冲扫描屏，不依赖当前 DSL；构建后预览按 Y 层查看结构、端口面板列出
  拉杆与红石灯坐标，并把 `.schem` / `.litematic` / 时序 spec 写到
  `redforge-out/dot_matrix_<dim>.*`。8×8 / 16×16 填文本时调用内置 64 字符 8×8 字库
  （`RF8x8-64`）把逐页字形用例追加到 spec，统计面板同时显示 6 位索引与 `#`/`.` 点阵
  预览。Studio 通过 `POST /api/dot_matrix`（`{size, save, out?, origin?, text?}`）调用与
  CLI/MCP 相同的构建与 spec 生成代码。
- **实体七段套件**：`seg[6:0]` 的小设计（包括 `seven_seg_kit.rf`）会自动把 7 盏灯
  排成 a–g 数码管，并给每段留出独立的直通馈线；大译码器仍使用原来的灯列，
  避免把板子拉得过宽。
- **波形面板**：为每个输入填逐拍激励（逗号分隔），时钟自动翻转；画布按拍输出
  输入/输出波形，时序电路（寄存器、计数器、密码锁）可以逐拍验证。
- 页面资源全部内嵌，不依赖 CDN 或 npm；后端直接调用 `redforge-core`。
- Ctrl+S 保存当前文件；「另存为」可把当前内容写到工程内的任意相对路径。
- 工程根目录由 `redforge gui --dir DIR` 指定，默认是当前目录。

已知限制：失败定位与重跑尚未做成独立面板；8×8 点阵屏构建约 7 秒、16×16 约 18 秒
（release），复杂设计的物理构建可能需要数秒到数分钟。

细节见 [M5-a 技术报告](docs/technical-report-m5a.md) 与
[ADR-0007](docs/adr/0007-local-web-studio.md)。

需要把 Studio 放到域名网站上做小范围试点时，`redforge gui` 只监听 `127.0.0.1`
的特性正好配合反向代理使用；仓库提供现成的 Docker Compose + Caddy（自动 HTTPS、
Basic Auth、健康检查）或接入已有 Nginx/Caddy 的部署包，见
[deploy/README.md](deploy/README.md)。

### 实体七段套件（M5-b）

```powershell
cargo run -p redforge-core --example physical_from_dsl -- `
  examples/seven_seg_kit.rf ..\redstone-harness\schems\auto_seven_seg_kit.schem `
  ..\redstone-harness\specs\auto_seven_seg_kit.json
```

- `seven_seg_kit.rf` 把 `seg_in[6:0]` 直接接到 `seg[6:0]`，用来验收灯位与馈线；
- 构建器自动把 7 盏灯按 a–g 摆成数码管，每段从西侧单独进线；
- 馈线北/南放石头隔离，避免红石线变成 T 形后点不亮正东的灯；
- harness 的 18 个用例（全灭、全亮、单段、0–9 图案）在 MCHPRS 与官方 1.20.4 上
  全部通过。

完整的 0–9 译码器 `seven_seg.rf`（151 NAND）也能物理构建并**通过真机验收**：
默认 `auto` 布局布出 687×4×146 的板子，`sim_strict.js` 与官方 1.20.4 都是
**16/16**。这条路上修掉的两个原版语义坑（中继器侧向锁定、带换层的红石线点不亮
正东的灯）现在都是构建期硬约束：`PhysicalGrid::verify()` 会报
`LockedRepeater`，布线器不会把中继器放进互相锁定的位置，输出夹具统一改成
「灯前一台中继器」。细节见 [M5-b 技术报告 §7.1](docs/technical-report-m5b.md)。

8 位加法器（140 NAND）现在也能布通并通过真机验收：默认 `auto` 在正常布局与拆线重布
全部失败后，对门数 > 48 的折叠线性配置启用协商式布线（PathFinder）兜底，布出
177×4×211、35 983 方块的板子；离线 `sim_strict.js` 1024/1024 通过，官方 1.20.4
抽取 64 个代表性用例 64/64 通过（`--base 7000,80,3000`）。旧版贪心 A* 卡在终点死锁；
协商布线的树形生长保证每个网络的物理连接无环，中继器按源点到汇点的完整路径累计
距离插入，避免共享主干被切断或信号衰减到 0。实现与复现见
[M5-b 技术报告 §7.2](docs/technical-report-m5b.md)。协商兜底只在正常布局全部失败后
才触发；重建验证过 3/4 位加法器、七段译码器与 `deco45` 的几何不变。大设计默认保留
灯列，实体七段布局只对小设计自动启用。

重建 8 位加法器板并填入 64 个验收用例（在 `redforge` 目录执行）：

```powershell
cargo run -q --release -p redforge-core --example physical_from_dsl -- `
  ..\redforge\examples\adder8.rf ..\redstone-harness\schems\auto_add8.schem `
  ..\redstone-harness\specs\auto_add8.json
cd ..\redstone-harness
node vanilla\gen_add8_cases.js specs\auto_add8.json
```

加法器的真实红石验收（官方 1.20.4，RCON）：

```powershell
cd ..\redstone-harness
node vanilla\run_vanilla_spec.js specs\auto_add3.json --base 3000,80,3000  # 3 位：64/64
node vanilla\run_vanilla_spec.js specs\auto_add4.json --base 4000,80,3000  # 4 位：256/256
node vanilla\run_vanilla_spec.js specs\auto_add8.json --base 7000,80,3000  # 8 位：64/64
```

两版 schematic 都由 `physical_from_dsl` 用默认 `auto` 布局直接生成（3 位
431×4×18、6 300 方块；4 位 791×4×46、15 961 方块）。两块板都宽于 MCHPRS 的
512 格 plot（另两块越界板是 `deco45` 751 宽与 `seven_seg` 687 宽），所以
`redstone-harness` 全量回归对这四个 spec 显式输出 `SKIP`（不计 PASS/FAIL），
最终裁决在官方服完成；离线 `vanilla/sim_strict.js` 也给出 64/64 与 256/256。
构建期会跑 `grid.verify()`：连通但结构非法（例如红石线贴住被强充能的石头、
中继器互相锁定）的板子会直接判失败并换配置重布，不会导出。

译码器与七段译码器的真机验收（官方 1.20.4，RCON）：

```powershell
cargo run -q --release -p redforge-core --example physical_from_dsl -- `
  examples/deco45.rf ..\redstone-harness\schems\auto_deco45.schem `
  ..\redstone-harness\specs\auto_deco45.json

cargo run -q --release -p redforge-core --example physical_from_dsl -- `
  examples/seven_seg.rf ..\redstone-harness\schems\auto_seven_seg.schem `
  ..\redstone-harness\specs\auto_seven_seg.json

cd ..\redstone-harness
node vanilla\sim_strict.js specs/auto_seven_seg.json        # 离线物理级求值 16/16
node vanilla\run_vanilla_spec.js specs/auto_deco45.json    --base 6000,80,3000
node vanilla\run_vanilla_spec.js specs/auto_seven_seg.json --base 5000,80,3000
```

`sim_strict.js` 是这套流程的核心工具：它只读 `.schem`，逐格算红石线功率，并按
原版语义处理中继器锁定与强充能，所以能在跑真机之前就复现「布通但值错」。
`SIM_LOCK=0` / `SIM_STRONG=0` 可以关掉对应语义做对照。

### P3 点阵屏：4×4 / 8×8 / 16×16 帧缓冲 + 扫描控制器

P3 是独立显示子系统，主电路只通过写总线改显存，扫描刷新由模块内部完成。
三种尺寸共用同一套中继器锁存像素瓦片和协商式布线，外部接口都是
`clk`、`rst`、`we`、`addr[...]`、`data[...]` 加整屏红石灯：

| 尺寸 | 输入 | 灯 | 显存/显示锁存 | 扫描计数器 | 网络 |
| --- | --- | --- | --- | --- | --- |
| 4×4 | 9 | 16 | 4 行 × 4 位 | 2 位 Johnson（`00→01→11→10`） | 35 |
| 8×8 | 14 | 64 | 8 行 × 8 位 | 3 位同步二进制 + 低两位 2→4 行/写译码 + 最高位门控 | 104 |
| 16×16 | 23 | 256 | 16 行 × 16 位 | 4 位同步二进制 + 两级 2→4 行/写译码 | 166 |

`rst=1` 的 `clk` 上升沿同步清零扫描计数器到 `row0`。写总线时序为：`we=0` 时
放好 `addr/data`，拉高 `we=1` 写入，再拉低 `we=0` 锁存；`we=1` 期间不能改
地址/数据。16×16 的控制器使用 4 个 DFF + 139 个标准门；`q10 = q1&q0` 复用为
行译码 `lo3`，写地址同样先做 2→4 预译码再和 `we` 相与。

16×16 的 4 位二进制计数器可能同时翻多位，组合译码会在跳变瞬间短暂选中别的行，
让显示锁存提前透明并锁存错误内容。因此显示锁存增加了选通门控：DFF 的
`lock_b` 经四级反相缓冲延迟计数位变化；`dly3..dly16` 14 级反相链把选通脉冲
展宽后取反得到 `disp_en`，选通期间 `hi{k}_g = AND(hi{k}, disp_en)` 保持为 0，
全部显示锁存锁闭，等计数器和预译码稳定后才打开选中行。该修复由 MCHPRS 与
官方 1.20.4 双用例时序 spec 验证。

实现上复用协商式布线，并新增 `PhysicalGrid::verify_with_allowed_locks`：只放行
阵列里刻意的中继器锁定坐标，其他位置锁定仍是构建错误。从级 DFF 用
`strobe = clk & dly2` 选通脉冲避开下降沿穿透。4×4 官方 1.20.4 实测从 `clk`
上升沿到最远像素灯稳定约 120 tick，验收 spec 每步用 200 tick。

16×16 为压缩延迟改用上下/左右分半像素阵列 + 中间控制器带：每行中央通道内放
显示左/右与写入左/右四个局部行选通门，4 位计数器/预译码/消隐链集中在中央带，
16 个数据拉杆移到各列正上方，控制/地址拉杆放在中央空隙。物理板实测
`334 × 4 × 405`、71 624 方块、166 条网络，release 构建约 17 秒；旧布局需
800 tick/步，新布局在 400 tick/步下 MCHPRS 与官方 1.20.4 均 PASS 2/2（301 步）。
`rst` 仅清扫描计数器；8×8 与 16×16 的 spec 每个用例先用写总线清零所有行并扫描
一整圈刷新显示锁存，避免热粘贴后的任意锁存初值影响验收。

8×8 复用 16×16 的低延迟分半布局核心：只取 16×16 的上半前 4 行、下半前 4 行与
左右各前 4 列，像素瓦片仍落在已验证的 16×16 网格子集上；控制器用 3 个 DFF +
55 个标准门，3 位同步二进制计数器由低两位 2→4 预译码（`lo0..lo2/q10`）和最高位
经 `disp_en` 门控出的 `hi0_g` / `hi1_g` 产生 8 路行选通，写地址用低两位 2→4
预译码与最高位 `we` 门控产生 `we_hi0/1`，每行中央通道仍有显示左/右与写入左/右
四个局部 NAND；二进制计数器多位翻转仍由同一套 14 级反相链消隐防护。物理板实测
`271 × 4 × 341`、34 617 方块、104 条网络，release 构建约 7 秒，在 400 tick/步下
MCHPRS 与官方 1.20.4 均 PASS 2/2（165 步：95 + 70）。

显示字符时，8×8 / 16×16 点阵屏配套内置 **64 字符 8×8 软件字库 `RF8x8-64`**：
字符集固定为 ASCII `0x20..=0x5F`（空格、标点、数字 `0-9`、大写字母 `A-Z` 与
`[\]^_`），正好用 6 位索引寻址；输入中的 ASCII 小写字母自动折叠为大写。每个字形是
8 行 × 8 列位图，`bit 7` 为最左列，与 `data[col]` 列序一致；5×7 字模放在列 1–5、
底部第 7 行留空。8×8 屏每页 1 字，16×16 屏按 2×2 宫格每页 4 字（左上、右上、左下、
右下），超出文本的格子留空；4×4 屏分辨率不足，明确不支持字库。字库是软件帧生成与
验收 spec 辅助（`physical::dot_matrix_font`），不改变任何板卡几何或基线产物。CLI /
MCP / Studio 传入可选 `text` 时，除原有 2 个默认用例外，向 spec 追加每页一条
“清屏 → 复位扫描 → 写满一帧 → 扫描整圈逐灯断言”的时序用例，并写入 `font` 元数据
（名称、字符集、规范化文本、6 位索引、每页字数、页数）；文本上限 32 字符，空文本、
不支持的字符和 4×4 屏都返回清晰错误。

官方 1.20.4 可用可选环境变量 `RF_TICK_RATE` 临时加速 `/tick rate` 并精确等待
相同的游戏 tick 数（不设置时保持 20 TPS 原行为）。最终验收：4×4、8×8 与 16×16
在 MCHPRS 和官方 1.20.4 均 PASS 2/2（8×8 为 165 步、16×16 为 301 步，每步
400 tick；官方 `RF_TICK_RATE=500` 下 8×8 约 181 秒、16×16 约 285 秒）。

`DotMatrix`、`redforge dot_matrix`、MCP 工具 `redforge_dot_matrix` 与 Studio 点阵屏
面板共用同一份布局构建与时序 spec 生成代码（`physical::dot_matrix` 与
`physical::dot_matrix_spec`），都导出 Sponge `.schem`、Litematica `.litematic` 和
harness 时序 spec；`PhysicalGrid::to_litematic` 与 `redforge physical -o
OUT.litematic` 复用同一套 NBT 导出代码。正式入口：

```powershell
# CLI：按输出基名写出 BASE.schem / BASE.json / BASE.litematic
redforge dot_matrix --size 4  -o .\redforge-out\dot_matrix_4x4
redforge dot_matrix --size 8  -o .\redforge-out\dot_matrix_8x8
redforge dot_matrix --size 16 -o .\redforge-out\dot_matrix_16x16 --origin 1612,80,2500
# 可选 --text：用 RF8x8-64 字库写文本页时序用例（8×8 每页 1 字、16×16 每页 4 字）
redforge dot_matrix --size 8  -o .\redforge-out\dot_matrix_8x8_text --text "HI"
redforge dot_matrix --size 16 -o .\redforge-out\dot_matrix_16x16_text --text "RF-8"

# MCP：size=4|8|16，save=true 时在工程目录内写出三个产物；返回统计、端口坐标与可选 font
# {"name":"redforge_dot_matrix","arguments":{"size":8,"save":true,"out":"redforge-out/dot_matrix_8x8","text":"HI"}}

# Studio：顶部「点阵屏」+ 尺寸下拉 + 可选文本，等价于 POST /api/dot_matrix {"size":8,"save":true,"text":"HI"}
```

> `-o` 是输出基名：`.schem` / `.json` / `.litematic` 会并排写到同一目录。名字只由
> 输出基名决定（spec 里的 `schematic` 是 `.schem` 的文件名），需要严格还原 harness
> 已验收的 `specs/dot_matrix_*.json` 时，请用下方示例按原路径分别写出。

```powershell
# 生成 4×4 / 8×8 / 16×16 的板子、litematic 与时序 spec
cargo run --release -p redforge-core --example dot_matrix -- --size 4 -- `
  ..\redstone-harness\schems\dot_matrix_4x4.schem `
  ..\redstone-harness\specs\dot_matrix_4x4.json `
  ..\redstone-harness\schems\dot_matrix_4x4.litematic
cargo run --release -p redforge-core --example dot_matrix -- --size 8 -- `
  ..\redstone-harness\schems\dot_matrix_8x8.schem `
  ..\redstone-harness\specs\dot_matrix_8x8.json `
  ..\redstone-harness\schems\dot_matrix_8x8.litematic
cargo run --release -p redforge-core --example dot_matrix -- --size 16 -- `
  ..\redstone-harness\schems\dot_matrix_16x16.schem `
  ..\redstone-harness\specs\dot_matrix_16x16.json `
  ..\redstone-harness\schems\dot_matrix_16x16.litematic

# MCHPRS 快速回归（需要一个干净的 plot）
cd ..\redstone-harness
$env:RF_ORIGIN = "612,80,612"
node run_spec.js specs\dot_matrix_4x4.json
node run_spec.js specs\dot_matrix_8x8.json
node run_spec.js specs\dot_matrix_16x16.json

# 官方 1.20.4 最终裁决
node vanilla\run_vanilla_spec.js specs\dot_matrix_4x4.json --base 8000,80,3000
$env:RF_TICK_RATE = "500"  # 可选加速：仍推进相同的 400 game tick/步
node vanilla\run_vanilla_spec.js specs\dot_matrix_8x8.json --base 10000,-60,4000
node vanilla\run_vanilla_spec.js specs\dot_matrix_16x16.json --base 9000,-60,4000
```

细节见 [P3 技术报告](docs/technical-report-p3.md) 与
[ADR-0010](docs/adr/0010-dot-matrix.md)。

## 多文件工程（M5-b）

一个工程可以拆成多个 `.rf` 文件，每个文件放一个或多个 `module`。编译器按文件名
顺序拼接源码，并记录行号范围；诊断会映射回「文件 + 文件内行号」。

```powershell
# 目录：递归收集所有 .rf
redforge check  examples/multi --top ripple_add2

# 也可以显式列出多个文件
redforge check examples/multi/half_adder.rf examples/multi/full_adder.rf `
               examples/multi/top.rf --top ripple_add2
```

`examples/multi/` 是一个三层行波进位加法器：

| 文件 | 模块 | 说明 |
| --- | --- | --- |
| `half_adder.rf` | `half_adder` | 半加器（XOR + AND） |
| `full_adder.rf` | `full_adder` | 用两个 `half_adder` 实例拼成全加器 |
| `top.rf` | `ripple_add2` | 顶层 2 位加法器，实例化两个 `full_adder` |

模块实例化语法：

```verilog
cell full_adder f0(.a(a[0]), .b(b[0]), .cin(cin), .sum(sum[0]), .cout(c0));
```

- `cell <模块名> <实例名>(.端口(表达式), ...);`
- 子模块端口会生成实例私有信号（`实例名__端口名`），内部信号也自动加前缀；
- 支持递归实例化，循环依赖报 `E4101`；
- 缺少端口连接报 `E4103`，连接到不存在的端口报 `E4104`；
- 展开发生在语义分析前，后续位级展开、NAND 降级、布局布线都不需要感知层次。

Studio 的「工程文件」树、多标签编辑、诊断文件跳转和「另存为任意相对路径」都基于
同一套 `project` API。工程根目录可以用 `redforge gui --dir DIR` 指定。

## MCP Server 与 AI 集成（M6）

`redforge mcp` 在 stdio 上启动 MCP Server，不监听端口。它复用与 Studio 相同的
`engine`，所以 AI 看到的诊断、统计和物理结果与人类一致。

```powershell
redforge mcp --dir C:\path\to\project
```

客户端配置：

```json
{
  "mcpServers": {
    "redforge": {
      "command": "C:/path/to/redforge.exe",
      "args": ["mcp", "--dir", "C:/path/to/project"],
      "env": { "REDFORGE_HARNESS_DIR": "C:/path/to/redstone-harness" }
    }
  }
}
```

工具：

| 工具 | 作用 |
| --- | --- |
| `redforge_check` | 编译并返回诊断、模块表、端口、统计 |
| `redforge_eval` | 组合逻辑求值（端口 → 值/二进制位） |
| `redforge_wave` | 逐拍功能仿真，时钟自动翻转 |
| `redforge_physical` | 真实布局布线；可保存 `.schem`，失败带结构化定位 |
| `redforge_read_file` / `redforge_write_file` | 读写工程内 `.rf` |
| `redforge_list_examples` | 列出 `examples/` |
| `redforge_docs` | 读内置入门指南 / README / 技术报告 |
| `redforge_harness` | 调 `redstone-harness` 的 Node 验收脚本 |

AI 的推荐流程是：读文档 → 写 `.rf` → `check` 读诊断修复 → `eval` / `wave` 验证
→ `physical` 导出；构建失败时根据 `failure.net/from/to` 和 `attempts` 换布局重试。
完整说明见 [MCP 使用指南](docs/mcp.md)。

## 编辑器语言服务（M1-d）

`redforge lsp` 通过 stdio 提供 LSP：

- 打开、修改、保存 `.rf` 时重新编译，推送 `textDocument/publishDiagnostics`；
- 诊断与跳转位置使用 LSP 的 0-based 行号和 UTF-16 列号；
- `textDocument/completion` 提供关键字、模块名和当前文件声明的信号名；
- `textDocument/definition` / `references` 支持跨已打开文件的模块、端口、实例和信号跳转/查找；
- `textDocument/prepareRename` / `rename` 支持同作用域符号重命名，拒绝非法标识符与作用域内重名；
- `textDocument/formatting` 按花括号层级缩进，保留块注释与多行字符串。

```powershell
redforge lsp --dir C:\path\to\project
```

在 VS Code 或其他支持 LSP 的编辑器里把 `redforge lsp --dir <工程>` 配成语言服务器
即可获得实时诊断、跳转、引用和格式化。索引基于词法与声明扫描，作用域覆盖已打开的
文件，补全不区分上下文；完整边界见 [LSP 说明](docs/lsp.md) 与
[ADR-0009](docs/adr/0009-lsp-server.md)。

## 结构可视化导出（M3-a，保留）

`redforge export` 当前输出的是**结构可视化**文件，用来看布局、层数、密度和拓扑，
不是可运行的红石电路：

| 对象 | 方块 |
| --- | --- |
| 输入 / 输出端口 | 黄绿色 / 绿色混凝土 |
| 常量 1 / 0 | 红石块 / 黑色混凝土 |
| 标准单元 | 一种单元一种颜色的混凝土 |
| 线网 | 按布线层着色的染色玻璃（16 色循环） |
| 中继器 | 中继器方块，仅标记位置 |
| 基板 | 石头（y=0 整层） |

两种格式共用同一体素网格与坐标映射，写出的文件可用 Litematica、WorldEdit 等工具
直接加载查看。格式细节（NBT 自研、坐标变换、位宽、调色板）见
`docs/adr/0004-export.md`。导出的 `.litematic` 已用 litemapy、`.schem` 已用 nbtlib
独立回读校验，方块计数一致。

## DSL 当前支持范围

不想先学语法？打开 Studio 的「学习」标签页，用真值表生成器勾选输出，就能直接得到
可编译的代码。运算符也支持白话写法：`and` / `or` / `xor` / `not`，与 `&` / `|` /
`^` / `~` 完全等价。零基础教程见 [DSL 入门指南](docs/dsl-beginner-guide.md)。

| 能力 | 状态 |
| --- | --- |
| `module` / `input` / `output`（含位宽） | ✅ |
| `wire` / `reg` 声明与初始化 | ✅ |
| `assign` 连续赋值 | ✅ |
| `always @(*)`、`if/else`、`case` | ✅ |
| `always @(posedge clk [or negedge rst_n])` → DFF | ✅ |
| 白话运算符 `and` / `or` / `xor` / `not` | ✅（M5-b） |
| 位选 `a[3]`、`a[7:0]`、拼接 `{a,b}` | ✅（含动态位索引 `a[i]`） |
| unpacked 数组 `reg [7:0] mem [0:15];` | ✅（静态/动态读写，降级为 Mux，总宽 ≤128 位） |
| 位宽推断、常量折叠、截断告警 | ✅ |
| `@redstone(style/output/layout)` 模块属性 | ✅（v1.0，映射风格 / 输出夹具 / 布局默认值） |
| 位级展开（加法 / 比较 / 移位 / ≤16 位乘法） | ✅ |
| 标准单元库加载（JSON）与技术映射 | ✅ |
| 层次化布局 + 三维网格布线（结构可视化） | ✅ |
| 真实红石物理布线（支撑 / 阶梯 / 桥 / 中继器） | ✅（组合 + 时序自动生成） |
| DSL → NAND 降级、常量折叠、门复用 | ✅（M3-c） |
| 物理导出的 CLI 集成（`redforge physical`） | ✅（M4） |
| 时序单元（DFF / 时钟 / 复位）的真实红石布线 | ✅（M4，见技术报告边界） |
| 逐 tick 网表仿真 | ✅（M4） |
| `cell` 模块实例化（多文件层次） | ✅（M5-b，递归展开） |
| 多文件工程与文件级诊断 | ✅（M5-b） |
| Studio 工程树 / 积木编辑器 / 波形 / 构建失败定位 | ✅（M5-b） |
| Studio 点阵屏面板（P3 4×4 / 8×8 / 16×16） | ✅（生成、导出、按层预览与字库点阵预览） |
| P3 点阵屏 CLI / MCP 入口（`redforge dot_matrix` / `redforge_dot_matrix`） | ✅ |
| P3 点阵屏 64 字符 8×8 字库（`RF8x8-64`，6 位索引，8×8 / 16×16） | ✅（可选 `--text` / `text` 文本时序用例） |
| MCP Server（stdio）与 AI 工具集 | ✅（M6） |
| LSP 实时诊断 + 补全 + 跳转/引用/重命名/格式化 | ✅（M1-d；v1.0 阶段 4 补齐 `function`/`integer`/`genvar`/标准单元/`@redstone` 补全与扁平索引） |
| `cell` 标准单元实例化（`rs_not` … `rs_dff`） | ✅（v1.0，显式单元 ID） |
| 编译期 `for` 循环（模块级 / 过程块 / 函数体） | ✅（v1.0，常量边界 ≤4096 次） |
| 组合函数 `function` 与调用内联 | ✅（v1.0，禁递归/时序） |
| 多模块层次化实例化 | ✅（M5-b） |

## 报错码

沿用方案书 6.8 节：`E1xxx` 词法、`E2xxx` 语法、`E3xxx` 语义、`E4xxx` 综合、`Wxxxx` 警告。
M2 新增：`E5001` 除法/取模未实现、`E5002` 移位量非常量、`E5003` 乘法超位宽、`E5100` 单元库缺少对应类型。
M2-c 新增：`E5004` 布线冲突或引脚未被网络覆盖、`E5005` 找不到可用布线路径、
`E5101` 占位重叠、`E5102` 引脚落在占位内、`E5103` 网络缺少驱动。
v1.0 新增：`E2011` 步进变量不一致、`E2012` 循环变量与已声明名冲突、`E2013` 展开超
4096 次、`E2014` 循环边界/步进非常量、`E2015` 步进不改变循环变量、`E2016` 未展开
循环残留；`E3010` 未知函数、`E3011` 递归调用、`E3012` 参数个数不匹配、`E3013`
函数局部重名、`E3014` 函数内非阻塞赋值；`E4100` 未知标准单元/模块；显式单元缺失
用 `E5110`、类型不符用 `E5111`；`W3010` 非法 `@redstone` 属性值、`W3011` 未知键
（告警后忽略）。

## 质量门禁

CI 执行：`cargo fmt --check` → `cargo clippy -D warnings` → `cargo test`。

`redstone-harness` 另有两层验证：

```powershell
# MCHPRS 快速回归：30 个可执行 spec 全部符合预期（含 2 个负例，防止“只会 PASS”
# 的假 harness）；4 个超过 512 格 plot 的板卡显式 SKIP 并交官方 1.20.4
node run_all.js
node run_spec.js specs/register1.json
node run_spec.js specs/counter1.json
node run_spec.js specs/reset_rails.json

# 官方 1.20.4 最终裁决
node vanilla\run_vanilla_spec.js specs\auto_xor1.json      --base 5000,-60,5000
node vanilla\run_vanilla_spec.js specs\auto_parity3.json   --base 6000,-60,6000
node vanilla\run_vanilla_spec.js specs\auto_full_adder.json --base 4000,-60,4000
node vanilla\run_vanilla_spec.js specs\full_adder.json     --base 7000,-60,7000
node vanilla\run_vanilla_spec.js specs\nand_cell.json      --base 8000,-60,8000
node vanilla\run_vanilla_spec.js specs\register1.json      --base 3000,-60,3000
node vanilla\run_vanilla_spec.js specs\counter1.json       --base 3100,-60,3100
node vanilla\features.js
```

## 路线图

- [x] M1-a 词法 / 语法 / AST
- [x] M1-b 语义检查 / 位宽推断 / 常量折叠
- [x] M1-c 网表 IR 与统计报告
- [x] M1-d LSP 语言服务（实时诊断、补全、定义/引用、重命名、格式化）
- [x] M2-a 标准单元库（JSON + 内置 9 单元）
- [x] M2-b 位级展开与技术映射
- [x] M2-c 模板化布局与规则布线
- [x] M3-a `.litematic` / `.schem` 结构可视化导出
- [x] M3-b 真实红石单元模板与合法换层规则
- [x] M3-c 组合逻辑自动生成：DSL → NAND → 自动布局布线，三块板原版验收
- [x] M4 时序单元（DFF / 时钟 / 复位）、时序网表布线、逐 tick 仿真、CLI 物理导出
- [x] M5-a 图形工作台：本地编辑器、诊断跳转、统计、真实布局预览、一条命令导出
- [x] M5-b（P0/P1）端口面板与七段显示：组合输入激励、输出求值、`seg[6:0]`
      数码管预览、物理端口坐标
- [x] M5-b（易学性）白话运算符 `and/or/xor/not`、Studio 学习面板与真值表生成器、
      零基础入门指南
- [x] 实体七段套件：自定义 a–g 灯位、独立直通馈线与石隔离，harness 在 MCHPRS 与
      官方 1.20.4 上 18/18 通过（`examples/seven_seg_kit.rf`）
- [x] 译码器真机验收：46 门 `deco45` 与 151 门 `seven_seg`（39 239 方块）在官方
      1.20.4 上 16/16；定位并修掉中继器侧向锁定与「带换层的线点不亮灯」两处
      原版语义坑，且都变成构建期硬约束（技术报告 §7.1）
- [x] 多文件工程：目录/多文件编译、模块实例化与递归展开、文件级诊断映射、
      Studio 工程文件树与多标签编辑（`examples/multi/`）
- [x] 可视化积木：输入/输出/AND/OR/XOR/NOT、拖拽与端口连线、一键生成 DSL
- [x] 逐拍波形：每个输入的逐拍激励、自动时钟翻转、输入/输出波形画布
- [x] M5-b 工作台增强：物理构建失败定位（网络/坐标/门）、布局策略切换与一键重跑
- [x] 大设计布线（M5-b 收尾）：拆线重布 + 协商式布线（PathFinder）兜底；3/4 位与
      8 位加法器、46/151 门译码器均已布通并通过官方 1.20.4 验收（技术报告 §7.1、§7.2）
- [x] M6 MCP Server + AI 集成：编译、映射、布局、验证、导出、harness 已暴露为
      MCP 工具，AI 可以写 DSL、读诊断、跑原版验收并自动修复（v0.2.0-m6）
- [x] P3 点阵屏（4×4 单色版）：自带 4×4 帧缓冲与 Johnson 扫描显示控制器，
      写总线 `addr/data/we` + 同步 `rst`，MCHPRS 与官方 1.20.4 均 2/2
      （143×4×167、10 781 方块）
- [x] P3 点阵屏（16×16 扩展）：4 位同步二进制扫描 + 两级 2→4 预译码，
      14 级反相链 `disp_en` 消隐修复计数器译码毛刺，低延迟分半布局 +
      局部行译码，MCHPRS 与官方 1.20.4 均 2/2（334×4×405、71 624 方块、
      166 条网络，每步 400 tick）
- [x] P3 点阵屏（8×8 扩展）：3 位同步二进制扫描 + 低两位 2→4 预译码 +
      最高位 `disp_en` 门控，复用 16×16 分半布局核心与消隐链，MCHPRS 与
      官方 1.20.4 均 2/2（271×4×341、34 617 方块、104 条网络，每步 400 tick）
- [x] P3 点阵屏 64 字符 8×8 字库 `RF8x8-64`：8×8 每页 1 字、16×16 每页 4 字、
      4×4 不支持，可选 `--text` / `text` 文本时序用例（[ADR-0010](docs/adr/0010-dot-matrix.md)）
- [x] v1.0 阶段 0–1：冻结点阵屏九份基线（[ADR-0011](docs/adr/0011-dsl-control-flow-and-cells.md)）；
      编译期 `for`、组合函数 `function`、`cell rs_*` 标准单元、`@redstone` 模块属性
- [x] v1.0 阶段 2：常量源独立夹具（修复与 `Input(0)` 短接）与时序网表协商布线兜底
      （[ADR-0012](docs/adr/0012-routing-boundary-fixes.md)）
- [x] v1.0 阶段 3：`redstone-harness` 全量回归改造——MCHPRS 512 格 plot 越界自动检测与
      显式 `SKIP`、持久化 plot 清理、`run_spec.js` 拒绝越界（退出码 2）并等待
      `/radvance` 服务器确认；30/30 可执行 spec 符合预期，4 个越界板卡交官方 1.20.4
      （[ADR-0013](docs/adr/0013-harness-full-regression.md)）
- [x] v1.0 阶段 4：LSP/Studio 同步 v1.0 语法（`function`/`integer`/`genvar`/标准单元/
      `@redstone` 补全与索引），MCP/入门指南/文档更新
- [x] v1.0 阶段 5：发布 `v1.0.0` 与官方 1.20.4 最终验收——4 个 MCHPRS 越界板卡
      以全新 `--base` 复验通过（`auto_add3` 64/64、`auto_deco45` 16/16、
      `auto_seven_seg` 16/16、`auto_add4` 256/256），`auto_add8` 64/64、
      点阵屏 4×4/8×8/16×16 均 2/2、`register1` 3/3、`counter1` 2/2、
      `dff_simple` 2/2、原版特性 16/16（[发布说明](docs/announcement-v1.0.0.md)）

## 设计文档

- [M3-b 技术报告](docs/technical-report-m3b.md)
- [v0.2.0-m3b 发布说明](docs/announcement-v0.2.0-m3b.md)
- [M3-c 技术报告](docs/technical-report-m3c.md)
- [v0.2.0-m3c 发布说明](docs/announcement-v0.2.0-m3c.md)
- [M4 技术报告](docs/technical-report-m4.md)
- [v0.2.0-m4 发布说明](docs/announcement-v0.2.0-m4.md)
- [M5-a 图形工作台技术报告](docs/technical-report-m5a.md)
- [M5-b 多文件工程技术报告](docs/technical-report-m5b.md)
- [M6 MCP Server 技术报告](docs/technical-report-m6.md)
- [P3 点阵屏技术报告](docs/technical-report-p3.md)
- [v0.2.0-m6 发布说明](docs/announcement-v0.2.0-m6.md)
- [v1.0.0 发布说明](docs/announcement-v1.0.0.md)
- [MCP 使用指南](docs/mcp.md)
- [LSP 语言服务](docs/lsp.md)
- [v0.2.0-m5a 发布说明](docs/announcement-v0.2.0-m5a.md)
- [DSL 入门指南](docs/dsl-beginner-guide.md)
- [ADR-0007 本地 Web 工作台](docs/adr/0007-local-web-studio.md)
- [ADR-0008 MCP Server](docs/adr/0008-mcp-server.md)
- [ADR-0009 LSP Server](docs/adr/0009-lsp-server.md)
- [ADR-0010 P3 点阵屏](docs/adr/0010-dot-matrix.md)
- [ADR-0011 v1.0 DSL 前端：`for` / 函数 / 标准单元 / `@redstone`](docs/adr/0011-dsl-control-flow-and-cells.md)
- [ADR-0012 布线边界修复：常量源夹具与时序网表协商兜底](docs/adr/0012-routing-boundary-fixes.md)
- [ADR-0013 harness 全量回归：512 格 plot 越界显式 SKIP、持久化 plot 清理与 `/radvance` 确认](docs/adr/0013-harness-full-regression.md)
- [架构决策记录](docs/adr/)
- 完整方案书见桌面 `红石专用代码编辑器开发方案书_v1.0.docx`

## 许可证

MITNC-1.0（MIT + NO CLAUDE，源码可用，非 OSI 开源），见 [LICENSE](LICENSE)。项目由 **AI 辅助建设**。
