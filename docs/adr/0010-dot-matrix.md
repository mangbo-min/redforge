# ADR-0010：P3 点阵屏作为独立显示子系统（4×4 / 8×8 / 16×16）

- 状态：已采纳（P3）
- 日期：2026-12-23（16×16 选通门控毛刺修复、低延迟布局优化、官方验收与 `.litematic` 扩展）
- 决策者：RedForge 项目组
- 依赖：ADR-0005（真实红石物理布线模型）、ADR-0006（时序单元与仿真）

> English summary: P3 displays are independent monochrome frame-buffer
> modules. The 4×4 MVP uses pixel-latch tiles and a 2-bit Johnson scan
> counter; the 16×16 extension reuses the same tiles with a 4-bit synchronous
> binary counter and two-stage 2→4 row/write predecoders. A binary counter can
> flip multiple bits at once, so 16×16 display latches are blanked by
> `disp_en` (a stretched strobe from a 14-stage inverter chain gating
> `hi{k}_g`) and the DFF `lock_b` path has a 4-inverter delay buffer, keeping
> all row latches closed until the counter and predecoders settle. External
> interface is always `clk/rst/we + addr/data`. Both boards export Sponge
> `.schem` and Litematica `.litematic` (via `PhysicalGrid::to_litematic`).
> `rst` clears only the scan phase, not memory or display latches; the 16×16
> spec therefore begins each case with an explicit bus clear (write zero to
> all 16 rows, scan one full ring) so acceptance does not depend on paste state.
> For latency, the 16×16 board is split into top/bottom and left/right pixel
> halves around a central controller band, with local display/write row-select
> NANDs per row in the central corridor, data levers above their columns, and
> control/address levers in the central gap (139 gates, 4 DFFs, 166 nets,
> 334×4×405, 71 624 blocks). 16×16 acceptance now uses 400 ticks per step;
> MCHPRS and official 1.20.4 both pass 2/2 (301 steps).

## 背景

M5-a 把「点阵大屏」明确为独立项目：主电路只通过 `addr/data/we` 写显存，
扫描刷新由显示控制器负责（见 `docs/technical-report-m5a.md` §4.4、§7）。
决策时 DSL 还没有数组、动态位索引和 `for`，因此点阵屏不能等待通用显存编译器，
而要先把最小可验收的 4×4 单色模块做出来，再在同一套像素瓦片和布线器上
扩展到 16×16。（后续 P3 第 6 项已独立补齐 unpacked 数组与动态位索引；
点阵模块本身仍保持独立入口，见 README 的 DSL 支持表。）

## 关键约束

- **独立子系统。** 外部只看到写总线，不关心行扫描和灯驱动；后续放大尺寸时
  主电路接口保持不变。
- **不破坏已有板和门禁。** 只复用标准 NAND/AND/NOT 单元与现有布线器，
  新逻辑仅作为 `physical::dot_matrix` 独立入口，不改 DSL 语义和自动布局策略。
- **物理规则仍然兜底。** 中继器侧向锁定在普通板里是构建错误
  （`PhysicalError::LockedRepeater`）；点阵屏的存储阵列刻意使用锁定对，
  只能按坐标白名单显式放行。
- **真机裁决。** MCHPRS 只做快速回归，最终以官方 1.20.4 的时序 spec 为准。

## 决策

### 1. 像素瓦片复用中继器锁存单元

每个像素由两级中继器锁存器组成：

- 显存锁存：主中继器输入接数据总线，北侧中继器接收写行锁定信号；
- 显示锁存：主中继器输入接显存输出，南侧中继器接收扫描行锁定信号；
- 灯前固定放一台朝西中继器，再由红石灯输出。

锁定为高电平时输出冻结，为低电平时透明。像素以 16 格间距摆成 4×4 阵列，
避免相邻瓦片的中继器和走线互相干扰。

### 2. 扫描控制器用 2 位 Johnson 计数器

状态按 `00 → 01 → 11 → 10 → 00` 循环，四路 NAND 译码产生
`lock_d[r] = !(row == r selected)`；只有当前扫描行的显示锁存透明，其余行
保持旧值。因此扫描一圈后 16 盏灯稳定显示整帧，不是逐行闪烁。

计数器用两个中继器主从 DFF 搭成，但**从级锁存脚不直接接 `!clk`**：实测
`!clk` 的反相延迟会让从级在 `clk` 下降沿仍暂时透明，主级新值穿过从级造成
q 跳变。改为一个只在 `clk` 上升沿后打开的选通脉冲：

