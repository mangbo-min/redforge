# ADR-0004：结构文件导出（`.litematic` / `.schem`）

- 状态：已采纳（M3-a）
- 日期：2026-11-26
- 决策者：RedForge 项目组

## 背景

M3 要把布局结果变成 Minecraft 能加载的文件。验收需要同时满足：

1. 文件格式合法，主流工具能独立打开并正确统计方块；
2. 导出可复现（相同输入、相同时间戳参数 → 逐字节相同）；
3. 不引入 GPL 代码或重量级依赖，保持核心库可移植；
4. 明确当前产物是**结构可视化**，不能让使用者误以为已经是可运行红石电路。

候选格式有 Litematica（`.litematic`）、Sponge Schematic v3（`.schem`）与 Minecraft
原生结构（`.nbt`）。前者是红石社区最常用的查看格式，后者被 WorldEdit / 服务器插件
广泛支持；原生结构缺少调色板与元数据，不适合作为交付格式。

## 决策

**同时导出 `.litematic`（主格式）与 `.schem`（Sponge v3，次格式），共用同一套体素网格；
NBT 读写自研，不链接 Litematica 或 Sponge 的实现代码。**

CLI 由输出扩展名选择格式：`.schem` → Sponge v3，其余（默认 `.litematic`）→ Litematica。

### 1. 自研 NBT

`crates/core/src/nbt.rs` 实现 Java 版大端 NBT 的 12 种标签、compound 有序保存、
列表元素类型推断与完整解析器。选择自研而不是引第三方库的原因：

- 导出只需写入，读回仅用于测试和独立校验，API 面很小；
- compound 用 `Vec<(String, Tag)>` 保持插入顺序，保证字节级可复现；
- 解析器让测试可以不依赖外部工具就完成往返校验，同时保留 litemapy / nbtlib
  的独立交叉验证。

NBT 字符串按 UTF-8 字节写长度，符合 Java 版规范；根标签必须是 compound。

### 2. 体素网格与坐标

布局坐标 `(x, y, z)` 中 `z` 是布线层、`y` 是平面行。导出时映射为结构坐标：

```
结构 x = 布局 x
结构 y = 布局 z + 1      （y=0 留作基板）
结构 z = 布局 y
```

- 最底层 `y=0` 铺满 `minecraft:stone`，作为可视基板并避免悬空方块；
- 单元 footprint 的 `z` 分量（高度）在此阶段终于生效，按 `(dx, dy, dz)` 填成实心块；
- 网格尺寸为 `(size_x + 1, size_z + 2, size_y + 1)`，与 CLI 打印的 `x, y, z` 一致。

内部索引顺序为 `(y * size_z + z) * size_x + x`，即 **x 最快、其次 z、最后 y**。
这与 Litematica 的 `BlockStates` 索引顺序一致；Sponge v3 的
`i = x + z * Width + y * Width * Length` 展开后也是同一顺序，因此两种格式可共享网格。

### 3. 方块映射（结构可视化）

| 布局对象 | 方块 | 说明 |
| --- | --- | --- |
| 输入端口 |  lime_concrete | 绿色系表示信号入口 |
| 输出端口 |  green_concrete | |
| 常量 1 / 0 |  redstone_block / black_concrete | |
| `rs_not` … `rs_dff` | 白/浅灰/红/蓝/橙/品红/青/黄/紫混凝土 | 一种单元一种颜色 |
| 线网 | 按层号循环取 16 色染色玻璃 | 同层同色，便于观察层压缩效果 |
| 中继器 |  `minecraft:repeater[delay=1,facing=…]` | 仅作位置标记 |
| 基板 |  `minecraft:stone` | |

中继器 `facing` 只允许水平四向：X 轴 → `east`，Y 轴 → `south`，Z 轴兜底为 `east`；
竖直段本身不生成中继器，只形成玻璃柱。注意 MC 的 `facing` 定义是「从输出侧指向
输入侧」，与直觉相反；此处朝向仅用于可视化，不代表信号方向，M3-b 必须按实际
信号流向设置。

**这不是电气可运行电路。** 单元内部没有红石门级实现，玻璃柱也不是合法红石走线；
导出物用于检查布局、层数、密度与走线拓扑。真实红石单元模板与合法换层规则是 M3-b 的范围。

### 4. Litematica 编码

