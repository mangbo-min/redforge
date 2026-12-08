# M5-a 技术报告：RedForge Studio 图形工作台

- 版本：开发中（M5-a）
- 日期：2026-12-07
- 相关：[ADR-0007](adr/0007-local-web-studio.md)

## 1. 目标

M4 已经能把 DSL 编译成真实红石，但所有操作都在终端里。M5-a 要解决的是**可用性**：

1. 在编辑器里写 `.rf`，有语法高亮、行号、快捷键；
2. 一键编译，诊断能按行跳转；
3. 一键物理构建，直接看到真实布局，而不是只知道“生成了文件”；
4. 产物 `.schem` 自动落盘，路径可见；
5. 不引入 npm、Electron 或外部 CDN。

## 2. 形态

```text
浏览器页面（内嵌 HTML/CSS/JS）
        │  HTTP / JSON，仅 127.0.0.1
        ▼
redforge gui（CLI 进程内的轻量 HTTP 服务）
        │  直接函数调用
        ▼
redforge-core：编译 → 位级展开 → NAND → 布局布线 → .schem
```

- 命令：`redforge gui`（别名 `studio`）。
- 端口：默认 `7878`，被占用时顺序尝试后 20 个端口。
- 选项：`--port` / `--no-open` / `--dir`。
- 页面资源通过 `include_str!` 编入二进制；服务器只读取项目目录里的 `examples/`。

选择这个形态的取舍见 ADR-0007：先以最低依赖打通闭环，未来可以套 Tauri 或接 MCP。

## 3. 后端

### 3.1 HTTP 服务

`crates/cli/src/studio.rs` 只使用标准库 `TcpListener` / `TcpStream`：

- 每个连接一个线程，读取请求头和 `Content-Length` 指定的请求体；
- 请求体上限 4 MB，请求头上限 64 KB，读超时 60 秒；
- 响应统一带 `Content-Length`、`Connection: close`、`Cache-Control: no-store`；
- 只绑定 `127.0.0.1`，不接受外部连接。

没有引入 `axum` / `tiny_http`，因为这里的并发量是“一个浏览器 + 一个用户”，
标准库足够，而且能让 CLI 保持零新增运行时依赖（只新增已在工作区锁文件里的
`serde` / `serde_json`）。

### 3.2 API

| 方法 | 路径 | 返回 |
| --- | --- | --- |
| GET | `/api/examples` | `["xor1", "counter1", ...]` |
| GET | `/api/example?name=xor1` | `{name, source}` |
| POST | `/api/compile` | `{ok, diags, stats, elapsedMs}` |
| POST | `/api/eval` | `{ok, diags, stats, inputs, outputs, elapsedMs}` 或 `{ok:false, error, stats}` |
| POST | `/api/physical` | `{ok, diags, stats, physical, layers, ports}` |
| POST | `/api/save` | `{ok, name, path}` |
| GET | `/api/health` | `{ok, name, version}` |

编译请求体：

```json
{ "source": "module ...", "top": null }
```

诊断是结构化 JSON，包含 `level` / `code` / `message` / `line` / `col`；前端用
`line` / `col` 直接定位编辑器光标。

物理构建成功后返回：

```json
{
  "physical": {
    "size": [223, 4, 17],
    "blocks": 2495,
    "nandCells": 19,
    "inputs": 2,
    "outputs": 1,
    "saved": "...\\redforge-out\\counter1.schem",
    "buildMs": 6400,
    "elapsedMs": 6500
  },
  "layers": [
    { "y": 0, "blocks": [[0, 0, "stone"], ...] },
    { "y": 1, "blocks": [[1, 9, "dust"], ...] }
  ]
}
```

`layers` 按 Y 分层，方块用 `[x, z, kind]` 压缩；kind 取
`stone` / `dust` / `repeater` / `torch` / `lamp` / `lever` / `block`。

同一响应还带 `ports`，列出物理端口坐标：

```json
{
  "ports": {
    "inputs": [{ "name": "a", "bit": 0, "kind": "lever", "x": 1, "y": 1, "z": 2 }],
    "outputs": [{ "name": "y", "bit": 0, "kind": "lamp", "x": 78, "y": 1, "z": 2 }]
  }
}
```

`/api/eval` 只做一次组合求值，请求体是 `{source, top, inputs}`，`inputs` 用
`{端口名: 整数或 0/1}`。纯组合电路返回每个输出的 `value` 与按位展开的 `bits`
（bit 0 在最低位）；时序设计会拒绝并说明“需要逐拍激励”。

### 3.3 文件与安全

