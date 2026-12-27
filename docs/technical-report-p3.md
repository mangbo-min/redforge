# P3 技术报告：4×4 / 8×8 / 16×16 点阵屏（帧缓冲 + 扫描显示控制器）

- 日期：2026-12-23（8×8 扩展：2026-12-26）
- 相关：[ADR-0010](adr/0010-dot-matrix.md)、[M5-a 技术报告 §4.4 / §7](technical-report-m5a.md)

> English summary: P3 is an independent monochrome display subsystem. The host
> writes the frame buffer only through `clk/rst/we + addr/data`, while the
> display controller scans rows and drives the redstone lamps. The accepted
> 4×4 MVP uses 16 repeater-latch pixel tiles and a 2-bit Johnson scan counter
> (35 nets, 143×4×167, 10 781 blocks, 200 ticks per spec step). The 8×8
> extension reuses the proven 16×16 split floorplan core with a 3-bit
> synchronous binary scan counter, low-pair 2→4 row/write predecoders, and
> high-bit `disp_en` gating (55 standard gates + 3 DFFs, 104 nets,
> 271×4×341, 34 617 blocks, 14 inputs, 64 lamps, 400 ticks per spec step).
> The 16×16
> extension reuses the same tiles with a 4-bit synchronous binary counter,
> two-stage 2→4 row/write predecoders, and 139 gates + 4 DFFs (166 nets,
> 334×4×405, 71 624 blocks, 23 inputs, 256 lamps, 400 ticks per spec step).
> To cut routed delay, the pixel array is split into top/bottom and left/right
> halves around a central controller band, each row has local display/write
> row-select NANDs in the central corridor, data levers sit above their
> columns, and control/address levers sit in the central gap. Because the
> binary counter can flip several bits at once, display latches are blanked by
> `disp_en` (a 14-stage inverter chain gating `hi{k}_g`) while the DFF `lock_b`
> path goes through a 4-inverter delay buffer. `rst` clears only the scan phase;
> the 8×8 and 16×16 specs begin each case with an explicit 43-/84-step bus clear
> so acceptance is independent of hot-paste latch contents. All boards export
> Sponge `.schem`, Litematica `.litematic`, and harness timing specs. Final
> verdict: MCHPRS and official 1.20.4 both pass 2/2 for all three sizes; the
> 8×8 and 16×16 specs run at 400 ticks per step (down from 800 for 16×16).

## 1. 目标与范围

P3 点阵屏是独立项目，要求自带帧缓冲/显存，主电路只通过写总线改显存，
扫描刷新和红石灯驱动由显示控制器负责（`docs/technical-report-m5a.md` §4.4、§7）。

本次交付三个尺寸，共用同一套像素瓦片、写总线时序和协商式布线：

- **4×4 单色（已验收 MVP）**，1 位/像素，16 盏红石灯；
  - 端口：`clk`、`rst`、`we`、`addr[1:0]`、`data[3:0]`，共 9 个拉杆；
  - 显存 4 行 × 4 位，`we=1` 时 `addr` 选中的行对 `data` 透明，`we=0` 锁存；
  - 2 位 Johnson 计数器在 `clk` 上升沿按 `0→1→2→3→0` 扫描；
  - `rst=1` 的 `clk` 上升沿把扫描计数器同步清零到 `row0`。
- **8×8 单色（第 3 项扩展）**，1 位/像素，64 盏红石灯；
  - 端口：`clk`、`rst`、`we`、`addr[2:0]`、`data[7:0]`，共 14 个拉杆；
  - 显存与显示锁存均为 8 行 × 8 位；3 位同步二进制计数器 + 低两位 2→4
    行/写预译码 + 最高位 `disp_en` / `we` 门控；
  - 复用 16×16 分半低延迟布局核心与 14 级消隐链，每步 400 tick。
- **16×16 单色**，1 位/像素，256 盏红石灯；
  - 端口：`clk`、`rst`、`we`、`addr[3:0]`、`data[15:0]`，共 23 个拉杆；
  - 显存 16 行 × 16 位，加独立显示锁存阵列；
  - 4 位同步二进制计数器 + 两级 2→4 行/写预译码，扫描 16 行；
  - 显示消隐链避免二进制计数器多位翻转时的译码毛刺；
  - 同样的同步 `rst` 清零到 `row0`。

不在范围内：32×32 及以上更大阵列、灰度/彩色、通用显存编译器。点阵屏作为独立面板
接入 CLI / MCP / Studio（§4.6），不依赖 DSL 画布；更多尺寸与通用显存留给后续里程碑，
见 §6。DSL 的 unpacked 数组与动态位索引已在 P3 第 6 项独立补齐，但本文的点阵模块仍
不依赖它们。

## 2. 硬件结构

