# M4 技术报告：真实 DFF、时序网表与逐 tick 仿真

- 版本：`v0.2.0-m4`
- 日期：2026-12-06
- 前置：M3-c 组合逻辑自动生成（ADR-0005 / M3-c 技术报告）

## 1. 概览

M3-c 之前，物理后端只支持组合逻辑：DSL → 位级展开 → NAND 降级 → 自动布局布线，
三块组合板在官方 1.20.4 上全部正确。M4 补上了时序电路：

| 能力 | 状态 |
| --- | --- |
| 真实 DFF 物理单元（NAND 主从门控 D 锁存器，9 门） | ✅ |
| 异步复位作用在两级低有效 `s/r` 轨 | ✅ |
| `build` 接受含反馈环的时序网表（`build_net`） | ✅ |
| 线性布局 + `per_row` 折行，缩短反馈线 | ✅ |
| 仓库内逐 tick 仿真（`physical::sim`） | ✅ |
| 1 位寄存器 `register1`（异步复位）物理验收 | ✅ MCHPRS 3/3 |
| 1 位翻转计数器 `counter1`（同步复位）物理验收 | ✅ MCHPRS 2/2 |
| 复位轨诊断板 `reset_rails` 物理验收 | ✅ MCHPRS 8/8 |
| CLI `redforge physical` 真实红石导出 + 边界检查 | ✅ |
| 2 位计数器 / 异步复位 + 自反馈 | ✅ v1.0 阶段 2 修复，见 §7.1/§7.2 与 ADR-0012 |

## 2. 物理 DFF：NAND 主从门控 D 锁存器

每个 DFF 展开成两级门控 D 锁存器，每级 4 个 NAND，外加 1 个 `!clk` 反相器：

```text
s  = NAND(d, en)      // 低有效置位
r  = NAND(s, en)      // 低有效复位；en=1 时 r = d
q  = NAND(s, qb)
qb = NAND(r, q)
```

- `en=1`：`(s,r) = (!d, d)`，锁存器跟随输入；
- `en=0`：`s = r = 1`，交叉耦合环保持状态；
- 主级用 `!clk`、从级用 `clk`，上升沿把主级锁存值送入从级。

单 DFF 共 9 个 NAND。与手写模板相比，这个结构完全复用已验证的 NAND 单元与路由器，
不需要新的物理原语。

**内部门先分配门号、后填连接。** `alloc_gate` 先占住 9 个门号，再用 `set_gate`
填输入；这样 `q <= !q` 这类自反馈在解析 `d` 时能拿到本单元的最终输出 `q_s`，
而不是占位值。

## 3. 异步复位：作用在低有效 s/r 轨上

只在输出端门控复位不可靠：复位释放后会把锁存器里未清的旧值放出来（上电时交叉
耦合环可能随机落在 1）。因此复位直接强制两级锁存器的 `s/r` 轨：

```text
复位值 0：s = s OR active,  r = r AND !active
复位值 1：s = s AND !active, r = r OR active
```

`active` 由复位信号按有效极性取反得到。这样复位期间两级都停在确定值，释放后不会
漏出旧状态。

## 4. 时序网表构建

### 4.1 线性布局 + per_row 折行

时序网表含反馈环，没有拓扑序，不能按逻辑层分列。`BuildConfig` 新增 `per_row`
（线性布局每行几个门，`0` 表示不折行），按以下顺序尝试：

| 配置 | pitch | per_row |
| --- | --- | --- |
| 单行 | 16×11 | 0 |
| 折行 | 16×11 | 8 / 12 / 10 |
| 加宽 | 20×13 | 7 |
| 更宽 | 24×15 | 6 |

折行既缩短反馈线，也避免超过 MCHPRS 默认 512 格 plot。超过 400 格宽的时序板直接
判定 `TooLarge`，交给折行配置。

### 4.2 公开入口

```rust
pub fn build_net(net: &NandNetlist) -> Result<Built, BuildError>
```

`build(&BitDesign)` 内部仍走 `lower_to_nand` 再调用 `build_net`，组合与时序共用同
一条物理后端。

