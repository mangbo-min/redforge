# ADR-0006：时序单元、时序网表与逐 tick 仿真

- 状态：已采纳（M4 起点）
- 日期：2026-12-05
- 决策者：RedForge 项目组
- 依赖：ADR-0005（真实红石物理布线模型）

## 背景

M3-c 打通了「DSL → 位级展开 → NAND 降级 → 自动布局布线 → `.schem`」的组合逻辑
链路，但物理后端只覆盖组合电路。DFF 在技术映射层（`rs_dff`）已经存在，却没有
对应的真实红石实现，`physical::build` 遇到时序设计会直接失败。

M4 要求把下面四件事同时补齐，缺一不可：

1. 一个真实可粘贴、可运行的 D 触发器物理单元；
2. `build` 能接受含反馈环的时序网表；
3. 寄存器 / 计数器在真实服务端上被验收；
4. 仓库内能快速回归时序行为，而不是每次都开 Minecraft。

## 关键约束

- **不能再用逻辑层分列布局。** 组合网表可以按拓扑层从左到右排开，但时序网表
  含反馈环，没有拓扑序。布局只能按门序号线性排布。
- **反馈线必须短。** 线性排布会让自反馈（`q <= ~q`）横跨整块板，A\* 很容易
  被已有网络围死。因此线性布局需要支持「每行放 N 个门」的折行。
- **红石是异步电路。** 不能假设所有门的延迟相等；仿真必须承认走线延迟不均，
  否则交叉耦合锁存器会在理想对称延迟下永远翻转。
- **物理验收仍是最终裁决。** 仓库内仿真只做快速回归，真实竞争 / 上电态仍由
  harness 在 Minecraft 里判定。

## 决策

### 1. DFF 用 NAND 主从门控 D 锁存器

每个 DFF 展开成两级门控 D 锁存器，每级 4 个 NAND，外加 1 个反相器产生 `!clk`：

```text
s = NAND(d, en)        // 低有效置位
r = NAND(s, en)        // 低有效复位；en=1 时 r = d
q = NAND(s, qb)
qb = NAND(r, q)
```

- `en=1` 时 `(s, r) = (!d, d)`，锁存器跟随输入；
- `en=0` 时 `s = r = 1`，交叉耦合环保持状态；
- 主级用 `!clk`、从级用 `clk`，上升沿把主级锁存值送入从级。

单 DFF 共 **9 个 NAND**（`!clk` 1 个 + 主级 4 个 + 从级 4 个）。无复位设计保持
9 门结构；有复位时只在低有效 `s/r` 轨上叠加额外门，不改变主从结构。

**内部门先分配、后填输入**（`alloc_gate` 先把 9 个门号占住，再用 `set_gate` 填
连接）。这样 `q` 反馈到 `d`（例如 `q <= !q`）时能解析到本单元的最终输出，而不是
占位值。

### 2. 异步复位作用在低有效 s/r 轨上

只在输出端门控复位不可靠：复位释放后会把锁存器里未清的旧值直接放出来（上电时
交叉耦合环可能随机落在 1）。因此复位直接强制两级锁存器的 `s/r` 轨：

- 复位值为 0：`s = s OR active`，`r = r AND !active`；
- 复位值为 1：`s = s AND !active`，`r = r OR active`。

`active` 由复位信号按有效极性取反得到。这样复位期间两级都被强制到确定值，
释放后不会漏出旧状态。

### 3. 时序网表只用线性布局，并用 `per_row` 折行

`BuildConfig` 新增 `per_row` 字段：线性布局每行放多少个门，`0` 表示不折行。
时序网表按下面的配置依次尝试，第一个布通即采用：

- 单行（`per_row=0`）；
- `per_row = 8 / 12 / 10`，pitch `16×11`；
- `per_row = 7`，pitch `20×13`；
- `per_row = 6`，pitch `24×15`。

折行既缩短反馈线，也避免超过 MCHPRS 默认 512 格 plot。超过 400 格宽的时序板
直接判定为 `TooLarge`，交给折行配置，避免 A\* 在超宽单行上空转。

新增公开入口：

```rust
pub fn build_net(net: &NandNetlist) -> Result<Built, BuildError>
```