### 2.1 像素瓦片

4×4 的 16 个像素按 `(x, z) = (40 + 16·col, 16 + 16·row)` 摆放。16×16 的
256 个像素按上下/左右各分半摆放：行 `r<8` 时 `z = 16 + 16·r`、`r≥8` 时
`z = 286 + 16·(r-8)`；列 `c<8` 时 `x = 24 + 16·c`、`c≥8` 时
`x = 216 + 16·(c-8)`；上下两半之间是控制器带，左右两半之间留 64 格中央通道。
每个瓦片是一个中继器锁存双级单元：

```text
行 r / 列 c 的锚点 (ax, az)：

  lock_v(ax, az-2)   北侧锁存中继器 (ax, az-1)
          │                    │
  d_v(ax-1, az) ── 显存主中继器 (ax, az) ── shared(ax+1, az) ── 显示主中继器 (ax+2, az) ── q_d(ax+3, az) ── 灯前中继器 (ax+4, az) ── 灯 (ax+5, az)
                                                                          │
                                                                   南侧锁存中继器 (ax+2, az+1)
                                                                          │
                                                                     lock_d(ax+2, az+2)
```

- 显存/显示主中继器都朝西（输入在西、输出在东）；北侧/南侧中继器分别指向
  主中继器侧面，构成高电平锁定；
- `lock_v[r]=0` 时第 `r` 行显存透明；`lock_d[r]=0` 时第 `r` 行显示锁存透明；
- 灯前固定有中继器：带换层形状的红石线不会点亮旁边的红石灯；
- 每个瓦片只把 `d_v`、`lock_v`、`lock_d` 作为布线终点，输出经灯前中继器
  直接驱动灯，不进入全局布线网络。

### 2.2 4×4 扫描控制器

- 两个中继器主从 DFF：`dff0` 在 `(24,104)` 输出 `q0`，`dff1` 在 `(44,104)`
  输出 `q1`；
- 下次状态：`q0' = !q1`（经 NOT 得 `nq1`），`q1' = q0`；Johnson 状态与选中行：
  `00 → row0`、`01 → row1`、`11 → row2`、`10 → row3`；
- 四路 NAND 在 `z=122` 产生 `lock_d[r] = !(row == r 选中)`：
  - `lock_d0 = NAND(nq1, nq0)`
  - `lock_d1 = NAND(nq1, q0)`
  - `lock_d2 = NAND(q1, q0)`
  - `lock_d3 = NAND(q1, nq0)`
- 写地址译码：两个 NOT 得 `!addr[0..1]`，四个 AND 在 `z=146` 译码
  `dec[r] = (addr == r)`，四个 NAND 在 `z=162` 产生
  `lock_v[r] = !(we & dec[r])`。

4×4 产物几何：

| 项目 | 数值 |
| --- | --- |
| 板面尺寸 | 143 × 4 × 167 |
| 方块数 | 10 781 |
| 布线网络数 | 35 |
| 端口位 | 9 输入（拉杆）/ 16 输出（灯） |
| 刻意锁定中继器坐标 | 72（16 像素瓦片 × 4 + 2 DFF × 4），锁定主中继器 36 台 |

### 2.3 16×16 扫描控制器与写译码

- 4 位同步二进制计数器由 4 个中继器主从 DFF 组成：
  `q1' = q1 xor q0`、`q2' = q2 xor (q1&q0)`、`q3' = q3 xor (q2&q1&q0)`，
  每个 XOR 用 4 个 NAND；`rst` 经 `nrst` 与各 D 输入相与，在 `clk` 上升沿
  同步清零到 `row0`。
- 16 路行选通 `lock_d` 用两级预译码：低两位 `lo0..3`（`q10 = q1&q0`
  复用为 `lo3`）、高两位 `hi0..3`；每行在中央通道放两个局部显示行选通门
  `lock_dl[r]` / `lock_dr[r] = NAND(hi_g[r/4], lo[r%4])`，分别驱动左右半行
  各 8 个像素。写地址同样对 `addr[3:0]` 做 2→4 预译码：先
  `we_hi[k] = AND(we, ahi[k])`，再由每行中央通道的两个局部写入门
  `lock_vl[r]` / `lock_vr[r] = NAND(we_hi[r/4], alo[r%4])` 驱动左右半行。
- 低延迟平面布局：像素按上下/左右分半，4 个 DFF 在中央带顶部
  `z=146`，控制器门集中在 `z≈156..250`；每行中央通道依次放
  `lock_dl/lock_vl/lock_vr/lock_dr`，四路 `hi{k}_g` 门按四个四分之一区的
  z 中心放在通道右沿；16 个数据拉杆放在各列正上方 `z=136`，控制/地址
  拉杆放在中央空隙 `x=138..210, z=136`。
