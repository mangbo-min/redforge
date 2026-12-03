# RedForge M3-c 技术报告：从手写验收电路到 DSL 自动生成

- 项目：RedForge（红石工坊）
- 版本：`0.2.0`
- 发布标签：`v0.2.0-m3c`
- 范围：通用**组合逻辑**的 NAND 降级、自动布局布线、MCHPRS 与官方 1.20.4 双层验收

## 1. 摘要

M3-b 证明了一件很具体的事：**一块手写布局的 1 位全加器，可以在官方 Minecraft 1.20.4 服务端里跑出正确真值表**。它把“结构可视化”推进到了“真实红石”，但那条路径仍然依赖 `physical::adder` 里针对 9 个 NAND 手工编排的坐标。

M3-c 要回答的是下一个问题：**能不能把任意组合逻辑 DSL，自动变成可运行的红石结构？**

答案是“组合逻辑可以，时序还不行”。本阶段新增了 `crates/core/src/physical/build.rs`，把链路补成：

```text
BitDesign → NAND 网表 → 自动布局 → 确定性迷宫布线 → PhysicalGrid → .schem
```

不再有手写坐标。三个完全由 DSL 生成的验收电路：

| 电路 | DSL 规模 | NAND 门数 | 物理尺寸（X×Y×Z） | 方块数 |
| --- | --- | --- | --- | --- |
| `xor1` | 2 输入 | 4 | 79×4×13 | 480 |
| `parity3` | 3 输入 | 8 | 143×4×14 | 1132 |
| `full_adder` | 3 输入、2 输出 | 14 | 239×4×14 | 2421 |

验证结果：

| 验证 | 范围 | 结果 |
| --- | --- | --- |
| MCHPRS | 18 个 spec（16 正例 + 2 负例） | **18/18 符合预期** |
| 官方 1.20.4 | `auto_xor1` | **4/4** |
| 官方 1.20.4 | `auto_parity3` | **8/8** |
| 官方 1.20.4 | `auto_full_adder` | **8/8** |
| 官方 1.20.4 | 手写 `full_adder`（M3-b 回归） | **8/8** |
| 官方 1.20.4 | `nand_cell`（M3-b 回归） | **4/4** |
| 官方 1.20.4 | 原版语义专项 `features.js` | **16/16** |
| Rust 质量门禁 | fmt / clippy `-D warnings` / test | 全绿，core 44 个单测 |

M3-c 的核心不是“多支持了几个门”，而是把**布局与布线从人工编排变成了可重试的搜索问题**，并且用原版服务端确认：自动生成的结构确实能工作。

## 2. 两条并存的导出路径

M3-c 没有删除 M3-b 的手写全加器，而是让它和新的自动后端并存：

| 路径 | 入口 | 用途 |
| --- | --- | --- |
| 手写验收电路 | `physical::adder` | M3-b 的基准，回归用 |
| DSL 自动生成 | `physical::build` | M3-c 的通用组合逻辑后端 |

两者共用同一套底层设施：

- `PhysicalGrid`：方块级真值源、支撑校验、连接形状推导。
- `physical::cells`：真实 NAND 单元模板。
- `physical::route`：A\* 路由、桥/阶梯、中继器插入。
- `export`：`.schem` / `.litematic` 写出。

因此自动后端不是另一套“看起来像”的模型，而是把同一套物理约束交给搜索算法去满足。

## 3. DSL → NAND 网表

入口是 `lower_to_nand(&BitDesign) -> Result<NandNetlist, BuildError>`。

它遍历位级网表，把每个 `BitOp` 展开成 NAND：

| 原操作 | NAND 展开 |
| --- | --- |
| `Not a` | `NAND(a, a)` |
| `And a,b` | `NAND(NAND(a,b), NAND(a,b))` |
| `Or a,b` | `NAND(NAND(a,a), NAND(b,b))` |
| `Xor a,b` | 4 个 NAND |
| `Mux sel,a,b` | `(sel & a) \| (!sel & b)`，4 个 NAND |

三个优化让网表保持可布线：

1. **常量折叠**：`NAND(false, x) = true`、`NAND(true, x) = NOT x`，常量不会生成门。
2. **自反合并**：`NAND(a, a)` 直接变成反相器，并复用已有反相门。
3. **相同输入对缓存**：`NAND(a,b)` 与 `NAND(b,a)` 视为同一个键，复用同一个门；因此一个信号可以有多个扇出。