`build(&BitDesign)` 内部仍走 `lower_to_nand` 再调用 `build_net`，因此组合与
时序共用同一条物理后端。

### 4. A\* 增加扩展预算

大板上一次失败的 A\* 会把整个状态空间翻一遍，再乘上多轮布局重试会变成分钟级。
路由器给单条路由一个与状态数成比例的扩展预算（`state_count * 4`，下限 20 万），
超过即视为不可达，让外层换布局配置，而不是无限搜索。

### 5. 仓库内逐 tick 仿真

新增 `physical::sim`：把每个 NAND 看成一个延迟单元，按门序号**就地更新**
（Gauss-Seidel），反复推进直到网络稳定。

- 组合网表：设置输入后很快稳定；
- 锁存器 / 触发器：时钟电平控制透明性，稳定点就是锁存状态；
- 反馈环振荡（例如把奇数个反相器首尾相连）：超过上限仍未稳定，报
  `SimError::Unstable`，不假装成功。

就地更新等价于承认「各条走线延迟不完全相等」，避免理想对称延迟下交叉耦合锁存器
永远在 `(0,0)` / `(1,1)` 之间翻转的假振荡。两个反相器首尾相连是**双稳态**而非
振荡；单门环才是振荡。

公开 API：`Simulator::new / set_input / read_output / tick / settle / apply / trace`。

### 6. harness 支持时序序列

spec 的 `case` 新增可选的 `steps` 数组，每个 step 是
`{ inputs, ticks, expect }`。旧的真值表 spec 保持兼容。runner 还支持
`power` / `lit` / `powered` / `block` 四种输出读取，用于物理探针。

每次 paste 前清理「schematic 包围盒 + 6 格边距」：`//paste` 只清剪贴板自身体积，
紧邻的旧方块（例如上一条测试留下的红石块）会继续给新电路供电，造成假失败。

## 验收

| 电路 | 类型 | 逻辑仿真 | MCHPRS | 官方 1.20.4 |
| --- | --- | --- | --- | --- |
| `register1` | 1 位寄存器，异步复位 | PASS | 3/3 PASS | 3/3 PASS |
| `counter1` | 1 位翻转计数器，同步复位（二分频） | PASS | 2/2 PASS | 2/2 PASS |
| `dff_simple` | 无复位 D 触发器 | PASS | 2/2 PASS | 2/2 PASS |
| `reset_rails` | 13 门复位轨诊断 | — | 8/8 PASS | 诊断板，未跑 |

`register1` 覆盖：上升沿捕获、时钟低时保持、异步复位清零、复位释放后保持 0。
`counter1` 在此基础上覆盖自反馈 `q <= ~q`。

## 代价

- DFF 用 9 个 NAND，面积比专用触发器模板大；换来的是完全复用已验证的 NAND 单元
  与路由器，不需要新的物理原语。
- 线性布局 + 折行对大型时序网表仍可能布不通（例如 2 位计数器在贪心 A\* 下反馈线
  过长）。这是当前物理后端的真实边界，写在技术报告里，不夸大。
- 逐 tick 仿真不建模真实红石延迟与竞争，只做逻辑等价回归；最终仍以 harness 为准。

## 影响

- `crates/core/src/physical/build.rs`：`NandNetlist.sequential`、`materialize_dff`、
  `reset_rails`、`build_net`、`BuildConfig.per_row`、A\* 扩展预算。
- `crates/core/src/physical/sim.rs`：逐 tick 仿真器与波形导出。
- `crates/core/examples/physical_from_dsl.rs`：DSL → schem + spec；时序设计只导出
  端口坐标，序列用例由专用 spec 填充。
- `crates/cli/src/main.rs`：新增 `redforge physical` 命令，输出真实红石 `.schem`
  并做规模 / 高度 / 版本边界检查。
- `examples/dff_simple.rf`、`examples/register1.rf`、`examples/counter1.rf`、
  `examples/reset_rails.rf`：M4 时序验收用例。
- harness：`run_spec.js` / `vanilla/run_vanilla_spec.js` 支持 `steps`；
  `specs/register1.json`、`specs/counter1.json`、`specs/reset_rails.json`。