```text
nclk = !clk; dly1 = !nclk; dly2 = !dly1
strobe = clk & dly2
lock_b = !strobe
```

`clk` 上升沿先锁住主级，选通脉冲随后让从级短暂透明，把主级旧值送入从级；
`dly2` 翻低后从级重新冻结，到 `clk` 下降沿时始终锁闭。注意这是真实布线，
延迟链各网络带中继器，官方 1.20.4 实测 `clk` 上升沿到 q 更新约 40–60 tick，
整行显示到灯稳定最坏约 120 tick；验收 spec 每步用 200 tick，时钟过快的用法
不在保证范围内。

### 3. 显式同步复位计数器相位

上电或粘贴瞬态会决定 Johnson 计数器的初始相位（实测可能是 `11` 而不是
`00`）。模块增加 `rst` 输入，在 `clk` 上升沿把两条 D 输入与 `!rst` 相与，
同步清零到 `00`（选中 `row0`）。spec 的每个用例先执行一次复位时序，不依赖
服务端的粘贴顺序。

### 4. 写总线按电平透明锁存的时序使用

显存锁存是电平透明的。若 `we=1` 时同时改地址和数据，旧行在锁定生效前可能
短暂透明并把新数据写进去。约定写周期为：

1. `we=0` 时放好 `addr`、`data`；
2. 拉高 `we=1`；
3. 拉低 `we=0` 锁存。

硬件不额外加全局写脉冲；spec 与软件参考模型都显式按这个总线时序生成激励。
`we=0` 后要等上一行的锁定信号经布线完全释放，再改 `addr/data`。

### 5. 锁定白名单与逐网络连通性复核

- 新增 `PhysicalGrid::verify_with_allowed_locks(&BTreeSet<BlockPos>)`：
  只忽略白名单坐标上的 `LockedRepeater`，其他位置照常报错；
- 点阵屏把刻意的锁定中继器坐标登记进白名单：4×4 为 16 个像素瓦片 + 2 个
  DFF 共 72 个，16×16 为 256 个像素瓦片 + 4 个 DFF 共 1040 个；
- 组合板的 `audit_nets` 会把“中继器输入和输出两侧”并进同一连通分量，
  不适用于带存储锁存的点阵屏。这里改为逐网络按真实红石规则检查源点到全部
  汇点的连通性，再叠加物理结构自检。

### 6. 布线直接复用协商式 PathFinder

像素引脚密集，独占式贪心 A* 容易把后面网络的入口围死。点阵屏直接复用
M5-b 的协商式布线（`route_tree_planned_readonly` /
`insert_tree_repeaters_acyclic` / `state_conflicts_with_other`），并保留轮数
上限与失败错误 `DotMatrixError::NotConverged`。

### 7. 16×16 扩展：4 位二进制计数器 + 两级 2→4 预译码

- 像素阵列仍是 4×4 的两级中继器锁存瓦片，按 16×16 平铺（256 盏灯）；
  共用动态 `DotMatrix { rows, cols, matrix }`，4×4 常量与几何保持不变。
- 端口扩展为 23 个输入：`clk`、`rst`、`we`、`addr[3:0]`、`data[15:0]`。
- 扫描计数器用 4 个 DFF（二进制加 1：`q1' = q1 xor q0`、
  `q2' = q2 xor (q1&q0)`、`q3' = q3 xor (q2&q1&q0)`），XOR 各由 4 个 NAND
  搭成；`rst` 在 `clk` 上升沿同步清零到 `row0`。相比 8 个 DFF 的 Johnson
  方案节省了 4 个 DFF 和大量反馈布线。
- 16 路行选通 `lock_d` 用两级预译码：低两位 `lo0..3`（`q10 = q1&q0`
  复用为 `lo3`）、高两位 `hi0..3`；每行在中央通道内放两个低有效显示行选通
  `lock_dl[r]` / `lock_dr[r] = NAND(hi_g[r/4], lo[r%4])`，分别驱动左右半行
  各 8 个像素。写地址同样对 `addr[3:0]` 做 2→4 预译码，先
  `we_hi[k] = AND(we, ahi[k])`，再由每行中央通道内的两个局部写入门
  `lock_vl[r]` / `lock_vr[r] = NAND(we_hi[r/4], alo[r%4])` 驱动左右半行。
  共 4 个 DFF、139 个标准逻辑门、166 条网络。