- 共 4 个 DFF、139 个标准逻辑门（NAND/AND/NOT）、166 条布线网络。

16×16 产物几何与规格：

| 项目 | 数值 |
| --- | --- |
| 板面尺寸 | 334 × 4 × 405 |
| 方块数 | 71 624 |
| 布线网络数 | 166 |
| 端口位 | 23 输入（拉杆）/ 256 输出（灯） |
| 刻意锁定中继器坐标 | 1040（256 像素瓦片 × 4 + 4 DFF × 4） |
| release 构建耗时 | 约 17 秒（协商路由 9 轮收敛） |
| 验收步长 | 400 tick/步（见 §3.7） |

**8×8 扫描控制器与几何**

- 3 位同步二进制计数器由 3 个中继器主从 DFF 组成：`q1' = q1 xor q0`、
  `q2' = q2 xor (q1&q0)`，每个 XOR 用 4 个 NAND；`rst` 经 `nrst` 与各 D 输入
  相与，在 `clk` 上升沿同步清零到 `row0`。`q10 = q1&q0` 同时作为低两位预译码
  `lo3` 与 bit2 进位，复用同一个 AND 门。
- 行选通仍按上下/左右分半：`lo0..lo2/q10` 为低两位 2→4 预译码；最高位直接
  用 `q2` / `nq2` 经 `disp_en` 门控为 `hi0_g` / `hi1_g`（上半 4 行 / 下半 4 行），
  省去 16×16 的高位预译码 AND 门；每行中央通道仍放 `lock_dl/lock_dr` 与
  `lock_vl/lock_vr` 四个局部 NAND（`lock_d* = NAND(hi_g[r/4], lo[r%4])`）。
- 写地址对 `addr[2:0]` 反相后，低两位 2→4 预译码为 `alo0..3`，最高位与 `we`
  门控为 `we_hi0/1 = AND(we, na2/a2)`，再经每行局部写入 NAND 驱动左右半行。
- 阵列与布局直接复用 16×16 已验证核心：只取 16×16 的上半前 4 行（`z=16..64`）、
  下半前 4 行（`z=286..334`）与左右各前 4 列（`x=24..72` / `216..264`），
  像素瓦片重合于 16×16 网格子集；DFF、选通链、14 级消隐链、预译码门位置与
  16×16 一致，因此构建更快且最坏走线不更远。每步预算确定为 400 tick。
- 共 3 个 DFF、55 个标准逻辑门、104 条布线网络。8×8 产物几何：

| 项目 | 数值 |
| --- | --- |
| 板面尺寸 | 271 × 4 × 341 |
| 方块数 | 34 617 |
| 布线网络数 | 104 |
| 端口位 | 14 输入（拉杆）/ 64 输出（灯） |
| 刻意锁定中继器坐标 | 268（64 像素瓦片 × 4 + 3 DFF × 4） |
| release 构建耗时 | 约 7 秒 |
| 验收步长 | 400 tick/步 |

### 2.4 16×16 协商布线适配

16×16 的 256 个瓦片和 166 条网络比 4×4 密集得多，直接复用 M5-b 协商式
PathFinder 的同时做了几项等价加速：

- 多目标树按“离源点由近到远”接汇点，避免先奔远点的支路贴住近处引脚、
  把尚未连接的引脚封死；协商重布用只读规划接口
  `route_tree_planned_readonly`，不逐网络克隆整块基础网格；
- `PhysicalGrid` 增加 `DenseLookup` 稠密查找缓存（超过 16M 格自动退回稀疏表）；
- 协商期用 `GridView` 把当前网络的少量新方块叠在只读基础网格上；
- A* 用父链光晕戳记代替逐格回溯，单次扩展 O(1) 判定贴邻；距离/父指针数组
  按网络复用，只清理本轮触碰过的状态，避免为上千汇点反复分配清零。

## 3. 实现中的关键问题与处理

### 3.1 主从中继器 DFF 的下降沿竞争与选通脉冲

最初从级锁存脚直接接 `nclk = !clk`。探针在 MCHPRS 中观察到：`clk` 上升沿
`q` 正确更新，但 `clk` 下降沿时主级先直接打开、`!clk` 经反相门延迟后才锁住
从级，重叠窗口里主级新值穿过从级，q 在下降沿跳变，Johnson 序列错乱。

现在从级锁存脚接 `lock_b = !strobe`，其中：

```text
nclk  = !clk
dly1  = !nclk      （延迟后的 clk）
dly2  = !dly1      （延迟后的 !clk）
strobe = clk & dly2
lock_b = !strobe   （低电平透明）
```