- 根字段：`MinecraftDataVersion=3465`（1.20.1）、`Version=6`、`SubVersion=1`；
- `Regions.main` 含 `Position`、`Size`、`BlockStatePalette`、`BlockStates`、
  `Entities`/`TileEntities`/`PendingBlockTicks`/`PendingFluidTicks` 空列表；
- `Palette[0]` 永远是 `minecraft:air`，其余按首次出现顺序追加；
- 位宽 `bits = max(2, ceil(log2(palette.len())))`，跨 long 紧排（低位在前）；
  `BlockStates` 长度为 `ceil(volume * bits / 64)`；
- `Metadata` 写入 `RegionCount`、`TotalVolume`、`TotalBlocks`、`EnclosingSize`、
  `TimeCreated`/`TimeModified` 与 `Software`；
- 整体 gzip。

### 5. Sponge v3 编码

- 根为 `{ Schematic: … }`，`Version=3`、`DataVersion=3465`；
- `Width`/`Height`/`Length` 为 Short，`Offset=[0,0,0]`；
- `Blocks.Palette` 是「方块状态字符串 → 索引」的 compound，
  字符串形如 `minecraft:repeater[delay=1,facing=east]`；
- `Blocks.Data` 为 varint 流，按上述 x→z→y 顺序写入；
- `Metadata` 写 `Name`/`Author`/`Description`/`Date`/`Software`；
- 整体 gzip。

## 验证

- Rust 集成测试（`crates/core/tests/export.rs`）：元数据、调色板首项、索引范围、
  基板完整性、`TotalBlocks` 与逐格统计一致、两种格式的确定性、非法布局拒绝导出；
  并断言中继器属性完整、导出数量与布局一致（中继器必须覆盖同位置的线网方块，
  早期使用 `set_if_empty` 会让中继器被玻璃挡住而完全不出现）。
- litemapy 独立回读 `adder8.litematic`：`150×41×115`、25 个调色板项、
  26,466 个非空气方块（基板 17,250 块、中继器 291 个）。
- nbtlib 独立回读 `adder8.schem`：`Version=3`、`DataVersion=3465`、
  Data 长度 707,250 与体积一致、调色板 25 项、逐方块计数与 `.litematic` 完全一致。
- MCHPRS 1.20.4 独立加载 `adder8.schem`：`//load` 成功，粘贴后
  `stone` 基板与 `minecraft:repeater[delay=1,facing=east,locked=false,powered=false]`
  均能落到正确坐标（这是发现中继器被线网覆盖、以及 `smooth_stone` 不被服务端
  识别两个问题的来源）。

## 理由

- **一网格两格式**：坐标、调色板、打包逻辑只实现一次，降低两套编码走样的风险；
- **无 Litematica 源码依赖**：格式是公开的 NBT 约定，自研实现避免 GPL 传染与
  版本升级耦合；
- **确定性**：调色板按首次出现排序、compound 有序、时间戳可注入，
  测试才能做逐字节比较；
- **`.schem` 成本低**：复用网格后只多一个 varint 编码与字段映射，
  却让 WorldEdit / 服务器工具链直接可用。

## 代价与边界

- 位图式导出比真实红石电路大：`adder8` 为 707,250 格、`.litematic` 约 13.7 KB
  （gzip 后），`.schem` 约 6.6 KB；加载后实体方块数远少于格数；
- 16 色玻璃只能区分 16 层，超过 16 层会循环复用颜色，层次仍可从 y 坐标读出；
- Sponge v3 只支持 Short 尺寸，超过 32,767 格会返回 `TooLarge`；
  Litematica 分支按 i32 检查；
- 中继器朝向在竖直段无意义，且 `delay` 固定为 1，不代表真实时序；
- 基板是额外一层，若后续需要与真实布线对齐，应在 M3-b 重新定义原点。

## 影响

- `crates/core/src/nbt.rs`：NBT 读写与测试；
- `crates/core/src/export.rs`：`VoxelGrid`、方块映射、`export_litematic`、`export_sponge`；
- `crates/core/tests/export.rs`：格式与内容校验；
- `crates/cli/src/main.rs`：`export` 命令按扩展名选择格式；
- 新增错误：`InvalidLayout(n)`（布局自校验失败）、`TooLarge`（尺寸超范围），
  无新增 `Exxxx` 诊断码。

M3-b 将替换 `cell_block` 与线网映射：为标准单元提供真实红石模板，
并让换层只发生在合法的阶梯/中继器位置；届时本 ADR 的「结构可视化」定位需要复核。