- **低延迟平面布局。** 像素阵列在行方向拆成上下两半（中间留出控制器带）、
  列方向拆成左右两半（中间留 64 格中央通道），使 DFF/预译码/消隐链到任意
  像素行的距离约减半；每列数据拉杆放在该列正上方 `z=136`，控制/地址拉杆
  放在中央空隙 `x=138..210, z=136`，紧邻计数器核心；显示/写入行选通门都放
  在每行中央通道，`hi{k}_g` 门按四个四分之一阵列的 z 中心分布。与旧布局
  相比，`lock_v` 从约 500 格降到约 150–190 格、`lock_d` 约 150–170 格、
  数据总线约 280–330 格、`disp_en` 约 270 格，最坏路径显著缩短。
- **选通门控毛刺修复。** 4 位二进制计数器在 `0111→1000` 等跳变中可能同时翻
  多位，组合译码会在过渡瞬间短暂选中别的行，使那一行的显示锁存提前透明并
  锁存旧显存内容（MCHPRS 首轮在 `step #0.54` 观察到 `row3` 提前点亮）。直接把
  `hi` 与 `lock_b_sig` 相与仍不够：`lock_b_sig` 释放早于两级预译码稳定，
  `step #0.66` 仍会失败。最终方案分两层：
  - DFF 的 `lock_b` 经 `lock_b_b1..b4` 四级反相缓冲（保持极性、增加延迟），
    保证显示消隐先于任何计数位翻转；
  - 用 `dly3..dly16` 14 级反相链把选通脉冲展宽为 `disp_strobe = clk & dly16`，
    取反得 `disp_en = !disp_strobe`；`disp_en=0` 期间四路
    `hi{k}_g = AND(hi{k}, disp_en)` 全为 0，`lock_d[15:0]` 全为 1（所有显示
    锁存强制锁闭）；等计数器各比特和两级预译码稳定后 `disp_en` 才释放，
    打开被选中的那一行。四路 `hi{k}_g` 门按四个四分之一像素区的 z 中心放在
    中央通道右沿，既靠近 `lock_dl/dr` 又避免新增长线加剧协商布线拥塞。
- 16×16 协商布线在实现上做了四项适配：多目标树按“离源点由近到远”接汇点，
  避免先奔远点的支路贴住近处引脚、把尚未连接的引脚封死；A* 用父链光晕戳记
  代替逐格回溯，单次扩展 O(1) 判定贴邻；协商重布走只读规划接口
  `route_tree_planned_readonly`，不逐网络克隆整块基础网格；`DenseLookup`/
  `GridView` 与复用父数组减少每轮分配。
- 16×16 物理板实测 `334 × 4 × 405`、71 624 方块、166 条网络；release 单次
  构建约 17 秒（9 轮协商收敛）。16×16 全量构建单测默认标为 `#[ignore]`，
  需要时用 release 显式运行。
- 延迟预算与验收步长：旧布局在 200 tick 内来不及刷新，官方 1.20.4 在
  400 tick/步时 `step #0.52` 的 row1 最右端 5 个像素仍未更新，因此曾用
  800 tick/步验收。改用上下/左右分半布局、中央带控制器和每行局部行译码后，
  最坏路径降到 400 tick 以内：MCHPRS 与官方 1.20.4 在 400 tick/步下均
  PASS 2/2（301 步）。官方验收继续用 `/tick rate` 临时加速（可选环境变量
  `RF_TICK_RATE`）并用 `/time query gametime` 精确等待同样的游戏 tick 数，
  不改变时序语义。
- 复位与上电状态：`rst` 只清扫描计数器，不清显存/显示锁存。热粘贴（服务器
  冻结 tick 时 `setblock` 重放）可能让锁存保留任意帧，16×16 spec 每个用例
  先通过写总线把 16 行清零并扫描一整圈刷新显示锁存，再开始正式断言；4×4
  spec 不调用这段初始化，保持已验收产物逐字节不变。

### 8. 物理板导出 `.litematic`

`PhysicalGrid::to_litematic(&ExportOptions)` 复用 `VoxelGrid` 和抽出的
`litematic_bytes(&VoxelGrid, opts)`，与 `.schem` 共用同一份真实方块网格；
CLI 的 `redforge physical -o OUT.litematic` 按扩展名选择格式，点阵屏示例
同时写出 `.schem`、`.litematic` 与 harness 时序 spec。

### 9. 8×8 扩展（第 3 项）

