# RedForge v1.0.0：真正可依赖的 DSL 前端与回归工具链

发布日期：2026-12-28

M1–M6 与 P3 点阵屏让 RedForge 能写、能看、能导出、能在原版 Minecraft 里跑。
v1.0.0 补齐的是“日常拿来做设计”和“敢拿来当门禁”之间的差距：DSL 前端加入
编译期循环、组合函数、标准单元显式实例化与模块级红石选项；物理后端修掉常量
源短接并让时序网表能走协商式布线兜底；harness 全量回归不再把被 512 格 plot
截断的板子当成 PASS。已验收的点阵屏九份基线仍逐字节不变。

本次发布对应 v1.0 阶段 0–5，完整方案见
[ADR-0011](adr/0011-dsl-control-flow-and-cells.md)、
[ADR-0012](adr/0012-routing-boundary-fixes.md) 与
[ADR-0013](adr/0013-harness-full-regression.md)。

## DSL 前端（v1.0 阶段 0–1）

- **编译期 `for`**：支持模块级 generate 风格循环、`always` 过程块内循环与组合
  函数体内循环；循环头初值/条件/步进必须是编译期常量，允许 `for (integer i = 0; ...)`
  与 `genvar` 前缀；单循环最多展开 4096 次。模块级循环体的 `wire`/`cell` 自动
  加迭代后缀防止重名。
- **组合函数 `function`**：模块内定义，按值内联，带独立局部作用域；禁止递归、
  非阻塞赋值与隐式写模块信号；函数名作为返回变量。
- **标准单元 `cell rs_*`**：可显式实例化内置的 `rs_not`、`rs_buf`、`rs_and2`、
  `rs_or2`、`rs_xor2`、`rs_nand2`、`rs_nor2`、`rs_mux2`、`rs_dff`，严格检查
  1 位端口。显式单元覆盖按风格自动选择的单元；`rs_dff` 的 `rst` 为可选高有效
  异步复位。
- **模块属性 `@redstone(...)`**：`style = "compact" | "readable"`、
  `output = "columns" | "seven_seg"`、`layout = "auto" | "layered" | "linear"`。
  优先级为显式 CLI/Studio/MCP 参数 > 模块属性 > 自动默认；非法值/未知键分别
  以 `W3010`/`W3011` 告警后忽略。
- 新错误码：`E2011`–`E2016`、`E3010`–`E3014`、`E4100`、`E5110`、`E5111`，
  均给出可定位的诊断。示例见 `examples/functions_for.rf`、
  `examples/stdcell_full_adder.rf`、`examples/stdcell_dff.rf`。

## 64 字符点阵屏字库

- 新增内置软件字库 `RF8x8-64`：64 个 8×8 字形（ASCII `0x20..=0x5F`，6 位索引，
  小写折叠）。
- 8×8 点阵屏每页显示 1 个字；16×16 点阵屏按 2×2 宫格每页显示 4 个字；
  4×4 不支持文本。单次文本上限 32 字符。
- CLI `redforge dot_matrix --text "..."`、MCP `text` 与 Studio 文本框只影响文本
  时序用例的期望输出，不修改任何已验收板卡几何；不传 `text` 时产物与基线逐字节
  一致。

## 物理后端边界修复（阶段 2）

- **常量源独立夹具**：`Signal::Const` 不再与 `Input(0)` 共用 `(2, 2)` 源格。
  常量 1 使用专用常开拉杆 + 红石线，常量 0 使用悬空红石线，仅在常量网络实际
  驱动门输入时生成。修复了带常量折叠复位的触发器/时序板在源格短接的问题；
  无常量网络的板子几何逐字节不变。
- **时序网表协商式布线兜底**：正常独占路由与拆线重布全部失败后，时序网表在
  `linear` 且估算面积不超过 80 000 格时可进入 PathFinder 风格协商兜底（150 轮
  上限，确定性扰动）。`async_toggle_cells`、`counter2_async`（新增示例）与
  `password_lock` 现已布通并通过 `verify()`。
- 既有已验收示例（`counter1`、`register1`、`dff_simple`、`reset_rails`、
  `full_adder`、`counter2`、`stdcell_dff`、`stdcell_full_adder`）与点阵屏九份
  基线逐字节不变。

## 工具链与文档（阶段 3–4）