`NandNetlist::eval` 用纯布尔语义对网表求值。单元测试先用它对照真值表，确认“降级后的网表逻辑正确”，再去关心物理实现。这样布局布线的失败不会被误判成逻辑错误。

时序单元没有被静默忽略：遇到 `BitOp::Dff` 会返回 `BuildError::SequentialUnsupported`，明确把 DFF 留给 M4。

## 4. 自动布局

布局采用“门独占一列”的线性排布：

- NAND 单元模板尺寸 `6×5`。
- 默认列间距 `pitch_x=16`，行间距 `pitch_z=11`。
- 门按拓扑顺序从左到右摆放，列号来自网表的逻辑层。
- 输入夹具在左侧，输出夹具在右侧。

`build()` 不是只试一种布局，而是按顺序尝试 5 组配置：

| 配置 | `pitch_x` | `pitch_z` | 排布 |
| --- | --- | --- | --- |
| 1 | 16 | 11 | 线性，短线优先 |
| 2 | 16 | 11 | 线性，长线优先 |
| 3 | 20 | 13 | 线性，短线优先 |
| 4 | 20 | 13 | 线性，长线优先 |
| 5 | 24 | 15 | 按逻辑层分列、同层纵向堆叠 |

前一组布线失败，就换更宽的通道再试。这样做的目的不是追求最小面积，而是**先保证存在一个能布通的合法结构**。当前三个验收电路都在第 1 组配置就成功。

## 5. 自动布线

布线复用 M3-b 的 `route_tree_checked`，但把“怎么排网络顺序”变成了搜索：

- 每轮尝试有一个网络顺序和一个“行代价”带。
- 前 6 轮使用确定性启发式：短线优先、长线优先、从左、从右、汇点少优先、汇点多优先。
- 之后用固定种子的洗牌枚举更多排列，保证**同一输入每次得到同一结果**。
- 共 `ROUTE_ATTEMPTS = 24` 轮。任一轮全部网络布通就接受。

行代价用于把长线推离单元行，减少多条长线在同一通道里互相围堵。它不是随机扰动，而是“在若干带状区域内加代价”的确定性策略。

### 5.1 `own` 与 `owned`

这是 M3-c 调试中最重要的一个语义修正。

- `own`：**端口/障碍例外**。单元端口、输出灯前一格等“虽然被占用，但允许本网络使用”的格。
- `owned`：**本网络在具体层上真正占用的格**。

旧实现把两者混在一起，导致“某网络在 `y=1` 占用的格”会错误地阻止自己在 `y=2` 的合法换层；或者反过来，让别的网络误以为某层可用。拆开之后：

- `is_cell_available` 判断“这一格这一层是否可走”。
- `route_tree_checked` 在物化分支时把路径写进 `owned`。
- 端口/终点仍用 `own` 放宽。

这也是自动布线能在多次重试中稳定收敛的前提。

### 5.2 输出引线

每个输出不再直接把单元输出端口当路由源，而是固定引出：

```text
单元输出端口 (output)
  → output+1：朝西中继器（恢复满功率 15）
  → output+2：路由源
```

这样做的原因很实际：单元输出经过内部线或后功率可能不足 15，直接拉长线会在到达灯之前衰减。中继器把信号重新整形到 15，后续路由才有一致的预算。

### 5.3 输出灯前必须直通

输出夹具把红石灯放在 `width-2`，布线终点 `goal` 设为**灯西第二格**，灯西第一格由 `own` 预留。

这不是审美选择，而是原版行为差异：

- MCHPRS 中，“南北 + 东”的纯水平拐角红石线**不会**点亮正东的红石灯。
- 直通，或者“上台阶 + 东”，才会点亮。

所以 `goal` 必须让灯西第一格是直通段，而不是一个拐角。这个坑在逻辑层完全看不出来，只有把结构放进游戏才会暴露。

## 6. 验证体系

验证仍然分三层，和 M3-b 一致：

| 层级 | 工具 | 回答的问题 | 成本 |
| --- | --- | --- | --- |
| 快速回归 | MCHPRS | 结构与大部分逻辑是否明显错误 | 低 |
| 最终裁决 | 官方 1.20.4 服务端 | 在原版规则下是否真的正确 | 高 |
| 语义专项 | `features.js` | QC、更新顺序、0-tick、烧毁、锁存 | 中 |

### 6.1 MCHPRS：18/18