### 4.3 A* 扩展预算

大板上一次失败的 A* 会把状态空间翻一遍，乘上多轮布局重试会变成分钟级。路由器给
单条路由一个与状态数成比例的扩展预算（`state_count × 4`，下限 20 万），超过即视为
不可达，让外层换布局配置。这个预算必须留有足够余量：早期把时序重试轮数从 24 降到
8，直接让 `register1` 在第 9 轮才布通的布局失败；已恢复为 24 轮。

## 5. 仓库内逐 tick 仿真

`physical::sim` 把每个 NAND 看成一个延迟单元，按门序号**就地更新**
（Gauss-Seidel），反复推进直到稳定：

- 组合网表：设置输入后很快稳定；
- 锁存器 / 触发器：时钟电平控制透明性，稳定点就是锁存状态；
- 反馈环振荡（例如单门首尾相连）：超过上限仍未稳定，报 `SimError::Unstable`。

就地更新等价于承认「各条走线延迟不完全相等」，避免理想对称延迟下交叉耦合锁存器
永远在 `(0,0)` / `(1,1)` 之间翻转的假振荡。两个反相器首尾相连是**双稳态**而非振荡。

公开 API：`Simulator::new / set_input / read_output / tick / settle / apply / trace`。
仿真在开发阶段被用来快速确认 `register1`、`counter1` 的逻辑行为，再交给 Minecraft
做最终裁决。

## 6. 物理验收

### 6.1 register1：1 位寄存器（异步复位）

DSL：

```verilog
always @(posedge clk or negedge rst_n) {
  if (!rst_n) r <= 1'b0;
  else r <= d;
}
```

`register1` 板 175×4×24。MCHPRS `specs/register1.json` 用 3 个序列用例覆盖：

1. 复位后上升沿捕获 1，时钟低时保持，下一个上升沿捕获 0；
2. 复位期间改变 D，释放后仍为 0；
3. 时钟低时反复改变 D 不影响输出。

结果：**3/3 PASS**。

### 6.2 counter1：1 位翻转计数器（同步复位）

DSL：

```verilog
always @(posedge clk) {
  if (rst) r <= 1'b0;
  else    r <= ~r;
}
```

同步复位把复位折叠进下一状态计算，物理上只用最简 9 门 DFF + 一个 mux，不需要
异步复位轨。这也是自反馈 `q <= ~q` 的最小完整用例。

`counter1` 板 223×4×17，13 个 NAND。MCHPRS `specs/counter1.json` 的 2 个序列用例覆盖：

1. 同步复位到 0，之后每个上升沿翻转（0→1→0→1）；
2. 同步复位只在上升沿生效：`rst` 拉高但时钟不动时输出保持，
   下一个上升沿才清零。

结果：**2/2 PASS**。

### 6.3 reset_rails：13 门复位轨诊断板

`reset_rails` 直接验证 `s_in = s | ~rst_n`、`r_in = r & rst_n` 两条复位轨的物理
行为：`rst_n=0` 时 `s_in` 必为 1、`r_in` 必为 0。板 223×4×13，2197 方块，
MCHPRS 8/8 PASS。它是在调试 `register1` 复位丢失时沉淀下来的诊断电路。

### 6.4 汇总

| 电路 | 尺寸（X×Y×Z） | 方块 | NAND | MCHPRS | 官方 1.20.4 |
| --- | --- | --- | --- | --- | --- |
| `register1` | 175×4×24 | 3212 | 19 | 3/3 | **3/3** |
| `counter1` | 223×4×17 | 2495 | 13 | 2/2 | **2/2** |
| `dff_simple` | 159×4×13 | 1207 | 9 | 2/2 | **2/2** |
| `reset_rails` | 223×4×13 | 2197 | 13 | 8/8 | 诊断板，不在官方验收范围 |

## 7. 已知限制（如实标注）