- `clk=0` 稳态时 `dly2=1`、`strobe=0`、`lock_b=1`，从级锁闭；
- `clk` 上升沿先锁住主级；`dly2` 尚未翻低前 `strobe` 为高，从级短暂透明，
  把主级旧值送入从级；
- `dly2` 翻低后 `strobe=0`、`lock_b=1`，从级重新冻结，直到 `clk` 下降沿
  始终锁闭；下降沿主级打开时不再穿透。

注意这些门不是理想零延迟：`nclk/dly1/dly2/strobe/lock_b` 都是真实布线网络，
官方 1.20.4 实测从 `clk` 上升沿到 `q` 更新约 40–60 tick，选通脉冲宽度也由
这段布线延迟决定。因此时钟高电平必须长于选通脉冲（spec 每步用数百 tick），
让脉冲在下降沿前结束。

16×16 中 4 个 DFF 的 `lock_b` 不是直接用 `lock_b_sig`，而是再经过
`lock_b_b1..b4` 四级反相缓冲（偶数级保持极性、增加延迟），保证显示消隐
`disp_en` 先于任何计数位翻转生效，避免两条路径赛跑。

### 3.2 16×16 二进制计数器译码毛刺与显示消隐

4 位二进制计数器在 `0111→1000` 等跳变中可能同时翻多位，组合译码会在过渡
瞬间短暂选中别的行，使那一行的显示锁存提前透明并锁存旧显存内容（MCHPRS
首轮在 `step #0.54` 观察到 `row3` 提前点亮）。直接把 `hi` 与 `lock_b_sig`
相与仍不够：`lock_b_sig` 释放早于两级预译码稳定，中间版本在 `step #0.66`
仍失败。最终方案分两层：

- **DFF 侧延迟**：如 §3.1，`lock_b_sig` 经 `lock_b_b1..b4` 驱动 4 个 DFF，
  让消隐先建立；
- **显示侧展宽消隐**：用 `dly3..dly16` 共 14 级反相链把选通脉冲展宽为
  `disp_strobe = clk & dly16`，取反得 `disp_en = !disp_strobe`。
  `disp_en=0` 期间四路 `hi{k}_g = AND(hi{k}, disp_en)` 全为 0，
  `lock_d[15:0]` 全为 1（所有显示锁存强制锁闭）；等计数器各比特和两级预译码
  稳定后 `disp_en` 才释放，打开被选中的那一行。`hi{k}_g` 放在 `hi` 预译码
  正下方、紧邻 `lock_d`，避免新增长线加剧协商布线拥塞。

该修复使同一份 16×16 物理板从 MCHPRS 失败变为在 MCHPRS 与官方 1.20.4
双用例时序 spec 全部通过。

### 3.3 上电/热粘贴瞬态与同步复位

粘贴瞬态会影响中继器锁存器的初始相位（4×4 实测计数器可能停在 `11`）。
`rst` 同步门控 D 输入：4×4 为 `d0 = nrst & nq1`、`d1 = nrst & q0`；16×16 为
`q0` 取反经 `nrst`、`xor` 结果经 `nrst` 门控。`rst=1` 的 `clk` 上升沿把计数器
清零到 `row0`。

注意 `rst` **只清扫描计数器相位，不清显存和显示锁存**。4×4 spec 依赖新粘贴
后锁存全 0，第一步断言全灭；16×16 在大板上热粘贴（服务器冻结 tick 时重放
方块）时，放置瞬态可能让写译码/显示锁存保留任意帧，实测官方首轮出现 34 盏
灯在清零前已亮。为此 16×16 spec 每个用例在正式断言前增加 84 步初始化：

1. 同步复位扫描计数器到 `row0`（4 步）；
2. 按写总线时序 `we=0 放地址/数据 → we=1 写入 → we=0 锁存` 把 16 行显存
   全部写 0（16 × 3 步）；
3. 连续 16 个 `clk` 脉冲扫描完整一圈，让每一行显示锁存都刷新为 0；
4. 最后一步检查组内全部 256 盏灯为灭。

初始化第 1–83 步使用空 `expect` 对象（不检查旧帧），第 84 步检查全灭，
之后才进入原有的 `rst` 和测试步骤。4×4 spec 不调用该流程，已验收的 4×4
`.schem` / spec / `.litematic` 均保持原字节不变。

### 3.4 电平透明显存的写总线时序

显存锁存是电平透明的。若 `we=1` 期间同时改地址和数据，旧行在锁定信号完全
生效前可能短暂透明而误写。约定每次写周期：

1. `we=0` 时更新 `addr/data`；
2. `we=1` 写入；
3. `we=0` 锁存。