- 示例名经过 `safe_stem` 白名单：字母、数字、`_`、`-`，最长 64，拒绝 `.` 开头；
- `/api/save` 只写 `examples/<name>.rf`，`../` 等路径遍历返回 400；
- 物理产物只写 `redforge-out/<module>.schem`；
- 导出时间戳固定为 0，同一份 DSL 的输出字节稳定。

当前没有登录态。防护依赖 loopback 绑定、JSON 请求体和文件名白名单；如果将来把
端口暴露到局域网，必须加 token 与 Origin 校验。

## 4. 前端

### 4.1 编辑器

没有引入 CodeMirror / Monaco。实现方式是三层叠放：

```text
行号槽（pre，独立滚动同步）
高亮层（pre，绝对定位，pointer-events: none）
输入层（textarea，文字透明、caret 可见）
```

- 输入层与高亮层使用同一套字体、字号、行高、padding、tab-size；
- 滚动时把 `scrollTop` / `scrollLeft` 同步给高亮层和行号槽；
- 高亮扫描器识别 `//`、`/* */`、字符串、数字（含 `1'b0` / `8'hFF`）和关键字；
- Tab 插入两个空格，Shift+Tab 删除行首两个空格，Enter 自动继承缩进并在 `{` 后
  增加一级；
- Ctrl+Enter 编译，Ctrl+S 保存，状态栏显示行列与当前模块。

这个方案的上限是“纯文本 + 单色光标”，没有自动补全和语义高亮；但输入法、撤销、
选择、滚动都是浏览器原生行为，第一版足够稳。

### 4.2 诊断与统计

- 诊断列表按错误/警告着色，点击跳到对应行列；
- 统计面板显示模块、信号数、位级门数、DFF、NAND、是否时序、输入/输出端口；
- 物理构建后追加尺寸、方块数、NAND 单元数、物理端口、构建耗时和保存路径。

### 4.3 布局预览

- Canvas 按 `x × z` 俯视绘制，当前 Y 层全色显示；
- “叠加全部层”把其他层降到 16% 透明度，当前层置顶；
- Y 层滑杆选择层号，默认选“非石头方块最多”的逻辑层；
- 缩放支持“适应宽度”和 1/2/3/4/6/8 px；
- 图例区分石头、红石线、中继器、火把、红石灯、拉杆、红石块。

“适应宽度”使用浮点缩放，宽度始终贴合面板；大板不会出现横向滚动条。

### 4.4 I/O 面板与七段预览

- 编译后按端口宽度生成输入控件：1 位端口是复选框，多位端口是带上下界的数字框；
- “求值”把当前激励发给 `/api/eval`，组合电路立即回填输出值、十六进制和二进制位；
- 编译纯组合电路后会自动求值一次，省去手动点按钮；
- 输出里有名为 `seg`、宽度为 7 的端口时，额外在 Canvas 上按 `seg[0..6] = a.b.c.d.e.f.g`
  画出七段数码管，点亮的段用红色发光，未点亮段保留暗色轮廓；
- 物理构建后 `ports` 渲染成“输入（拉杆）/ 输出（红石灯）”坐标表，坐标格式为
  `(x, y, z)`，与 `redforge physical` 的终端输出一致。

七段预览是**纯组合**的软件可视化，不需要显存；实体套件见下一节，点阵大屏是单独
项目：主电路只通过 `addr/data/we` 写显存，扫描刷新由显示控制器负责。

### 4.5 实体七段套件

`physical::build::OutputStyle` 增加 `SevenSegment`：当输出正好是名为 `seg` 的 7 位
端口、且 NAND 门数不超过 32 时，构建器自动把 7 盏红石灯按 a–g 摆放：

```text
            a
        f       b
            g
        e       c
            d
```

- 每段一盏灯，灯位间距 4 格，保证馈线和隔离石不会碰到别的段；
- 每段从灯西侧单独进线：预置一格馈线，再往西一格作为 A* 终点；
- 馈线北/南放石头。若这两格让别的网络落脚，红石线会变成 T 形；MCHPRS 和原版
  都不会把 T 形线当作“直通”去点亮正东的灯（实测：馈线有电、灯不亮）；
- 石头只占逻辑平面和一层桥的位置，二层桥仍可从上方跨过，避免把面板封死；
- 大译码器默认保留灯列，防止 155 门设计把板面拉宽后 A* 搜索急剧变慢。

`examples/seven_seg_kit.rf` 是最小验收设计：`seg_in[6:0]` 直接驱动 `seg[6:0]`，
没有逻辑门，专门验证灯位、馈线方向和隔离石。对应的 harness spec 覆盖全灭、全亮、
单段和 0–9 图案共 18 个用例。

### 4.6 学习面板与白话运算符

为了降低入门门槛，DSL 在保留 Verilog 子集的同时增加了白话运算符：

