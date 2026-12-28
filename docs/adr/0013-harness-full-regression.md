# ADR-0013：harness 全量回归——512 格 plot 越界显式 SKIP、持久化 plot 清理与 `/radvance` 确认

- 状态：已采纳（v1.0 阶段 3）
- 日期：2026-12-28
- 决策者：RedForge 项目组
- 依赖：ADR-0012（布线边界修复）、ADR-0011（v1.0 阶段 0–1）
- 相关仓库：`redstone-harness`（阶段 3 改动所在仓库）

> English summary: v1.0 stage 3 makes the MCHPRS full regression honest and
> reproducible. A shared `mchprs_plot.js` detects when a spec's schematic
> footprint at its assigned `run_all.js` origin would cross MCHPRS's 512×512
> plot boundary (where blocks are silently dropped). Such specs are reported
> as an explicit `SKIP` (never PASS or FAIL), listed separately in the summary,
> and handed to official Minecraft 1.20.4 with a printed command. `run_spec.js`
> refuses an overflowing paste with exit code 2 and waits for the server's
> `/radvance` chat acknowledgement before reading block state instead of a
> fixed 500 ms sleep (the old sleep lost the race on long advances and returned
> mid-flight outputs). `run_all.js` also deletes the persisted
> `world/plots/p<x>,<z>` files for the slots it will use before starting its own
> server, because stale plot state from earlier runs could couple into a new
> board. Full regression result: 30/30 executed specs behave
> as expected (28 positive + 2 negative controls), 4 oversized boards are
> explicitly skipped (`auto_add3`, `auto_add4`, `auto_deco45`,
> `auto_seven_seg`), exit code 0; the 4 skipped boards keep their existing
> official 1.20.4 verdicts. No accepted `redforge` geometry or dot-matrix
> baseline hash changes.

## 背景

`redstone-harness` 用 MCHPRS 做快速回归、用官方 Minecraft 1.20.4 做最终裁决。
阶段 3 要把 `node run_all.js` 变成可信的全量回归门禁，但旧实现有四个问题：

1. **MCHPRS 的世界被切成 512×512 的 plot**，`//paste` 跨过 plot 边界时不会报错，
   而是静默丢掉边界外的方块。`run_all.js` 给每个 spec 的槽位是
   `origin = (612 + 512 × col, 80, 612 + 512 × row)`，从槽位原点到 plot 右边界
   只有 412 格可用。4 个已验收宽板放不进槽位：`auto_add3`（431×4×18）、
   `auto_add4`（791×4×46）、`auto_deco45`（751×4×29）和
   `auto_seven_seg`（687×4×146）。旧版要么把它们截断后报出误导性的 PASS/FAIL，
   要么被当成 schem 失败。
2. **MCHPRS 会把编辑过的 plot 持久化到 `world/plots/p<x>,<z>`**（例如槽位
   `(5, 2)` 的 `p5,2`），重启服务器不会清空。单 spec 调试或更早的全量运行在
   同一槽位留下的方块会耦合进新板子：阶段 3 全量回归里 `auto_parity3` 在槽位
   `(5, 2)` 稳定只过 5/8（case #0/#3/#7 失败）；把残留的 `p5,2` 移走后，同一
   服务器、同一原点立即 8/8 通过。`//paste` 只清理自己体积内的方块，覆盖不到
   槽位里的旧残骸。
3. `run_spec.js` 单跑越界板卡时不会提示，直接按被截断的板子给出结果。
4. **固定 500 ms 等待输给 `/radvance 600` 的仿真耗时**：`run_spec.js` 在
   `/radvance N` 后固定 `sleep(500)`，再从 mineflayer 客户端缓存读取输出。
   清理 plot 后的第一次全量回归中，`auto_add8` 只有 case #39 失败（63/64）：
   日志里 `[case] #39 ... FAIL` 打印后约 250 ms，服务器的
   `Plot has been advanced by 600 ticks (749ms)` 聊天确认才到达——读到的是
   仿真途中/上一拍的输出。这是 README 旧版记录过的客户端缓存竞态，与电路
   本身无关；同一块板在旧固件上多数运行仍能 64/64，因此长期被当作“MCHPRS
   偶发不稳定”。

## 决策

### 1. 共享 plot 几何模块 `mchprs_plot.js`

- `PLOT_SIZE = 512`、`plotOf(origin)`（包含原点的 plot 左上角）、
  `plotCoordOf(origin)`、`plotKey(origin)`（`p<x>,<z>` 文件名）与
  `plotOverflow(origin, width, length)`：返回 `null` 表示 `width × length`
  完整落在原点所在 plot 内，否则返回人类可读的越界描述（含轴与坐标范围）。
- 负坐标按向下取整（`Math.floor`）分 plot，与 MCHPRS 的区域命名一致。
- `test/mchprs_plot.test.js` 用 `node --test` 覆盖坐标对齐、文件名、恰好贴边
  （412 格）与 413 格越界，以及 4 个已验收宽板在 `run_all.js` 槽位下的越界
  断言；CI 的 `lint.yml` 加上 `node --check mchprs_plot.js` 与该测试。

### 2. `run_all.js`：越界显式 SKIP、独立汇总、官方 1.20.4 handoff

- 每次运行先按文件名排序为每个 spec 计算槽位原点，并读取其 `.schem` 的
  footprint（`width` / `length`）调用 `plotOverflow`。
- 越界的 spec 输出 `SKIP` 及原因（footprint 与 plot 坐标范围），**不计入
  PASS/FAIL，不伪造 OK**；其余 spec 照常经 `run_spec.js` 执行。