harness 现在有 18 个 spec：16 个正例 + 2 个负例。`run_all.js` 为每个 spec 分配独立的平坦区域原点，避免大板之间互相污染。

结果：16 个正例全部 PASS，2 个负例（`and2_broken`、`and_cell_broken`）全部 FAIL，即 **18/18 符合预期**。

### 6.2 官方 1.20.4：三块自动板全部通过

| spec | 输入组合 | 结果 |
| --- | --- | --- |
| `auto_xor1` | 4 | 4/4 |
| `auto_parity3` | 8 | 8/8 |
| `auto_full_adder` | 8 | 8/8 |

既有回归也保持通过：手写 `full_adder` 8/8、`nand_cell` 4/4、`features.js` 16/16。

### 6.3 harness 的两个隔离修正

M3-c 暴露了两个“测试环境本身”的问题，值得单独记下来：

1. **每个 spec 使用独立原点。** 大板会在世界里留下方块；如果下一个 spec 复用同一原点，残余方块可能接到新板边缘。
2. **原版清理要留余量。** `run_vanilla_spec.js` 原先只清理 schematic 自己的包围盒。一个更早的 77 格长板在同一原点留下的红石线，正好落在新板 `z+1` 的边界外；它通过一条侧向连接把自动全加器的通道拉高，导致原版出现 **6/8 的假阴性**。改成清理四周 4 格余量后，同一原点恢复 8/8。

第二点尤其重要：**失败不一定是电路错，也可能是测试现场没清干净**。定位方法是对比“干净原点通过、旧原点失败”，再把旧原点多清一格验证。

## 7. 实测结果

### 7.1 结构规模

| 指标 | `xor1` | `parity3` | `full_adder` |
| --- | --- | --- | --- |
| 输入位 | 2 | 3 | 3 |
| 输出位 | 1 | 1 | 2 |
| NAND 门数 | 4 | 8 | 14 |
| 尺寸（X×Y×Z） | 79×4×13 | 143×4×14 | 239×4×14 |
| 方块数 | 480 | 1132 | 2421 |

### 7.2 Rust 质量门禁

| 检查 | 结果 |
| --- | --- |
| `cargo fmt --check` | 通过 |
| `cargo clippy --workspace --all-targets -- -D warnings` | 通过 |
| `cargo test --workspace` | 通过 |
| core 单测 | 44 个 |
| 集成测试 | 12 + 5 + 8 + 12 |

## 8. 踩过的坑

### 8.1 `own` / `owned` 混用导致换层被自己挡住

**现象**：自动布线在一些网络上反复失败，但手工检查认为路径存在。

**根因**：网络在某层占用的格被当成“所有层都不可用”，或者端口例外被写进了全局占用。

**修复**：拆成 `own`（端口/障碍例外）与 `owned`（具体层占用），并让 `is_cell_available`、`route_tree_checked`、单元模板与手写全加器统一使用新语义。

### 8.2 输出灯前的水平拐角不点灯

**现象**：逻辑网表正确，MCHPRS 下部分输出灯不亮。

**根因**：MCHPRS 对“纯水平拐角灰尘 + 正东红石灯”的处理与原版不同；直通才会点亮。

**修复**：输出 `goal` 设到灯西第二格，灯西第一格由 `own` 预留，保证灯前是直通段。

### 8.3 原版假阴性：旧板残留

**现象**：`auto_full_adder` 在干净原点 8/8，在旧原点 6/8，且只在 `a=b=1` 时错。

**根因**：旧原点曾放过 77 格长的板，`z+1` 边界外残留红石线，侧向接入了新板的通道。

**修复**：原版 runner 清理包围盒时向四周扩 4 格，并按 `/fill` 上限动态分片。

## 9. 边界与不适用范围

必须如实标注：

1. **只支持组合逻辑。** DFF、时钟、复位、状态保持没有进入物理后端；遇到 `Dff` 会明确报 `SequentialUnsupported`。
2. **只验证了三个小规模组合电路。** `xor1` / `parity3` / `full_adder` 证明“自动生成能跑”，不等于“任意规模都能布通”。
3. **CLI 尚未集成。** `redforge export` 仍输出结构可视化；真实红石导出走 `redforge-core` 的 `physical_from_dsl` 示例与库 API。
4. **物理高度上限 `y≤3`。** 同层交叉用两阶桥，面积换高度；更多层需要后续扩展。
5. **布局是启发式。** 线性排布 + 多配置重试，优先“能布通”，不追求最小面积或最短延迟。
6. **未做大规模性能基准。** 当前最大规模是 14 个 NAND、2421 个方块。
7. **行为以原版 1.20.4 为准。** 其他版本、模组、数据包修改不在保证范围内。