| 白话 | 等价符号 |
| --- | --- |
| `a and b` | `a & b` |
| `a or b` | `a \| b` |
| `a xor b` | `a ^ b` |
| `not a` | `~a` |

它们在词法层被识别为关键字，直接映射到同一套 `BinOp` / `UnOp`，因此语义、位宽
推断、NAND 降级和物理后端都无需改动。`or` 仍然可以出现在敏感列表
`always @(posedge clk or negedge rst_n)` 中。

Studio 新增「学习」标签页：

- **真值表生成器**：2 输入、4 行输出可点选，实时生成 `assign` 最小项表达式
  （全 0 输出 `1'b0`，全 1 输出 `1'b1`），一键载入编辑器；
- **运算符速查**：白话写法与符号写法对照；
- **最小模板**：可直接载入的 `my_logic` 示例；
- **常见错误**：分号、`assign`/`reg`、`=`/`<=`、位宽、`case default`。

配套的零基础教程是 [DSL 入门指南](dsl-beginner-guide.md)。

## 5. 验证

### 5.1 单元测试

`cargo test -p redforge-cli` 新增 9 个测试：

- `percent_decodes_utf8_and_plus`
- `compile_endpoint_accepts_valid_source`
- `compile_endpoint_reports_syntax_errors`
- `save_rejects_path_traversal`
- `safe_stem_accepts_common_names`
- `eval_endpoint_evaluates_combinational_logic`
- `eval_endpoint_rejects_sequential_designs`
- `eval_endpoint_decodes_seven_segment_digit`
- `physical_endpoint_returns_port_coordinates`

### 5.2 端到端手测

用 `redforge gui --no-open --port 7878` 启动，浏览器实际打开页面：

| 操作 | 结果 |
| --- | --- |
| 打开首页 | 200，无 console error |
| 加载 `xor1` | 编译通过，4 个 NAND，0 诊断 |
| 物理构建 `xor1` | 79×4×13，480 方块，约 34–40 ms |
| 加载 `counter1` | 编译通过，1 个 DFF，13 个 NAND，时序 |
| 物理构建 `counter1` | 223×4×17，2495 方块，约 6.5–8.5 s |
| 导出 | `redforge-out/counter1.schem` 写入成功 |
| 语法错误 | 返回 E2002 诊断，行号可跳转 |
| 路径遍历保存 | 400，拒绝 `../evil` |
| 求值 `xor1` a=1,b=0 | `y=1`，1 个 NAND |
| 求值 `seven_seg` value=3 | `seg=79`（`0b1001111`），数码管画出“3” |
| 求值 `counter1` | 返回“时序设计暂不支持组合求值”，不报 panic |
| 物理端口 `xor1` | `a[0]→(1,1,2)`、`b[0]→(1,1,5)`、`y[0]→(78,1,2)` |
| 实体七段 `seven_seg_kit` | 56×4×24，812 方块；MCHPRS 与官方 1.20.4 均 18/18 通过 |

`counter1` 的物理结果与 M4 验收板一致：同一份 DSL、同一套布线器、同样的
223×4×17 / 2495 方块。

## 6. 已知限制

- **单文件**：没有工程文件、文件树、多模块切换；顶层模块只能手动填名字。
- **没有逐拍波形**：组合求值已接入 I/O 面板，但时序设计的逐拍激励和波形图还没做。
- **实体七段只覆盖小设计**：套件本身已验收，但 155 门级 0–9 译码器仍走灯列；
  大译码器的紧凑板面/分块是后续工作。
- **同步构建**：大板会一直占用一个 HTTP 连接；刷新页面不会取消后端构建。
- **不是原生窗口**：浏览器标签页形态，离线可用，但需要浏览器。
- **没有登录态**：只适合本机；暴露到局域网前必须补认证。

## 7. 下一步

- **M5-b**：多文件工程、时序设计的逐拍波形/时钟激励面板、构建任务化（轮询或 SSE）、
  失败定位。
- **大译码器物理论证**：把 155 门级七段译码器压进可接受的板面，或拆成多个可拼接
  的显示模块；点阵屏继续作为独立项目，自带帧缓冲/显存。
- **P2 键盘**：现成作品多为地图/存档且多为保留权利，格式和授权都不适合直接复用；
  先自行设计矩阵扫描键盘，或确认授权后再集成。
- **M6**：MCP Server + AI 面板，让 AI 读写 `.rf`、拿结构化诊断、跑 harness 并
  自动修复。

## 8. 复现

```powershell
cargo run -p redforge-cli -- gui
# 或
cargo run -p redforge-cli -- gui --port 7878 --no-open
```

打开 `http://127.0.0.1:7878/`，选择 `counter1`，点“物理构建”。