- 汇总把 `executed` 与 `skipped` 分开统计（如 `30/30 ... 4 skipped (not PASS;
  official 1.20.4 required)`），并额外打印
  `official 1.20.4 handoff (SKIPPED on MCHPRS, not passed)` 列表和对应
  `node vanilla/run_vanilla_spec.js specs/<file>` 命令。
- 退出码：`0` = 所有已执行 spec 符合预期（SKIP 仍待官方 1.20.4 裁决，不当作已
  通过）；`1` = 有已执行 spec 不符预期；`2` = harness/配置错误（spec 解析失败、
  服务器起不来等）。
- 当 `run_all.js` 自己启动 `mchprs.exe` 时，先删除本次槽位用到的
  `world/plots/p<x>,<z>` 持久化文件，保证每个槽位从空 plot 开始；删除失败按
  harness 错误退出。若端口上已有外部 MCHPRS 在运行，沿用旧约定不停止它，但
  打印警告说明其内存中的 plot 不会被清理、要干净回归需重启 MCHPRS。

### 3. `run_spec.js`：真实 base 上拒绝越界粘贴（退出码 2）

- 在 `//load` 之前按实际 `base`（mineflayer 落点）读取 `.schem` 尺寸并检测
  `plotOverflow`；越界直接抛错，由入口统一转成退出码 `2`，并提示改用
  `node vanilla/run_vanilla_spec.js <spec>` 在官方 1.20.4 验证。
- 正常打印 `[schem] <name> <W>x<H>x<L>`，方便对照 `[base]` 排查槽位。

### 4. `/radvance` 等待服务器确认（消除客户端缓存竞态）

- `run_spec.js` 新增 `advance(ticks)`：发送 `/radvance N` 前先监听
  `bot.on('message')` 中匹配 `/Plot has been advanced by \d+ ticks/` 的服务器
  聊天确认（超时 `max(30 s, N × 200 ms)`），收到确认后再等 150 ms 让方块更新
  数据包进入客户端缓存。
- `paste()` 的 `settleTicks`、顺序 spec 的 `steps` 和真值表 spec 的
  `advanceTicks` 三处 `/radvance` 统一走 `advance()`，删除固定的 500 ms 等待。

### 5. `README.md` 同步

- 说明 512 格 plot 边界、4 个越界板卡、SKIP 语义与退出码、官方 1.20.4
  handoff 命令，以及持久化 plot 清理与外部已启动服务器的注意事项。
- 把 M5-b 时期“MCHPRS 对 auto_* 大板不可复现”的说明更新为阶段 3 的两个
  根因（固定等待竞态、持久化 plot 残留）与当前行为；vanilla 仍是最终裁决。

## 验证

- `node --test test/mchprs_plot.test.js`：4/4 通过。
- `node --check mchprs_plot.js run_all.js run_spec.js test/mchprs_plot.test.js`：
  全部通过。
- 干净状态（无残留 plot 文件）下全量 `node run_all.js`：
  - 执行 30 个 spec，全部符合预期（28 个正例 PASS / 2 个负例 FAIL）；
  - 4 个越界板卡显式 SKIP 并打印 handoff：
    `auto_add3.json`（431×4×18 @ 3172,612）、`auto_add4.json`（791×4×46 @
    3684,612）、`auto_deco45.json`（751×4×29 @ 1124,1124）、
    `auto_seven_seg.json`（687×4×146 @ 3172,1124）；
  - 退出码 `0`（SKIP 仍由官方 1.20.4 裁决）。
- 持久化污染复现：槽位 `(5, 2)`（`auto_parity3`，原点 `2660,80,1124`）在
  清理 `world/plots/p5,2` 前稳定 `[result] FAIL 5/8`，移走该文件后同一服务器
  与原点 `[result] PASS 8/8`；自启动服务器的 `run_all.js` 现在自动完成同样的
  清理。
- `run_spec.js` 越界保护：`RF_ORIGIN=612,80,612 node run_spec.js
  specs/auto_add3.json` 在粘贴前以退出码 `2` 拒绝并给出跨 plot 提示；
  `and2` 4/4、`counter1` 2/2 等合法 spec 照常执行。
- `/radvance` 确认修复：`RF_ORIGIN=4196,80,612 node run_spec.js
  specs/auto_add8.json` 在干净 plot 上 64/64 PASS（修复前同场景出现 case #39
  的 63/64 中途读数）；`paste()` 的 `settleTicks` 与顺序 spec 的 `steps`
  都能在服务器确认后正确读到输出（`counter1` 2/2）。
- 4 个越界板卡的官方 1.20.4 既有验收结论保持有效：`auto_add3` 64/64、
  `auto_add4` 256/256、`auto_deco45` 16/16、`auto_seven_seg` 16/16；阶段 5
  发布前已以全新 `--base` 逐块复验通过（`auto_add3` 64/64、`auto_deco45`
  16/16、`auto_seven_seg` 16/16、`auto_add4` 256/256，`RF_TICK_RATE=500`，
  见 [v1.0.0 发布说明](../announcement-v1.0.0.md)）。

## 后果

- MCHPRS 全量回归现在可以放心作为门禁：`run_all.js` 的 `30/30 + 4 SKIP` 不再
  依赖手工清 plot，也不会把截断板子的假结果当 PASS。
- SKIP 不代表通过；4 个宽板的结论只能来自官方 1.20.4，`run_all.js` 的汇总与
  handoff 列表在文案上明确区分。
- 外部已启动的 MCHPRS 不归 `run_all.js` 管理，其内存 plot 不会被清理；需要
  干净回归时应让 `run_all.js` 自己启动服务器或先重启外部服务器。
- 未改动 `redforge` 的任何编译/布线代码；`scripts/check_baseline.ps1` 的 9 份
  点阵屏基线哈希与 4 个宽板的既有验收结论不受影响。