> v1.0 阶段 2 更新（2026-12-27）：下面两条 M4 时期记录的布线边界已修复，详见
> [ADR-0012](adr/0012-routing-boundary-fixes.md)。修复包含两部分：常量网络拥有
> 独立源夹具（不再和 `Input(0)` 共用 `(2, 2)`），以及时序网表在正常独占路由与
> 拆线重布全部失败后进入协商式（PathFinder）兜底。`async_toggle_cells`、2 位
> 异步复位计数器 `examples/counter2_async.rf` 与 `password_lock` 均已布通并通过
> `PhysicalGrid::verify()`；既有示例几何与九份点阵屏基线逐字节不变。保留原文
> 作为历史记录。

### 7.1 异步复位 + 自反馈的复位轨可能布出短路

一个带异步复位的翻转计数器（`always @(posedge clk or negedge rst_n) ... r <= ~r`）
在逻辑仿真中正确，但在 `per_row=12` 的线性布局上，离线连通性审计发现复位轨网络
与相邻门输出被短接；实测 MCHPRS 上复位期间 `q` 恒为 1、复位释放后才变 0，行为与
逻辑不符。

根因是：异步复位需要在两级锁存器的低有效 `s/r` 轨上做多汇点扇出，叠加 `q` 的
自反馈长线后，贪心 A* 在拥挤的线性板上容易把某条复位轨走线绕进相邻单元内部。
`register1`（无自反馈）与 `counter1`（同步复位、无复位轨）都不触发这个问题。

当前的处理是**用同步复位计数器验收**，并在文档中明确这个边界，而不是把它藏起来。
后续方向：给复位轨单独预留走线通道，或对多汇点高扇出网络改用非贪心布线。
（v1.0 阶段 2 已用「常量源独立夹具 + 时序协商兜底」修复该边界；尚无独立复位轨
通道，协商兜底单次耗时可达数十秒。）

### 7.2 2 位计数器在贪心 A* 下布不通

2 位计数器（2 个 DFF + 组合逻辑）的所有布局配置都在某条长反馈网络上失败。这是
当前线性布局 + 贪心 A* 的真实规模边界，不是逻辑错误（逻辑仿真通过）。已在示例
中移除该未布通电路，避免用户误用。（v1.0 阶段 2 起 2 位异步计数器可通过协商
兜底布通，示例恢复为 `examples/counter2_async.rf`；协商兜底仍受 `area ≤ 80 000`
与 150 轮迭代上限约束。）

### 7.3 官方 1.20.4 复跑

MCHPRS 只是快速 oracle。官方 1.20.4 服务端的复跑结果记录在 §8；未复跑的项明确
标为「待复跑」，不冒充已通过。

## 8. 官方 1.20.4 验收

MCHPRS 只是快速 oracle。发布前用 `vanilla/run_vanilla_spec.js` 在**官方 Minecraft
1.20.4 服务端**（Java 21、flat 世界、`online-mode=false`、RCON 25575）上复跑了 M4
的时序电路，电路全部放在 y=-60 的干净基座上，每个用例前用 `/fill air` 清空包围盒。

| 电路 | 基座 | 结果 |
| --- | --- | --- |
| `register1`（异步复位寄存器） | 3000,-60,3000 | **PASS 3/3** |
| `counter1`（同步复位翻转计数器） | 4000,-60,4000 | **PASS 2/2** |
| `dff_simple`（无复位 DFF，上升沿捕获/保持） | 5000,-60,5000 | **PASS 2/2** |

官方结果是**逐边沿**跑出来的，不是真值表：每个 `step` 只改它提到的输入，推进固定
tick 数，再读输出。例如 `register1` 的官方日志包含：

```text
[step] #0.3 {"clk[0]":true}  -> {"q[0]":true}    # 上升沿捕获 1
[step] #0.4 {"clk[0]":false,"d[0]":false} -> {"q[0]":true}  # 时钟低保持
[step] #1.4 {"rst_n[0]":false} -> {"q[0]":false}  # 异步复位立即清零
[result] PASS 3/3
```