硬件没有内部写脉冲整形，`we=1` 期间 `addr/data` 必须保持稳定；相邻两次写之间
还要留出足够时间让上一行的 `lock_v` 经布线真正回升。spec 的软件参考模型与
真实激励都按这个顺序生成；用例 2 专门验证 `we=0` 时总线变化不写入任何行。
16×16 的显示清零初始化也走同一套写总线时序，间接验证了写路径能覆盖全部
16 行。

### 3.5 锁定白名单与逐网络连通性复核

普通板中中继器侧向锁定仍是构建错误。点阵屏新增
`PhysicalGrid::verify_with_allowed_locks(&BTreeSet<BlockPos>)`，只放行阵列中
刻意登记的坐标（4×4 为 72 个，16×16 为 1040 个）；其他位置出现锁定仍报
`PhysicalError::LockedRepeater`。物理单测同时验证白名单内忽略、白名单外仍
报错。

组合板的全局 `audit_nets` 会把中继器输入/输出两侧并成一个分量，不适用于
含存储锁存的点阵屏；这里按每个网络自己的线格集合做真实红石连通性检查
（同层红石线、中继器轴向、斜向换层支撑），再叠加物理结构自检。

### 3.6 协商式布线与连通性复核

- 像素引脚密集，直接复用 M5-b 的协商式 PathFinder
  （`route_tree_checked` / `insert_tree_repeaters_acyclic` /
  `state_conflicts_with_other`），保留 `MAX_ITERATIONS=150` 与
  `DotMatrixError::NotConverged`；
- 物化后的网格必须先通过连通性与白名单物理自检，否则继续协商重布；
- 16×16 的加速适配见 §2.4，语义与 4×4 相同。

### 3.7 延迟预算与验收步长

延迟是真实布线延迟，而不是软件模型时序：

- **4×4**：首轮官方 1.20.4 验收在 `TICKS=100` 下报 0/2，失败点都在
  `row2/col0` 的灯。逐节点探针（显存锁存、显示锁存、行锁定中继器）确认写入
  和扫描都正确，只是 `clk` 上升沿后约 40–60 tick 计数器才更新，再过约 40 tick
  `lock_d2` 才到达最远的 `row2/col0` 像素，整条链路最坏接近 120 tick。把每步
  提到 200 tick（留约 80 tick 余量）后，同一块板无需改动几何就通过 MCHPRS 与
  官方 1.20.4。
- **16×16 旧布局**：加入 14 级消隐反相链且板面约 300 格宽，最远像素稳定时间
  显著超过 200 tick。MCHPRS 在 200 tick/步时 case0 `step #0.52` 仅 `row1`
  最右端 `c8/c11/c14` 三像素未亮；400 tick/步时 MCHPRS 通过，但官方 1.20.4
  在 400 tick/步时 `step #0.52` 仍有 `row1` 最右端 5 个像素
  `c2/c5/c8/c11/c14` 未更新。旧布局把每步提到 800 tick/步后才通过官方
  1.20.4 全量 2 个用例 301 步。
- **16×16 低延迟布局**：诊断旧布局走线发现关键延迟集中在三处：显示/写入行
  选通门都挤在控制器带，`lock_d` 最远约 600 格、`lock_v` 约 660 格；数据
  拉杆集中在左上，`in:data[*]` 跨满整板；`hi{k}_g` 也远离部分像素行。重排为
  上下/左右分半像素 + 中间控制器带 + 每行中央通道四个局部行译码门（显示
  左/右、写入左/右），数据拉杆放到各列正上方，控制/地址拉杆放到中央空隙，
  并在四个四分之一区 z 中心就地放 `hi{k}_g`。布线诊断显示 `lock_d` 降到
  约 150–170 格、`lock_v` 约 150–190 格、`in:data[*]` 约 280–330 格、
  `disp_en` 约 270 格，400 tick/步下 MCHPRS 与官方 1.20.4 均 PASS 2/2
  （301 步，0 失败）。

16×16 spec 每步 400 tick，两个用例共 301 步（133 个原有测试步骤 + 2×84 个
初始化步骤）。按默认 20 TPS 直接跑约需 1.7 小时游戏时间；官方验收脚本
`vanilla/run_vanilla_spec.js` 增加可选环境变量 `RF_TICK_RATE`：设置后临时
执行 `/tick rate <n>`，并用 `/time query gametime` 轮询到游戏时间精确前进
`ticks` 再采样，结束时恢复 20 TPS。推进的游戏 tick 序列与 20 TPS 完全一致，
只缩短墙钟时间；不设置时保持原固定 `ticks*50+500 ms` 等待行为（4×4 验收
不受影响）。官方 16×16 全量用 `RF_TICK_RATE=500` 耗时 284.7 秒通过。

另外，官方脚本在清空大板后立即 `kill @e[type=item]`：`/fill ... air replace`
会把数万个红石元件变成掉落物实体，两例重放时堆积的实体曾触发服务器
watchdog（此前一次运行在 case 切换时超时崩溃）。该清理只影响性能，不改变
电路行为。