- **`redstone-harness` 全量回归**：新增共享 `mchprs_plot.js` 检测 MCHPRS
  512×512 plot 越界；4 个超宽板卡（`auto_add3`、`auto_add4`、`auto_deco45`、
  `auto_seven_seg`）在 `run_all.js` 中显式 `SKIP` 并打印官方 1.20.4 验收命令，
  不再给出截断后的假结果。`run_spec.js` 拒绝越界粘贴（退出码 2）。
- `run_all.js` 自启动服务器前清理本次槽位的持久化 `world/plots/p<x>,<z>`，
  避免旧板残留耦合；`run_spec.js` 在 `/radvance` 后等待服务器确认再读输出，
  消除长推进的客户端缓存竞态。干净全量结果：**30/30 可执行 spec 符合预期
  （28 正例 + 2 负例），4 个越界板卡显式 SKIP，退出码 0**。
- **LSP / Studio**：关键字与词法器对齐为 23 个，补全与高亮覆盖 9 个 `rs_*`
  标准单元和 `@redstone`（`@` 触发字符）；索引支持 `function` 声明/参数以及
  `integer`/`genvar` 循环变量。索引仍是模块级扁平模型，细节见
  [LSP 文档](lsp.md)。
- **文档**：更新 [DSL 入门指南](dsl-beginner-guide.md)、[MCP 使用指南](mcp.md)、
  [LSP 文档](lsp.md) 与 README 特性表/路线图；新增 ADR-0013。

## 验证

- `scripts/check_baseline.ps1`：点阵屏 4×4 / 8×8 / 16×16 九份产物 **9/9** SHA-256
  一致。
- `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`、
  `cargo test --workspace` 全部通过；`node --check crates/cli/assets/studio.js` 通过。
- release ignored 回归：`dot_matrix_16x16` 与 `dot_matrix_8x8` 通过。
- `redstone-harness`：`node --check mchprs_plot.js run_all.js run_spec.js`、
  `node --test test/mchprs_plot.test.js`（4/4）通过；`node run_all.js` 见上。
- **官方 1.20.4 最终验收**（`RF_TICK_RATE=500`，每个板卡独立全新 `--base`）：

| 板卡 / spec | `--base` | 结果 |
| --- | --- | --- |
| `auto_add3`（越界板卡复验） | `-12000,-60,8000` | **PASS 64/64** |
| `auto_deco45`（越界板卡复验） | `-10000,-60,8000` | **PASS 16/16** |
| `auto_seven_seg`（越界板卡复验） | `-8000,-60,8000` | **PASS 16/16** |
| `auto_add4`（越界板卡复验） | `-5000,-60,8000` | **PASS 256/256** |
| `auto_add8` | `10000,-60,8000` | **PASS 64/64** |
| `dot_matrix_4x4` | `12000,-60,-4000` | **PASS 2/2** |
| `dot_matrix_8x8` | `14000,-60,-4000` | **PASS 2/2** |
| `dot_matrix_16x16` | `16000,-60,-4000` | **PASS 2/2** |
| `register1` | `18000,-60,4000` | **PASS 3/3** |
| `counter1` | `18200,-60,4000` | **PASS 2/2** |
| `dff_simple` | `18400,-60,4000` | **PASS 2/2** |
| `vanilla/features.js`（QC/更新顺序/0-tick/锁定等） | — | **16/16** |

- 所有 spec 退出码均为 `0`；4 个 MCHPRS 越界板卡在官方 1.20.4 上以全新
  `--base` 复验全部通过，`auto_add8` 与三块点阵屏也再次确认通过。

## 边界（明确不支持）

- DSL：除法/取模 `E5001`、动态移位 `E5002`、超过 16 位的乘法 `E5003`。
- 显示：32×32 及以上点阵屏、灰度/彩色、通用显存编译器。
- MCP：只有本地 stdio，不含 HTTP/SSE、远程鉴权与并发调度。
- 时序：没有静态时序分析（STA）与 setup/hold 证明；`physical::sim` 只做逻辑级
  逐拍回归；新增设计仍需补时序 spec 并以官方 1.20.4 实测为最终裁决。

## 升级说明

- workspace 与二进制版本升为 `1.0.0`；DSL 与导出格式向后兼容，已有 `.rf`、
  `.schem`、`.litematic` 与 harness spec 无需迁移。
- 不传 `text` 时点阵屏产物与 v0.2.0-m6 / P3 基线一致。

细节见 [README](../README.md)、[MCP 使用指南](mcp.md)、
[DSL 入门指南](dsl-beginner-guide.md) 与 [ADR 目录](adr/)。