`reset_rails` 是调试期沉淀的诊断板，只在 MCHPRS 上跑（8/8），不计入官方验收。
`dff_simple` 早期版本的 `.schem` 是在布线修复前生成的，官方复跑暴露了陈旧布局问题；
用当前编译器重新生成（159×4×13）后官方 2/2 通过。这也是发布前重新生成所有验收
`.schem` 的原因：**验收对象必须是当前代码的真实输出**。

官方复跑命令：

```powershell
node vanilla\run_vanilla_spec.js specs\register1.json --base 3000,-60,3000
node vanilla\run_vanilla_spec.js specs\counter1.json  --base 4000,-60,4000
node vanilla\run_vanilla_spec.js specs\dff_simple.json --base 5000,-60,5000
```

## 9. CLI：`redforge physical`

新增命令，把 DSL 直接编译成**可运行的真实红石 `.schem`**：

```powershell
redforge physical examples/counter1.rf -o counter1.schem
```

输出：模块名、位级门数、NAND 门数、触发器数、是否时序网表、物理尺寸、方块总数、
输入/输出数，并做三类边界检查：

- **规模**：板面超过 MCHPRS 默认 512 格 plot 时警告；
- **高度**：超过原版世界上限 256 时报错；
- **版本**：打印 Sponge v3 / DataVersion 3465（1.20.x 可加载）。

布线阶段会先打印门数与提示、结束后打印耗时；大板需要几十秒到几分钟，没有进度行
很容易被误认为卡死（这是实际收到的反馈）。

时间戳固定，同一份 DSL 每次导出字节完全一致。与 `redforge export` 的区别：
`export` 输出「标准单元占位方块」的结构可视化，`physical` 输出真实红石电路。

## 10. 未来规划：图形工作台，然后是 MCP 连 AI

M4 之后先补可用性，再补 AI 集成：

- **M5（进行中）图形工作台**：`redforge gui` 启动本地 Web 面板，提供编辑器、
  诊断跳转、统计和真实布局预览。架构取舍见
  [ADR-0007](adr/0007-local-web-studio.md)，当前进展见
  [M5-a 技术报告](technical-report-m5a.md)。
- **M6 MCP Server + AI 面板**：把整条流水线暴露为 **MCP 工具**，让 AI 能直接：
  - 读 / 写 `.rf` DSL，调用编译与诊断，拿到结构化错误；
  - 触发技术映射、物理布局布线、`.schem` 导出；
  - 调用 harness 跑 MCHPRS 与官方 1.20.4 验收，并把失败波形 / 真值表回传给 AI；
  - 让 AI 根据诊断自动修复 DSL，形成「写代码 → 物理验证 → 自动修正」闭环。

先做工作台而不是直接做 MCP，是因为编译器、布局器和导出器已经稳定，缺的是人机
闭环；工作台跑通后，MCP 工具可以直接复用同一批后端函数和 JSON 结构。

这是本项目「AI 辅助建设」路线的下一步：不只是 AI 帮人写代码，而是把 Minecraft
红石这种「代码与物理世界强耦合」的领域，做成 AI 可以闭环验证的工程对象。

## 11. 复现

```powershell
# 质量门禁
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# 生成时序电路
cargo run -p redforge-core --example physical_from_dsl -- examples/register1.rf `
  ..\redstone-harness\schems\register1.schem ..\redstone-harness\specs\register1.json
cargo run -p redforge-core --example physical_from_dsl -- examples/counter1.rf `
  ..\redstone-harness\schems\counter1.schem ..\redstone-harness\specs\counter1.json

# MCHPRS 快速回归
cd ..\redstone-harness
node run_spec.js specs/register1.json
node run_spec.js specs/counter1.json
node run_spec.js specs/reset_rails.json

# 官方 1.20.4 最终裁决（先启动 1.20.4/server/server.jar）
node vanilla\run_vanilla_spec.js specs\register1.json  --base 3000,-60,3000
node vanilla\run_vanilla_spec.js specs\counter1.json   --base 4000,-60,4000
```

> 注：`physical_from_dsl` 对时序设计只导出端口坐标，`cases` 留空；序列用例由
> `specs/register1.json`、`specs/counter1.json` 手工维护（步骤来自逻辑仿真与实测）。