## 4. 验收

### 4.1 构建与单元测试

- `cargo test --workspace` 包含 `dot_matrix_4x4_builds_and_verifies`：检查 9 个
  输入端口、16 个像素灯位、35 个网络、`143 × 4 × 167`、10 781 方块，并确认
  `build_4x4()` 通过连通性与白名单物理自检；未放行白名单时 `verify()` 报出的
  72 条 `LockedRepeater` 坐标也做断言。
- 16×16 全量构建测试标为 `#[ignore]`，release 下显式运行：
  `cargo test --release -p redforge-core --lib dot_matrix_16x16 -- --ignored`。
  实测约 17 秒通过，断言 23 输入、256 像素、166 网络、`334 × 4 × 405`、
  71 624 方块、1040 个刻意锁定坐标，以及全部 256 个灯位坐标和 23 个拉杆坐标。
- 8×8 全量构建测试同样标为 `#[ignore]`，release 下显式运行：
  `cargo test --release -p redforge-core --lib dot_matrix_8x8 -- --ignored`。
  实测约 7 秒通过，断言 14 输入、64 像素、104 网络、`271 × 4 × 341`、
  34 617 方块、268 个刻意锁定坐标，以及全部 64 个灯位坐标和 14 个拉杆坐标。
- `bridge_demo_exports_litematic` 验证 `PhysicalGrid::to_litematic` 输出 gzip
  NBT 且包含 `Regions` 复合标签。
- 字库测试（默认运行）：`dot_matrix_font` 覆盖 64 字符全集与索引往返、小写折叠、
  字形非空且两两不同、位序 `bit7` 在最左列、8×8 / 16×16 页布局与分页、4×4 与非法
  字符错误；`dot_matrix_spec` 覆盖 `encode_text_for_panel` 校验、8×8 / 16×16 文本
  用例步数（88 / 168）与逐灯期望；`dot_matrix`（CLI）覆盖 `--text` 解析与 `font_json`
  预览。8×8 真实构建并写出文本 spec 的 CLI 测试标为 `#[ignore]`，在 release 下用
  `cargo test --release -p redforge-cli text_spec_appends_font_cases -- --ignored` 运行，
  验证追加用例、`font` 元数据及 `.schem` / `.litematic` 与无文本路径逐字节相同。

### 4.2 harness 时序 spec

- `specs/dot_matrix_4x4.json`（未改动）：9 输入、16 灯输出、2 个多步时序用例
  （31 + 18 步，每步 200 tick）：
  1. **clk 低时写满四行并扫描整帧，再改写单行**；
  2. **`we=0` 时写无效，未扫描到的行等待刷新**。
- `specs/dot_matrix_16x16.json`：23 输入、256 灯输出、2 个用例共 301 步
  （175 + 126；每例前 84 步为显存清零初始化，之后是 91 / 42 步测试），每步
  400 tick。两个用例分别验证：
  1. **clk 低时写满 16 行并扫描整帧，再改写单行**：只有扫描到该行时灯才更新；
  2. **`we=0` 时总线变化无效，写入未被扫描的行只改显存**，扫描到才显示。

  期望值由 `physical::dot_matrix_spec`（示例 `examples/dot_matrix.rs`、CLI、MCP、
  Studio 共用）的软件模型逐步生成：模型按真实语义维护
  显存、显示锁存、4 位二进制计数器；初始化步骤不检查输出（空 `expect`），
  只在清零并扫描完整一圈后断言全灭。生成的 `.schem`、spec、`.litematic` 由
  同一构建器和生成器确定性产出。
- `specs/dot_matrix_8x8.json`：14 输入、64 灯输出、2 个用例共 165 步
  （95 + 70；每例前 43 步为显存清零初始化，之后是 52 / 27 步测试），每步
  400 tick。两个用例验证与 16×16 相同的写满整帧/单行改写和 `we=0` 门控行为，
  模型按 3 位同步二进制计数器推进扫描；`.schem`/spec/`.litematic` 哈希见 §4.4。

### 4.3 验收结果

| 环境 | 4×4 | 8×8 | 16×16 |
| --- | --- | --- | --- |
| MCHPRS（`RF_ORIGIN=612,80,612 node run_spec.js ...`） | **PASS 2/2** | **PASS 2/2**（165 步，0 失败） | **PASS 2/2**（301 步，0 失败） |
| 官方 1.20.4（`node vanilla\run_vanilla_spec.js ...`） | **PASS 2/2**（每步 200 tick） | **PASS 2/2**（每步 400 tick，`RF_TICK_RATE=500`，180.7 秒） | **PASS 2/2**（每步 400 tick，`RF_TICK_RATE=500`，284.7 秒） |

