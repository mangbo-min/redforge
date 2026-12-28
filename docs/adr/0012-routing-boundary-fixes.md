# ADR-0012：布线边界修复——常量源夹具与时序网表协商兜底

- 状态：已采纳（v1.0 阶段 2）
- 日期：2026-12-27
- 决策者：RedForge 项目组
- 依赖：ADR-0005（真实红石物理布线）、ADR-0006（时序单元与仿真）、ADR-0011（v1.0 阶段 0–1）

> English summary: v1.0 stage 2 fixes two routing boundary failures without
> changing accepted geometries. First, `Signal::Const` no longer shares the
> `(2, 2)` source cell with `Input(0)`: constants that actually feed gate
> inputs get dedicated fixtures (an always-on lever + dust at `(2, input_bottom-2)`
> for 1, and a floating dust cell at `(5, input_bottom-2)` for 0) only when the
> constant net exists. Second, sequential netlists now enter the existing
> negotiated (PathFinder-style) fallback after every exclusive route attempt
> fails, still gated by `linear`, `estimated_area <= 80_000` and normal-first
> ordering; sequential negotiation adds a deterministic per-iteration jitter
> tie-break, while combinational negotiation keeps its old jitter so the
> accepted 8-bit adder geometry stays byte-identical. All nine dot-matrix
> baseline hashes remain unchanged; existing examples verified byte-identical
> against the pre-stage-2 build (`counter1`, `register1`, `dff_simple`,
> `reset_rails`, `full_adder`, `counter2`, `stdcell_dff`,
> `stdcell_full_adder`).

## 背景

M4 技术报告 §7.1/§7.2 记录了两条时序布线边界：

1. 异步复位 + 自反馈的复位轨在贪心 A* 下可能布出短路；
2. 2 位计数器在独占式布局 + A* 下布不通。

v1.0 阶段 2 复核发现根因不完全是拥塞，还有两个独立缺陷：

- `Signal::Const(_)` 的布线源被硬编码成 `(2, 2)`，和第一个输入拉杆
  `Input(0)` 的源红石线格完全重合。只要降级后的门输入里出现常量（例如
  `rs_dff` 复位网络经 `invert`/`nand` 折叠后的结果），常量网络就会和
  `Input(0)` 在源格短接，要么复核失败，要么所有布局尝试失败。
- 时序网表不会进入已有的协商式布线（PathFinder）兜底，因为旧条件排除了
  `net.sequential`。异步计数器的反馈 + 复位扇出恰好是独占贪心最容易死锁的
  形态，正常尝试全部失败后没有任何退路。

## 决策

### 1. 常量源使用按需独立夹具

在 `physical/build.rs` 的 `build_with_config` 中：

- 只为实际出现在 `nets` 中（即确实要驱动门输入）的 `Const(true)` /
  `Const(false)` 生成夹具，位置 `const_z = input_bottom.saturating_sub(2).max(1)`；
- `Const(true)`：`(1, 1, const_z)` 放常开拉杆 `Lever { powered: true }`，其东侧
  `(2, 1, const_z)` 放专用红石线源；
- `Const(false)`：`(5, 1, const_z)` 放一格悬空红石线源；
- 用 `block_around` 保护拉杆，把源格加入 `blocked`；`source_of` 对
  `Signal::Const` 改为 `unreachable!`，常量源只可能来自夹具。

不使用红石块做常量 1 源：红石块直接贴红石线会被 `PhysicalGrid::verify` 判为
`CoupledDust`（强充能方块耦合），协商布线会反复在零冲突后复核失败。有源拉杆
与原版输入夹具同构，是 1.20.x 认可的合法常量源。

无常量网络的板子不会生成夹具，几何逐字节不变。

### 2. 时序网表在正常路径全部失败后进入协商兜底

- `negotiable = net.sequential || net.gates.len() > LARGE_COMBINATIONAL_GATES`；
- 仍要求 `cfg.linear` 且 `estimated_area(net, &cfg) <= NEGOTIATE_MAX_AREA`
  （80 000 格），并保持「正常独占路由与拆线重布全部失败后才调用」的顺序；
- 协商路径里，时序网表每轮对等长候选加 `jitter + iteration` 的确定性扰动，
  跳出反馈/复位轨两条等长路径反复互换的 2 格冲突平台期；组合网表保留原
  `jitter`，避免改变已验收 8 位加法器等大板几何。

## 验证

- `scripts/check_baseline.ps1` 9/9 通过（4×4 / 8×8 / 16×16 点阵屏三件套哈希不变）；
- 与阶段 2 修改前编译的二进制逐一对比，`counter1`、`register1`、`dff_simple`、
  `reset_rails`、`full_adder`、`counter2`、`stdcell_dff`、`stdcell_full_adder`
  导出的 `.schem` SHA-256 完全一致；
- `async_toggle_cells`（`rs_not` + `rs_dff` 自反馈，常量门输入回归）修复前所有
  布局失败，修复后正常贪心路径直接布通并通过 `verify()`；
- `counter2_async`（2 位异步复位计数器，新增 `examples/counter2_async.rf`）
  正常路径全部失败后由协商兜底收敛（约 25 秒，release），并通过 `verify()`；
- `password_lock`（原示例，异步复位状态机）修复前所有配置失败，修复后协商
  兜底 11 轮收敛，导出 155×4×106 板子（约 21 秒，release）。

## 后果

- 新增回归测试：
  - `physical::build::tests::constant_sources_do_not_share_the_first_input_source`
    （默认运行，验证常量 1/0 独立夹具与结构复核）；
  - `async_toggle_with_standard_cells_builds_with_constants` 与
    `async_counter_two_bits_converges_through_negotiated_fallback`（`#[ignore]`，
    release 下运行，分别覆盖常量短接修复与时序协商兜底）；
- `README.md` 与 `docs/technical-report-m4.md` §7 的过时边界说明同步更新；
- 仍需注意的边界：协商兜底单次可达数十秒，受 `area <= 80_000` 与 150 轮迭代
  上限约束；它只解决「独占贪心会死锁」的问题，没有消除高扇出复位轨和端口
  入口被围的结构性拥塞。后续低风险增强方向（端口逃生走廊预留、蛇形折叠
  布局、协商历史代价增强）记录在 README / 后续 ADR。
- 全量真机回归中 4 个宽板超过 MCHPRS 的 512 格 plot 边界，阶段 3 在
  `redstone-harness` 显式 `SKIP` 并交官方 1.20.4；见
  [ADR-0013](0013-harness-full-regression.md)。