- 在 `physical::dot_matrix` 增加 `build_8x8()`：端口为 `clk/rst/we` +
  `addr[2:0]` + `data[7:0]`（14 输入、64 灯），3 位同步二进制计数器 +
  低两位 2→4 行/写预译码 + 最高位 `disp_en`/`we` 门控；`q10 = q1&q0` 同时
  作为 `lo3` 与 bit2 进位，共 55 个标准门 + 3 个 DFF、104 条网络。
- 复用 16×16 的上下/左右分半低延迟布局核心、14 级消隐链与每行中央通道四个
  局部行选通 NAND，只取 16×16 网格前 4 行/列位置（`z=16..64` / `286..334`，
  `x=24..72` / `216..264`），确保 4×4 与 16×16 已验收产物逐字节不变。
- 物理板 `271 × 4 × 341`、34 617 方块、104 条网络，release 构建约 7 秒；
  每步预算沿用 400 tick，MCHPRS（165 步）与官方 1.20.4（`RF_TICK_RATE=500`
  约 180.7 秒，base `10000,-60,4000`）均 PASS 2/2。
- 时序 spec 生成器 `physical::dot_matrix_spec` 的软件模型扩展为 3 位二进制
  计数、3 位地址与 8×8 图案，清零初始化与 16×16 共用 `clear_frame`；CLI/MCP/
  Studio/示例入口同步支持 `size=8`，harness 新增 `schems/dot_matrix_8x8.*`
  与 `specs/dot_matrix_8x8.json`。

### 10. 配套 64 字符 8×8 字库（`RF8x8-64`）

- 点阵屏有了实体显示器，需要一个随产品配套的字符库，让用户不必自己设计字模或
  拼接像素。决策：在 `physical::dot_matrix_font` 内置 **64 个字符**的 8×8 软件字库。
  字符集固定为 ASCII `0x20..=0x5F`（空格、标点、数字 `0-9`、大写 `A-Z` 与
  `[\]^_`），恰好 64 个，用 6 位索引 `0..63` 寻址；输入小写字母折叠为大写。
- 字形为 8 行 × 8 列位图，`bit 7` 是最左列（列 0），与屏幕 `data[col]` 列序一致；
  标准 5×7 字模放在列 1–5（左 1 格、右 2 格留白），行 7 留空，空格为全零字形。
- 页布局：8×8 屏每页 1 字；16×16 屏按 2×2 宫格每页 4 字，按文本顺序填左上、
  右上、左下、右下，超出文本的格子留空；4×4 屏分辨率不足，明确不支持 8×8 字形。
- 字库只做软件帧渲染与验收文本生成，不改变 4×4 / 8×8 / 16×16 任何板卡几何或
  已验收的 9 份基线产物。CLI `--text`、MCP `text`、Studio 文本输入只在显式传入时
  追加逐页时序用例（清屏 → 复位扫描 → 写满一帧 → 扫描整圈逐灯断言）并写 `font`
  元数据；未传文本时 `build_spec_with_origin` 与既有产物逐字节不变。单次文本上限
  32 字符，避免 spec 与真机验收时间失控；非法文本在校验阶段失败，不触发布线。
- 文本页用例复用 `clear_frame` 和与硬件同构的 `Model`，8×8 每页 88 步、16×16
  每页 168 步（400 tick/步），与已验收的默认两用例并存于同一 spec。

## 后果

- 新增 `crates/core/src/physical/dot_matrix.rs`、`physical/dot_matrix_font.rs`、
  示例生成器 `crates/core/examples/dot_matrix.rs`、harness 时序 spec；
- `physical.rs` 与 `build.rs` 只增加白名单校验入口、`to_litematic` 与
  `state_conflicts_with_other` 的 `pub(crate)` 可见性，已有 DSL 构建路径不变；
- 4×4 是已验收 MVP，8×8 与 16×16 复用同一像素瓦片与布局核心放大；仍不是
  通用显存编译器，颜色/灰度和通用数组语法留给后续里程碑；
- 扫描延迟是真实布线延迟：4×4 官方 1.20.4 实测最坏约 120 tick，验收 spec
  用 200 tick/步；8×8 / 16×16 经低延迟布局后 spec 用 400 tick/步，MCHPRS 与
  官方 1.20.4 均 PASS 2/2（见 P3 技术报告）；
- 布线仍是通用 A* 协商式：16×16 单次构建约 17 秒，全量构建单测默认
  `#[ignore]`，发布/测试时用 release 构建产物。