官方 8×8 命令：
`$env:RF_TICK_RATE="500"; node vanilla\run_vanilla_spec.js specs\dot_matrix_8x8.json --base 10000,-60,4000`，
base 为 `10000,-60,4000`；MCHPRS 8×8 命令：
`$env:RF_ORIGIN="612,80,612"; node run_spec.js specs\dot_matrix_8x8.json`。
官方 16×16 命令：
`$env:RF_TICK_RATE="500"; node vanilla\run_vanilla_spec.js specs\dot_matrix_16x16.json --base 9000,-60,4000`，
base 为 `9000,-60,4000`；MCHPRS 16×16 命令：
`$env:RF_ORIGIN="612,80,612"; node run_spec.js specs\dot_matrix_16x16.json`。

### 4.4 产物与 SHA-256

| 文件 | SHA-256 前缀 | 说明 |
| --- | --- | --- |
| `schems/dot_matrix_4x4.schem` | `D65A37470068BADE` | 4×4 已验收，未改动 |
| `specs/dot_matrix_4x4.json` | `5FC93AE6B2CCA50E` | 4×4 已验收，未改动 |
| `schems/dot_matrix_4x4.litematic` | `C62CFFD7F9075094` | 4×4 Litematica 投影 |
| `schems/dot_matrix_8x8.schem` | `514563E5E02001A5` | 8×8 复用分半布局核心，确定性复现 |
| `specs/dot_matrix_8x8.json` | `2F034931DF2B15EA` | 8×8 含 43 步清零初始化，每步 400 tick |
| `schems/dot_matrix_8x8.litematic` | `21B06D5E329C16AB` | 8×8 Litematica 投影 |
| `schems/dot_matrix_16x16.schem` | `CCD804E643EE921C` | 16×16 低延迟布局，确定性复现 |
| `specs/dot_matrix_16x16.json` | `23690147E1CF4503` | 16×16 含 84 步清零初始化，每步 400 tick |
| `schems/dot_matrix_16x16.litematic` | `F80C539D911925FC` | 16×16 Litematica 投影 |

`.schem` 与 `.litematic` 来自同一份物理网格：`PhysicalGrid::to_litematic`
复用 `VoxelGrid` 和抽出的 `litematic_bytes`，CLI 的
`redforge physical -o OUT.litematic` 按扩展名选择格式；`redforge export`
的 `.litematic` 行为不变。

### 4.5 复现

```powershell
# 生成 4×4 / 8×8 / 16×16 的 .schem、.litematic 与时序 spec（构建产物）
cd redforge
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

# 8×8 / 16×16 release 全量构建单测
cargo test --release -p redforge-core --lib dot_matrix_8x8 -- --ignored
cargo test --release -p redforge-core --lib dot_matrix_16x16 -- --ignored

# MCHPRS 快速回归
cd ..\redstone-harness
$env:RF_ORIGIN = "612,80,612"
node run_spec.js specs\dot_matrix_4x4.json
node run_spec.js specs\dot_matrix_8x8.json
node run_spec.js specs\dot_matrix_16x16.json

# 官方 1.20.4 最终裁决
node vanilla\run_vanilla_spec.js specs\dot_matrix_4x4.json --base 8000,80,3000
$env:RF_TICK_RATE = "500"
node vanilla\run_vanilla_spec.js specs\dot_matrix_8x8.json --base 10000,-60,4000
node vanilla\run_vanilla_spec.js specs\dot_matrix_16x16.json --base 9000,-60,4000
```

### 4.6 入口（CLI / MCP / Studio）

构建与 spec 生成已从示例抽到共享库模块，四个入口使用同一份代码，产物与 §4.4
哈希逐字节一致：

- `redforge-core::physical::dot_matrix_spec`：软件时序模型与 spec 生成
  （`build_spec_with_origin`、`ticks_for`、`resolve_origin`）；
- `crates/cli/src/dot_matrix.rs`：共享的尺寸解析、构建、产物写出、端口坐标与
  路径校验；
- **CLI**：`redforge dot_matrix [--size 4|8|16] [-o BASE] [--origin x,y,z]
  [--text TEXT]`，写出 `BASE.schem` / `BASE.json` / `BASE.litematic`，默认基名
  `dot_matrix_<dim>`；`-o` 可用 `.schem` 等已知扩展名或纯基名；
- **MCP**：`redforge_dot_matrix { size, save, out, origin, text? }`，返回 `dotMatrix`
  统计、`ports`（`key` + 坐标）、`font`（未传文本时为 `null`）与 `saved`；
  `save=true` 时写到工程根目录下 `redforge-out/dot_matrix_<dim>.*`（或 `out` 指定
  基名），路径校验拒绝绝对路径与 `..`；