## 10. 未来规划

### M4：时序电路与仓库内仿真

- 在物理后端加入 DFF、时钟、复位与状态保持，完成时序电路的自动生成与验收。
- 把 `SequentialUnsupported` 变成真正可布线的时序单元。
- 实现仓库内事件驱动红石仿真与逐 tick 波形，减少“开服—摆放—观测”的迭代成本。
- 保留官方服务端作为最终裁决。

### M5：MCP 与 AI 集成

这是下一阶段最值得投入的方向：

- 把 `compile` / `map` / `layout` / `verify` / `export` / `harness` 暴露为 **MCP 工具**。
- 让 AI 能编写 DSL、读取结构化诊断、触发真实红石验收，并根据失败信息自动修复。
- 支持“自然语言 / 规格 → DSL → 可运行红石”的完整闭环。
- 所有 AI 路径必须复用同一套 `PhysicalGrid` 与 `verify()`，不允许绕过结构校验。
- 验收结果、失败原因、修复建议都以机器可读形式返回，形成可靠反馈回路。

### 更远

- 更大规模电路的布局质量与性能基准。
- 更多 Minecraft 版本的支持。
- 可加载的物理单元描述，逐步替换硬编码模板。

## 11. 复现命令

### 11.1 Rust 质量门禁

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

### 11.2 从 DSL 生成三块验收板

在 `redforge` 目录：

```powershell
# 生成 .schem + harness spec
cargo run -p redforge-core --example physical_from_dsl -- examples/xor1.rf      ..\redstone-harness\schems\auto_xor1.schem      ..\redstone-harness\specs\auto_xor1.json
cargo run -p redforge-core --example physical_from_dsl -- examples/parity3.rf   ..\redstone-harness\schems\auto_parity3.schem   ..\redstone-harness\specs\auto_parity3.json
cargo run -p redforge-core --example physical_from_dsl -- examples/full_adder.rf ..\redstone-harness\schems\auto_full_adder.schem ..\redstone-harness\specs\auto_full_adder.json
```

可用环境变量：

- `RF_DUMP_NET=1`：打印 NAND 网表与端口坐标。
- `RF_DUMP_ROUTES=1`：打印每轮布线尝试的网络、路径与占用。
- `RF_SPEC_ORIGIN=x,y,z`：指定 spec 中记录的绝对原点。

### 11.3 MCHPRS 快速回归

在 `redstone-harness` 目录：

```bash
node run_all.js
```

预期：`18/18 specs behaved as expected`。

### 11.4 官方 1.20.4 验收

启动离线模式、超平坦、无插件的官方 1.20.4 服务端并开启 RCON，然后运行：

```bash
node vanilla/run_vanilla_spec.js specs/auto_xor1.json      --base 5000,-60,5000
node vanilla/run_vanilla_spec.js specs/auto_parity3.json   --base 6000,-60,6000
node vanilla/run_vanilla_spec.js specs/auto_full_adder.json --base 4000,-60,4000
node vanilla/run_vanilla_spec.js specs/full_adder.json     --base 7000,-60,7000
node vanilla/run_vanilla_spec.js specs/nand_cell.json      --base 8000,-60,8000
node vanilla/features.js
```

预期：`4/4`、`8/8`、`8/8`、`8/8`、`4/4`、`16/16`。

`run_vanilla_spec.js` 会清理包围盒四周 4 格余量，并按 `/fill` 的 32768 上限动态分片。不要在旧板附近复用原点而不清理。

## 12. 结语

M3-c 的价值在于把“红石生成”从一次手工编排，变成了一条可重复的编译路径：

1. DSL 里的组合逻辑先降到 NAND，逻辑正确性可以独立求值验证。
2. 布局与布线是搜索问题，失败可以换配置、换顺序、加代价重试，而且结果确定。
3. 最终结构必须过原版服务端，模拟器只负责快速迭代。

它仍然只覆盖组合逻辑，规模也不大。但这条路径已经能回答一个关键问题：**当输入不是“我们特意为它调过坐标的全加器”，而是普通 DSL 写出来的组合逻辑时，RedForge 还能不能生成真正能跑的红石？**

M3-c 的答案是：能，至少对当前验证过的这类组合电路。