- **Studio**：顶部「点阵屏」按钮 + 尺寸下拉 + 可选文本输入框，`POST /api/dot_matrix
  { size, save, out?, origin?, text? }`，返回 `dotMatrix`、`ports`、`font`、按 Y 层的
  `layers` 与 `saved`，前端复用物理预览/端口面板展示结构，并在统计面板显示 6 位索引
  与逐页 `#`/`.` 点阵预览，导出到 `redforge-out/dot_matrix_<dim>.*`。

### 4.7 字符库（`RF8x8-64`）与文本时序用例

点阵屏的配套字库位于 `redforge-core::physical::dot_matrix_font`，是纯软件字符生成与
spec 辅助，不增加硬件、不改变任何板卡几何或 9 份已验收基线：

- **字符集**：ASCII `0x20..=0x5F` 共 64 个字符（空格、标点、数字 `0-9`、大写
  `A-Z`、`[\]^_`），6 位索引 `0..63`；输入小写字母折叠为大写。
- **字形**：8×8 位图，`row` 字节 `bit 7` 为最左列（列 0），与 `data[col]` 一致；
  5×7 字模居中放在列 1–5，第 7 行留空；空格全零。64 个字形互不相同、均非空
  （空格除外），由单元测试全覆盖。
- **页布局**：8×8 屏每页 1 字；16×16 屏按 2×2 宫格每页 4 字（左上、右上、左下、
  右下），末尾不足 4 字的格子留空；4×4 屏明确不支持字库。单次文本最多 32 字符。
- **文本 spec**：显式传入非空 `text` 时，保留默认 2 个用例，按页追加
  `font page k/n "<文本>"` 用例：每页复用 `clear_frame` 清显存/显示锁存、`reset`
  复位扫描，再按写总线时序写满该页帧、扫描一整圈刷新全部显示锁存，每步期望由
  软件模型生成；8×8 每页 88 步，16×16 每页 168 步（400 tick/步）。spec 顶层额外写
  `font` 对象（`name` / `chars` / `glyph` / `indexBits` / `text` / `encoded` /
  `cellsPerPage` / `pageCount`）。不传 `text` 时 spec 生成路径与已验收产物逐字节
  不变；`.schem` / `.litematic` 不受 `text` 影响。空文本、超长、不支持的字符、
  4×4 屏都在校验阶段报错且不写文件。

## 5. 发布边界

- 需要显式 `rst` 脉冲确定扫描起始相位；不提供上电自动复位保证。
- `rst` 只清计数器相位，不清显存/显示锁存。4×4 spec 依赖新粘贴后锁存全灭；
  8×8 / 16×16 热粘贴后锁存内容可能任意，使用时必须像 spec 初始化一样先通过写总线
  写入要显示的内容/清零，再扫描刷新显示锁存。
- 写总线是电平透明锁存，`we=1` 期间必须保持 `addr/data` 稳定；硬件没有
  内部写脉冲整形，上一次写的 `we=0` 锁定释放完成前不要改 `addr/data`。
- 扫描路径是真实红石布线：4×4 官方 1.20.4 实测 `clk` 上升沿到整行灯稳定
  最坏约 120 tick，验收 spec 每步 200 tick；8×8 / 16×16 经低延迟分半布局后
  最坏路径可在 400 tick 内稳定，验收 spec 每步 400 tick，更快的时钟不在保证
  范围内。
- 配套字库 `RF8x8-64` 是软件 8×8 字库（64 字符，ASCII 0x20–0x5F），只用于帧生成、
  预览与可选文本时序用例；4×4 屏不支持，硬件仍只接受原始的 `addr/data/we` 写总线。
- 点阵屏已通过独立面板/工具接入 CLI / MCP / Studio（§4.6），不占用 DSL 编辑画布；
  DSL 另行支持 unpacked 数组与动态位索引（见 README 的 DSL 支持表）。
- MCHPRS 仅用于快速回归，官方 1.20.4 验收才是最终判定。
- 4×4 与 16×16 已验收产物保持不变（§4.4 哈希未变）；8×8 的 `.schem`/spec/
  `.litematic` 为第 3 项新增构建产物。

## 6. 下一步

- 把点阵屏继续参数化到 32×32 等更大尺寸，评估 5 位计数器、预译码与分带布局；
- 继续压缩 16×16 与 8×8 写路径与消隐链延迟，争取把验收步长进一步压到 200 tick；
- 设计面向像素阵列的专用阵列布线器与可复用的行/列驱动宏，进一步缩短
  16×16 构建时间（当前 release 约 17 秒）；
- DSL 已补齐 unpacked 数组与动态位索引，后续可考虑把显存写入映射回源码级接口。
