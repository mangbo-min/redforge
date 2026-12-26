//! P3 点阵屏：独立 4×4 / 8×8 / 16×16 帧缓冲 + 扫描显示控制器。
//!
//! 这是 P3 的第一个可验收硬件模块，刻意做成一个**独立子系统**：外部主电路
//! 只通过写总线（`addr` / `data` / `we`）改显存，扫描刷新和红石灯驱动由模块
//! 内部的显示控制器完成。这样以后做更大尺寸时，主电路接口不变。
//!
//! 4×4 规格（已验收的 MVP）：
//! * 端口：`clk`、`rst`、`we`、`addr[1:0]`、`data[3:0]`；`rst` 在 `clk`
//!   上升沿同步把扫描计数器清零到 `row0`；
//! * 显存：4 行 × 4 位；`we=1` 时 `addr` 选中的行对 `data` 透明，`we=0`
//!   时锁存（行内 4 位一起写）。电平透明锁存要求 `we=0` 时再改 `addr/data`，
//!   先拉高 `we` 写入、再拉低锁存，避免透明窗口里换地址造成脏写；
//! * 显示控制器：显存外再放一级 4×4 **显示锁存器**，用 2 位 Johnson 计数器
//!   在 `clk` 上升沿依次扫描 0→1→2→3 行，被选中的行透明跟随显存位，
//!   其余行保持；扫描完 4 行后 16 盏灯稳定显示整帧；扫描过程中灯不熄灭。
//!   从级锁存脚不是直接用 `!clk`，而是在上升沿后开一个短选通脉冲，避开
//!   主/从锁存器在下降沿的重叠竞争（详见 `build_4x4` 第 3 节）。
//!
//! 8×8 规格（[`build_8x8`]）：
//!
//! * 端口：`clk`、`rst`、`we`、`addr[2:0]`、`data[7:0]`；
//! * 显存与显示锁存均为 8 行 × 8 位，扫描控制器用 3 位同步二进制计数器 +
//!   低两位 2→4 预译码 + 最高位 `disp_en` 门控产生 8 路行选通；写地址用低两位
//!   2→4 预译码 + 最高位与 `we` 门控产生 8 路 `lock_v`；
//! * 沿用 16×16 的上下/左右分半低延迟布局与 14 级消隐链，只取 16×16 网格的
//!   前 4 行/列位置，每步预算同样为 400 tick。
//!
//! 16×16 规格（[`build_16x16`]）：
//!
//! * 端口：`clk`、`rst`、`we`、`addr[3:0]`、`data[15:0]`；
//! * 显存与显示锁存都是 16 行 × 16 位，扫描控制器用 4 位二进制计数器 +
//!   两级预译码产生 16 路行选通；写地址同样预译码产生 16 路 `lock_v`；
//! * 从级锁存仍使用同一个短选通脉冲，`rst` 同步清零到 `row0`；
//! * 二进制计数器一次可能翻多位，组合译码会短暂选中别的行。显示锁存因此
//!   加了选通门控：`disp_en` 由 14 级反相链展宽选通脉冲后取反，`hi{k}_g =
//!   AND(hi{k}, disp_en)`，选通期间所有显示锁存强制锁闭，等计数器与译码稳定
//!   后再打开被选中的行；DFF 的 `lock_b` 另经 4 级反相缓冲延迟，保证消隐
//!   先于计数位变化生效。
//! * 低延迟平面布局：像素按上下/左右各拆成两半，控制器带插在中间；每行在
//!   中央通道放显示左/右与写入左/右四个局部行选通门，数据拉杆分布到各列
//!   上方，控制/地址拉杆放在中央空隙，把 16×16 验收步长从 800 tick 压到
//!   400 tick。
//!
//! 为什么用这个结构：
//!
//! * 显存和显示锁存器都用 1 位**中继器锁存单元**（中继器被侧向中继器锁住时
//!   输出冻结），比通用 NAND 主从 DFF 小得多，适合阵列化；
//! * 锁存器是电平透明的，写总线和扫描都是“选中即透明、离开即锁存”，不需要
//!   额外的边沿检测或全局写脉冲（只有扫描计数器的边沿由短选通脉冲实现）；
//! * 所有单元由确定性的网格布局 + 现有 A* 路由器互连，生成后仍走
//!   [`PhysicalGrid::verify_with_allowed_locks`]（仅放行阵列里刻意的锁定对）
//!   与真实红石验收。
//!
//! 边界：4×4、8×8 和 16×16 都是单色 1 位/像素的独立显示模块，不是通用显存编译器；
//! DSL 还没有数组/动态索引，点阵屏暂时通过专用构建器生成。
//!
//! English summary: P3 dot matrix displays are independent monochrome
//! frame-buffer modules. A 4×4 variant uses a 2-bit Johnson scan counter,
//! while the 8×8 variant uses a 3-bit synchronous binary counter and the
//! 16×16 variant uses a 4-bit synchronous binary counter; the larger variants
//! use two-stage row/write decoding. Because a binary counter can flip several
//! bits at once, the display latches are blanked by `disp_en` (a stretched
//! strobe from a 14-stage inverter chain, NAND-gated into local row selects)
//! while the counter and decoders settle; the DFF `lock_b` path has a
//! 4-inverter delay buffer so blanking always asserts first. A split
//! top/bottom × left/right pixel floorplan with a central controller band and
//! local display/write row decoders in the central corridor brings the 16×16
//! acceptance step down from 800 to 400 ticks; the 8×8 reuses the same layout
//! core on the first four rows/columns and also runs at 400 ticks per step.
//! The external interface stays a simple `clk/rst/we + addr/data` bus; all
//! scanning and lamp driving happen inside the module. All boards export
//! Sponge `.schem` and Litematica `.litematic`.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use super::build::state_conflicts_with_other;
use super::cells::CellTemplate;
use super::route::{
    insert_tree_repeaters_acyclic, place_route, route_state_decode, route_state_index,
    route_tree_planned_readonly, RouteNode, RouteOptions, SoftCosts, MAX_LEVEL,
};
use super::{BlockPos, Dir4, PhysicalBlock, PhysicalError, PhysicalGrid, Shape};

/// 4×4 矩阵行数。
pub const ROWS: usize = 4;
/// 4×4 矩阵列数。
pub const COLS: usize = 4;
/// 8×8 矩阵行数。
pub const ROWS_8: usize = 8;
/// 8×8 矩阵列数。
pub const COLS_8: usize = 8;
/// 16×16 矩阵行数。
pub const ROWS_16: usize = 16;
/// 16×16 矩阵列数。
pub const COLS_16: usize = 16;

/// 像素行的纵向间距（也是 4 盏灯之间的间距）。
const ROW_PITCH: u32 = 16;
/// 像素列的横向间距。
const COL_PITCH: u32 = 16;
/// 4×4 左上角像素瓦片的锚点（显存主中继器所在格）。
const MATRIX_X: u32 = 40;
const MATRIX_Z: u32 = 16;
/// 4×4 板面尺寸（x, y, z）。控制器放在像素阵列下方，四周留出绕线边距。
const BOARD_WIDTH: u32 = 160;
const BOARD_DEPTH: u32 = 190;

/// 16×16 左上角像素瓦片的锚点。
const MATRIX_X_16: u32 = 24;
const MATRIX_Z_16: u32 = 16;
/// 16×16 的像素间距：16 格在 7×5 瓦片后仍留下布线通道，同时配合上下/左右
/// 分半布局把最远行选通走线压到旧布局的一半左右。
/// 16×16 pixel pitch: 16 leaves routing channels around each 7×5 tile and
/// the split top/bottom × left/right floorplan roughly halves the longest
/// row-select route.
const ROW_PITCH_16: u32 = 16;
const COL_PITCH_16: u32 = 16;
/// 左右两半像素之间的中央通道：容纳每行 4 个行选通/写选通译码门
/// （显示左/右、写入左/右）以及 4 个按四分之一阵列分布的高两位门控门。
/// Central corridor between the pixel halves: four local row/write NANDs per
/// row (display/write × left/right) plus four quadrant high-pair gate ANDs.
const CORRIDOR_16: u32 = 64;
/// 控制器带插入上下两半像素之间，使扫描/预译码到最远行的距离约 180 格。
/// The controller band sits between the two pixel halves, ~180 from any row.
const BOTTOM_ROWS_Z_16: u32 = 286;
/// 16×16 板面尺寸。
const BOARD_WIDTH_16: u32 = 352;
const BOARD_DEPTH_16: u32 = 420;

/// 8×8 板面尺寸：与 16×16 共用同一布线包络与核心坐标，实际产物按已放方块
/// 的包围盒裁切，因此 8×8 只会更小。
/// 8×8 board envelope: shares the 16×16 routing envelope and core coordinates;
/// the exported size is the bounding box of placed blocks, so 8×8 is smaller.
const BOARD_WIDTH_8: u32 = 352;
const BOARD_DEPTH_8: u32 = 420;

/// 一个输入端口位（拉杆和它驱动的源红石线格）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatrixInput {
    pub name: String,
    pub bit: usize,
    /// 拉杆位置 `(x, z)`，位于 `y=1`。
    pub lever: (u32, u32),
    /// 拉杆驱动的源红石线格，布线网络的起点。
    pub source: (u32, u32),
}

/// 一个输出灯位。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatrixPixel {
    pub row: usize,
    pub col: usize,
    /// 红石灯位置 `(x, z)`，位于 `y=1`。
    pub lamp: (u32, u32),
    /// harness spec 里使用的稳定端口名，例如 `pixel_r0_c0`。
    pub name: String,
}

/// 构建完成的点阵屏。
#[derive(Debug, Clone)]
pub struct DotMatrix {
    pub grid: PhysicalGrid,
    pub inputs: Vec<MatrixInput>,
    pub pixels: Vec<MatrixPixel>,
    pub rows: usize,
    pub cols: usize,
    /// `matrix[row][col]` → `pixels` 下标。
    pub matrix: Vec<Vec<usize>>,
    /// 板面网络数量，仅用于报告。
    pub nets: usize,
}

impl DotMatrix {
    /// 像素灯在 `y=1` 的方块坐标。
    pub fn lamp_pos(&self, row: usize, col: usize) -> BlockPos {
        let lamp = self.pixels[row * self.cols + col].lamp;
        BlockPos::new(lamp.0, 1, lamp.1)
    }

    /// 端口名（`clk` / `we` / `addr[0]` / `data[3]` 等）对应的拉杆坐标。
    pub fn input_lever(&self, name: &str, bit: usize) -> Option<(u32, u32)> {
        self.inputs
            .iter()
            .find(|p| p.name == name && p.bit == bit)
            .map(|p| p.lever)
    }
}

/// 构建失败原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DotMatrixError {
    /// 某个网络在限定板面内布不通。
    RouteFailed {
        net: String,
        source: (u32, u32),
        goal: (u32, u32),
    },
    /// 协商式布线在迭代上限内没有收敛到无冲突解。
    NotConverged { iterations: usize, conflicts: usize },
    /// 物化后的网格未通过物理结构自检。
    Physical(Vec<PhysicalError>),
}

impl std::fmt::Display for DotMatrixError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DotMatrixError::RouteFailed { net, source, goal } => {
                write!(f, "点阵屏网络 `{net}` 从 {source:?} 到 {goal:?} 布线失败")
            }
            DotMatrixError::NotConverged {
                iterations,
                conflicts,
            } => write!(
                f,
                "点阵屏协商布线在 {iterations} 轮后仍有 {conflicts} 个冲突格"
            ),
            DotMatrixError::Physical(errors) => write!(
                f,
                "点阵屏物理自检失败：{} 项，首项 {:?}",
                errors.len(),
                errors.first()
            ),
        }
    }
}

impl std::error::Error for DotMatrixError {}

fn dust() -> PhysicalBlock {
    PhysicalBlock::Dust {
        east: Shape::None,
        north: Shape::None,
        south: Shape::None,
        west: Shape::None,
    }
}

fn repeater(facing: Dir4) -> PhysicalBlock {
    PhysicalBlock::Repeater {
        delay: 1,
        facing,
        locked: false,
        powered: false,
    }
}

fn set_dust(grid: &mut PhysicalGrid, x: u32, z: u32) {
    grid.set(BlockPos::new(x, 1, z), dust());
}

/// 标准逻辑单元放置后的引脚。
struct LogicPin {
    /// 布线终点：端口西侧的红石线 stub。
    goal: (u32, u32),
    /// 模板自带的输入端口红石线格；与 stub 同属该输入网络。
    port: (u32, u32),
}

struct LogicPins {
    /// 输入引脚，顺序与 `CellTemplate::inputs` 一致。
    inputs: Vec<LogicPin>,
    /// 输出侧源红石线格（输出中继器东侧）。
    source: (u32, u32),
}

/// 两级主从中继器锁存 DFF 的引脚。
struct DffPins {
    /// `D` 输入红石线格。
    d: (u32, u32),
    /// 主级锁存脚：高电平锁住主级（`clk=0` 时透明）。
    lock_a: (u32, u32),
    /// 从级锁存脚：高电平锁住从级（`clk=1` 时透明）。
    lock_b: (u32, u32),
    /// `Q` 输出红石线格。
    q: (u32, u32),
}

struct SinkSpec {
    goal: (u32, u32),
    /// 该汇点附带的 own 格（例如模板输入端口本身）。
    own: Vec<(u32, u32)>,
}

struct NetSpec {
    source: Option<(u32, u32)>,
    sinks: Vec<SinkSpec>,
}

struct Builder {
    grid: PhysicalGrid,
    blocked: HashSet<(u32, u32)>,
    nets: HashMap<String, NetSpec>,
    /// 刻意使用中继器侧向锁定作为存储的单元位置；自检时只放行这些位置。
    intentional_locks: HashSet<(u32, u32)>,
    inputs: Vec<MatrixInput>,
    pixels: Vec<MatrixPixel>,
    rows: usize,
    cols: usize,
    row_z: Vec<u32>,
    col_x: Vec<u32>,
    width: u32,
    depth: u32,
    matrix: Vec<Vec<usize>>,
}

impl Builder {
    fn new(rows: usize, cols: usize, width: u32, depth: u32, matrix_x: u32, matrix_z: u32) -> Self {
        let row_z = (0..rows as u32).map(|r| matrix_z + r * ROW_PITCH).collect();
        let col_x = (0..cols as u32).map(|c| matrix_x + c * COL_PITCH).collect();
        Self::with_axes(rows, cols, width, depth, row_z, col_x)
    }

    fn with_axes(
        rows: usize,
        cols: usize,
        width: u32,
        depth: u32,
        row_z: Vec<u32>,
        col_x: Vec<u32>,
    ) -> Self {
        Self {
            grid: PhysicalGrid::new(),
            blocked: HashSet::new(),
            nets: HashMap::new(),
            intentional_locks: HashSet::new(),
            inputs: Vec::new(),
            pixels: Vec::new(),
            rows,
            cols,
            row_z,
            col_x,
            width,
            depth,
            matrix: vec![vec![0; cols]; rows],
        }
    }

    fn block_rect(&mut self, x0: u32, z0: u32, x1: u32, z1: u32) {
        for x in x0..=x1 {
            for z in z0..=z1 {
                self.blocked.insert((x, z));
            }
        }
    }

    fn block_around(&mut self, x: u32, z: u32) {
        if x > 0 {
            self.blocked.insert((x - 1, z));
        }
        if x + 1 < self.width {
            self.blocked.insert((x + 1, z));
        }
        if z > 0 {
            self.blocked.insert((x, z - 1));
        }
        if z + 1 < self.depth {
            self.blocked.insert((x, z + 1));
        }
    }

    fn define_source(&mut self, net: &str, source: (u32, u32)) {
        let spec = self.nets.entry(net.to_string()).or_insert_with(|| NetSpec {
            source: None,
            sinks: Vec::new(),
        });
        if let Some(old) = spec.source {
            assert_eq!(
                old, source,
                "网络 `{net}` 被定义了多个不同的源 {old:?} / {source:?}"
            );
        }
        spec.source = Some(source);
    }

    fn define_sink(&mut self, net: &str, goal: (u32, u32), own: &[(u32, u32)]) {
        self.nets
            .entry(net.to_string())
            .or_insert_with(|| NetSpec {
                source: None,
                sinks: Vec::new(),
            })
            .sinks
            .push(SinkSpec {
                goal,
                own: own.to_vec(),
            });
    }

    /// 输入拉杆 + 源红石线格。返回源格。
    fn input_lever(&mut self, name: &str, bit: usize, x: u32, z: u32) -> (u32, u32) {
        let lever = (x, z);
        let source = (x + 1, z);
        self.grid.set(
            BlockPos::new(x, 1, z),
            PhysicalBlock::Lever { powered: false },
        );
        set_dust(&mut self.grid, source.0, source.1);
        // 拉杆会直接连接四邻红石线；源格本身属于本网络（own 会放开），
        // 其余三面禁止别的网络落线。
        self.block_around(x, z);
        self.blocked.insert((x, z));
        self.inputs.push(MatrixInput {
            name: name.to_string(),
            bit,
            lever,
            source,
        });
        self.define_source(&input_net(name, bit), source);
        source
    }

    /// 放置标准逻辑单元：模板 + 输出恢复中继器 + 输出源格 + 输入接入格。
    ///
    /// 与 M3-c 构建器一致：单元输出口后加一级中继器，保证每个网络的源
    /// 都是满功率 15；输入侧在端口西侧留一格红石线 stub 作为布线终点。
    fn logic_cell(&mut self, template: &CellTemplate, origin: (u32, u32)) -> LogicPins {
        let cell = template.stamp(&mut self.grid, origin);
        self.blocked.extend(cell.blocked_cells());
        self.blocked.extend(cell.sensitive.iter().copied());

        // 输出引出线：端口 → 中继器 → 路由源。
        self.grid.set(
            BlockPos::new(cell.output.0 + 1, 1, cell.output.1),
            repeater(Dir4::West),
        );
        let source = (cell.output.0 + 2, cell.output.1);
        set_dust(&mut self.grid, source.0, source.1);

        let mut inputs = Vec::with_capacity(cell.inputs.len());
        for (_, port) in &cell.inputs {
            // 输入端口本身在单元包围盒里。北/南留空，避免别的线贴着内部端口。
            if port.1 > 0 {
                self.blocked.insert((port.0, port.1 - 1));
            }
            if port.1 + 1 < self.depth {
                self.blocked.insert((port.0, port.1 + 1));
            }
            let stub = (port.0 - 1, port.1);
            set_dust(&mut self.grid, stub.0, stub.1);
            inputs.push(LogicPin {
                goal: stub,
                port: *port,
            });
        }
        LogicPins { inputs, source }
    }

    /// 在 `(ax, az)` 放一个单像素：显存锁存 + 显示锁存 + 馈线 + 红石灯。
    fn pixel_tile(&mut self, row: usize, col: usize) {
        let ax = self.col_x[col];
        let az = self.row_z[row];

        // 显存锁存 Rv：西进东出，北侧锁存。
        self.grid
            .set(BlockPos::new(ax, 1, az), repeater(Dir4::West));
        let d_v = (ax - 1, az);
        set_dust(&mut self.grid, d_v.0, d_v.1);
        let shared = (ax + 1, az);
        set_dust(&mut self.grid, shared.0, shared.1);
        self.grid
            .set(BlockPos::new(ax, 1, az - 1), repeater(Dir4::North));
        let lock_v = (ax, az - 2);
        set_dust(&mut self.grid, lock_v.0, lock_v.1);

        // 显示锁存 Rd：D 仍从西侧共享格进来（显存 Q），锁存器在南侧。
        self.grid
            .set(BlockPos::new(ax + 2, 1, az), repeater(Dir4::West));
        let q_d = (ax + 3, az);
        set_dust(&mut self.grid, q_d.0, q_d.1);
        self.grid
            .set(BlockPos::new(ax + 2, 1, az + 1), repeater(Dir4::South));
        let lock_d = (ax + 2, az + 2);
        set_dust(&mut self.grid, lock_d.0, lock_d.1);

        // 灯前必须是中继器（原版里带 up 形状的红石线点不亮旁边的灯）。
        self.grid
            .set(BlockPos::new(ax + 4, 1, az), repeater(Dir4::West));
        let lamp = (ax + 5, az);
        self.grid.set(
            BlockPos::new(lamp.0, 1, lamp.1),
            PhysicalBlock::RedstoneLamp { lit: false },
        );
        self.block_around(lamp.0, lamp.1);

        // 整个像素瓦片占位禁止别的网络穿模；本网络的引脚由 own 放开。
        // 四个引脚（d_v / lock_v / lock_d）刻意放在占位矩形外：它们各自
        // 仍被占据格/相邻红石线检查保护，但本网络可以从三个方向接入，
        // 不会因为唯一入口格被别的网络先占而饿死。
        self.block_rect(ax, az - 1, ax + 4, az + 1);
        for (x, z) in [(ax, az), (ax, az - 1), (ax + 2, az), (ax + 2, az + 1)] {
            self.intentional_locks.insert((x, z));
        }

        let name = format!("pixel_r{row}_c{col}");
        let index = self.pixels.len();
        self.pixels.push(MatrixPixel {
            row,
            col,
            lamp,
            name,
        });
        self.matrix[row][col] = index;

        self.define_sink(&input_net("data", col), d_v, &[]);
        // 8×8 / 16×16 的阵列拆成左右两半，每半有独立的行选通门；
        // 4×4 整行共用一组。
        // The 8×8 and 16×16 arrays split left/right, each half with its own
        // row-select gates; the 4×4 uses one pair for the whole row.
        if self.cols == COLS_8 || self.cols == COLS_16 {
            let half = self.cols / 2;
            let side = if col < half { "l" } else { "r" };
            self.define_sink(&format!("lock_v{side}{row}"), lock_v, &[]);
            self.define_sink(&format!("lock_d{side}{row}"), lock_d, &[]);
        } else {
            self.define_sink(&format!("lock_v{row}"), lock_v, &[]);
            self.define_sink(&format!("lock_d{row}"), lock_d, &[]);
        }
    }

    /// 主从两级的边沿 DFF（两个中继器锁存单元）。
    ///
    /// 主级锁存脚 `lock_a` 接 `clk`：`clk=0` 时透明；
    /// 从级锁存脚 `lock_b` 接 `!clk`：`clk=1` 时透明，因此上升沿捕获。
    fn dff_cell(&mut self, ax: u32, az: u32) -> DffPins {
        // 主级
        self.grid
            .set(BlockPos::new(ax, 1, az), repeater(Dir4::West));
        let d = (ax - 1, az);
        set_dust(&mut self.grid, d.0, d.1);
        let shared = (ax + 1, az);
        set_dust(&mut self.grid, shared.0, shared.1);
        self.grid
            .set(BlockPos::new(ax, 1, az - 1), repeater(Dir4::North));
        let lock_a = (ax, az - 2);
        set_dust(&mut self.grid, lock_a.0, lock_a.1);

        // 从级
        self.grid
            .set(BlockPos::new(ax + 2, 1, az), repeater(Dir4::West));
        let q = (ax + 3, az);
        set_dust(&mut self.grid, q.0, q.1);
        self.grid
            .set(BlockPos::new(ax + 2, 1, az + 1), repeater(Dir4::South));
        let lock_b = (ax + 2, az + 2);
        set_dust(&mut self.grid, lock_b.0, lock_b.1);

        // 引脚 d/lock_a/lock_b/q 位于核心矩形外侧，三面可接入。
        self.block_rect(ax, az - 1, ax + 2, az + 1);
        for (x, z) in [(ax, az), (ax, az - 1), (ax + 2, az), (ax + 2, az + 1)] {
            self.intentional_locks.insert((x, z));
        }
        DffPins {
            d,
            lock_a,
            lock_b,
            q,
        }
    }

    /// 放置一个标准逻辑门并把它的输出/输入接入网络表。
    fn logic_gate(
        &mut self,
        template: &CellTemplate,
        origin: (u32, u32),
        output: &str,
        inputs: &[&str],
    ) {
        let pins = self.logic_cell(template, origin);
        assert_eq!(
            pins.inputs.len(),
            inputs.len(),
            "逻辑门 `{output}` 的输入引脚数不匹配"
        );
        self.define_source(output, pins.source);
        for (pin, net) in pins.inputs.iter().zip(inputs.iter()) {
            connect_pin(self, net, pin);
        }
    }
}

fn input_net(name: &str, bit: usize) -> String {
    format!("in:{name}[{bit}]")
}

fn connect_pin(b: &mut Builder, net: &str, pin: &LogicPin) {
    b.define_sink(net, pin.goal, &[pin.port]);
}

fn connect_pins(b: &mut Builder, pins: &[LogicPin], nets: &[&str]) {
    assert_eq!(pins.len(), nets.len());
    for (pin, net) in pins.iter().zip(nets.iter()) {
        connect_pin(b, net, pin);
    }
}

/// 两个相邻线格在原版红石规则下是否直接连通（与组合板 `audit_nets` 的连通
/// 判据一致：同层红石线直连、中继器沿朝向轴连接、斜向换层需有支撑且上层
/// 线头顶留空）。
fn wire_positions_linked(grid: &PhysicalGrid, from: BlockPos, to: BlockPos) -> bool {
    let dx = to.x as i64 - from.x as i64;
    let dz = to.z as i64 - from.z as i64;
    let dy = to.y as i64 - from.y as i64;
    let horizontal = dx.abs() + dz.abs() == 1 && dy == 0;
    let diagonal = dx.abs() + dz.abs() == 1 && dy.abs() == 1;
    if !horizontal && !diagonal {
        return false;
    }
    let (Some(from_block), Some(to_block)) = (grid.get(from), grid.get(to)) else {
        return false;
    };
    let solid = |pos: BlockPos| grid.get(pos).is_some_and(|b| b.is_solid());
    let on_axis = |facing: Dir4| {
        let (fx, fz) = facing.delta();
        (dx as i32, dz as i32) == (fx, fz) || (dx as i32, dz as i32) == (-fx, -fz)
    };
    match (from_block, to_block) {
        (PhysicalBlock::Dust { .. }, PhysicalBlock::Dust { .. }) => {
            if horizontal {
                return true;
            }
            if dy == 1 {
                // `to` 在上：`to` 下方有支撑石，且 `from` 头顶不是实心方块。
                solid(BlockPos::new(to.x, from.y, to.z))
                    && !solid(BlockPos::new(from.x, from.y + 1, from.z))
            } else {
                // `from` 在上：`from` 下方有支撑石，且 `to` 头顶不是实心方块。
                solid(BlockPos::new(from.x, to.y, from.z))
                    && !solid(BlockPos::new(to.x, to.y + 1, to.z))
            }
        }
        (PhysicalBlock::Dust { .. }, PhysicalBlock::Repeater { facing, .. })
        | (PhysicalBlock::Repeater { facing, .. }, PhysicalBlock::Dust { .. }) => {
            horizontal && on_axis(*facing)
        }
        _ => false,
    }
}

/// 只在本网络自己的线格集合内，检查源点能否沿真实红石连通规则到达全部汇点。
///
/// 点阵屏里的中继器锁存器（显存、显示锁存、DFF）**刻意**把输入和输出接在
/// 同一个中继器两侧，组合板那种「按网络做全局并查集、把中继器两侧直接并成
/// 一个分量」的 `audit_nets` 会把 DFF 的 D 输入网络与 Q 输出网络误报成短接。
/// 这里改为逐网络检查：不同网络之间的隔离已由协商阶段的硬占位 + 零冲突
/// 保证，每个网络只需确认中继器插入后没有把自己的支路/汇点断开。
fn net_wires_connected(
    grid: &PhysicalGrid,
    positions: &HashSet<BlockPos>,
    source: (u32, u32),
    goals: &[(u32, u32)],
) -> bool {
    let start = BlockPos::new(source.0, 1, source.1);
    if !positions.contains(&start) {
        return false;
    }
    let mut seen: HashSet<BlockPos> = HashSet::new();
    let mut queue: VecDeque<BlockPos> = VecDeque::new();
    seen.insert(start);
    queue.push_back(start);
    let steps: [(i64, i64, i64); 12] = [
        (1, 0, 0),
        (-1, 0, 0),
        (0, 1, 0),
        (0, -1, 0),
        (1, 0, 1),
        (-1, 0, 1),
        (0, 1, 1),
        (0, -1, 1),
        (1, 0, -1),
        (-1, 0, -1),
        (0, 1, -1),
        (0, -1, -1),
    ];
    while let Some(p) = queue.pop_front() {
        for (dx, dz, dy) in steps {
            let nx = p.x as i64 + dx;
            let ny = p.y as i64 + dy;
            let nz = p.z as i64 + dz;
            if nx < 0 || ny < 0 || nz < 0 {
                continue;
            }
            let np = BlockPos::new(nx as u32, ny as u32, nz as u32);
            if seen.contains(&np) || !positions.contains(&np) {
                continue;
            }
            if wire_positions_linked(grid, p, np) {
                seen.insert(np);
                queue.push_back(np);
            }
        }
    }
    goals
        .iter()
        .all(|&(gx, gz)| seen.contains(&BlockPos::new(gx, 1, gz)))
}

/// 一条待布线的点阵屏网络。
struct Net {
    name: String,
    source: (u32, u32),
    goals: Vec<(u32, u32)>,
    /// 源、引脚及模板输入端口等本网络可占用的逻辑平面格。
    own: Vec<(u32, u32)>,
}

/// 协商式布线（PathFinder）：先允许软冲突同时存在，再按拥塞代价反复重布，
/// 直到没有冲突格且真实连通性复核通过。点阵屏的引脚密集，独占式贪心 A*
/// 很容易让先布的长数据线把后来者的引脚入口围死，因此这里直接使用协商式。
fn negotiate_routes(
    base: &PhysicalGrid,
    nets: &[Net],
    blocked: &HashSet<(u32, u32)>,
    width: u32,
    depth: u32,
    allowed_locks: &BTreeSet<BlockPos>,
) -> Result<PhysicalGrid, DotMatrixError> {
    const MAX_ITERATIONS: usize = 150;
    const INITIAL_PRESENT: u32 = 2;
    const PRESENT_CAP: u32 = 1024;

    let states = width as usize * depth as usize * (MAX_LEVEL as usize + 1);
    let mut usage = vec![0u16; states];
    let mut history = vec![0u32; states];

    // 每条网络的终点先作为虚拟占用计入（终点只属于它自己的网络）。
    let mut goal_states: Vec<HashSet<usize>> = Vec::with_capacity(nets.len());
    let mut occ: Vec<HashSet<usize>> = Vec::with_capacity(nets.len());
    for net in nets {
        let goals: HashSet<usize> = net
            .goals
            .iter()
            .map(|&(x, z)| route_state_index(width, x, z, 0))
            .collect();
        for &s in &goals {
            usage[s] = usage[s].saturating_add(1);
        }
        occ.push(goals.clone());
        goal_states.push(goals);
    }

    let mut present_weight = INITIAL_PRESENT;
    let mut jitter = 0u32;
    let mut paths_all: Vec<Vec<Vec<RouteNode>>> = vec![Vec::new(); nets.len()];
    // 第一轮所有网络都要布；之后只重布仍在冲突/复核失败里的网络。
    let mut dirty: Vec<usize> = (0..nets.len()).collect();
    let mut last_conflicts = 0usize;

    for iteration in 0..MAX_ITERATIONS {
        // 固定轮转顺序：每轮换个起点，避免同一批网络总在同一位置挤占。
        let order: Vec<usize> = (0..nets.len())
            .map(|k| (k + iteration) % nets.len())
            .collect();
        for &ri in &order {
            if !dirty.contains(&ri) {
                continue;
            }
            let net = &nets[ri];
            for &s in &occ[ri] {
                usage[s] = usage[s].saturating_sub(1);
            }
            let own: HashSet<(u32, u32)> = net.own.iter().copied().collect();
            let owned: HashSet<(u32, u32, u8)> = own.iter().map(|&(x, z)| (x, z, 0)).collect();
            let soft = SoftCosts {
                width,
                depth,
                usage: &usage,
                history: &history,
                present_weight,
            };
            let opts = RouteOptions {
                width,
                depth,
                own: &own,
                owned: &owned,
                blocked,
                row_penalty: &[],
                jitter,
                soft: Some(&soft),
            };
            match route_tree_planned_readonly(base, &opts, net.source, &net.goals) {
                Ok(paths) => {
                    let mut new_occ: HashSet<usize> = goal_states[ri].clone();
                    for path in &paths {
                        for node in path {
                            new_occ.insert(route_state_index(width, node.x, node.z, node.level));
                        }
                    }
                    for &s in &new_occ {
                        usage[s] = usage[s].saturating_add(1);
                    }
                    occ[ri] = new_occ;
                    paths_all[ri] = paths;
                }
                Err(goal) => {
                    return Err(DotMatrixError::RouteFailed {
                        net: net.name.clone(),
                        source: net.source,
                        goal,
                    });
                }
            }
        }

        let history_inc = present_weight;
        let mut conflict_cells = 0usize;
        let mut conflict_nets: HashSet<usize> = HashSet::new();
        for (ri, occ_ri) in occ.iter().enumerate() {
            for &s in occ_ri {
                let (x, z, level) = route_state_decode(width, s);
                let other = |nx: u32, nz: u32, nl: u8| -> bool {
                    let t = route_state_index(width, nx, nz, nl);
                    usage[t] as usize > usize::from(occ_ri.contains(&t))
                };
                if state_conflicts_with_other(width, depth, x, z, level, other) {
                    history[s] = history[s].saturating_add(history_inc);
                    conflict_cells += 1;
                    conflict_nets.insert(ri);
                }
            }
        }
        last_conflicts = conflict_cells;

        if conflict_cells == 0 {
            let mut trial = base.clone();
            for paths in &paths_all {
                for path in paths {
                    place_route(&mut trial, path);
                }
                insert_tree_repeaters_acyclic(&mut trial, paths);
            }
            trial.support_floor();
            trial.refresh_dust_shapes();
            let disconnected: Vec<usize> = nets
                .iter()
                .enumerate()
                .filter(|(ri, net)| {
                    let mut positions: HashSet<BlockPos> = net
                        .own
                        .iter()
                        .map(|&(x, z)| BlockPos::new(x, 1, z))
                        .collect();
                    for path in &paths_all[*ri] {
                        for node in path {
                            positions.insert(BlockPos::new(node.x, node.level as u32 + 1, node.z));
                        }
                    }
                    !net_wires_connected(&trial, &positions, net.source, &net.goals)
                })
                .map(|(ri, _)| ri)
                .collect();
            let physical_errors = trial.verify_with_allowed_locks(allowed_locks);
            if disconnected.is_empty() && physical_errors.is_empty() {
                return Ok(trial);
            }
            // 物化后仍有断路/结构错误：给相关网络的路径格加历史代价，
            // 下一轮换线；没有具体网络时推动全体重布。
            let mut affected: HashSet<usize> = disconnected.into_iter().collect();
            if affected.is_empty() {
                affected.extend(0..nets.len());
            }
            for &ri in &affected {
                for &s in &occ[ri] {
                    history[s] = history[s].saturating_add(history_inc.saturating_mul(2));
                }
            }
            dirty = affected.into_iter().collect();
            dirty.sort_unstable();
            jitter = jitter.wrapping_add(1);
            present_weight = present_weight.saturating_add(1).min(PRESENT_CAP);
            continue;
        }

        dirty = conflict_nets.into_iter().collect();
        dirty.sort_unstable();
        present_weight = ((present_weight * 3) / 2)
            .max(present_weight.saturating_add(1))
            .min(PRESENT_CAP);
    }

    Err(DotMatrixError::NotConverged {
        iterations: MAX_ITERATIONS,
        conflicts: last_conflicts,
    })
}

/// 构建 4×4 点阵屏。失败时返回布线错误（不返回半成品板）。
pub fn build_4x4() -> Result<DotMatrix, DotMatrixError> {
    let mut b = Builder::new(ROWS, COLS, BOARD_WIDTH, BOARD_DEPTH, MATRIX_X, MATRIX_Z);

    // ---------------------------------------------------------------
    // 1. 像素阵列（显存 + 显示锁存 + 灯）
    // ---------------------------------------------------------------
    for row in 0..ROWS {
        for col in 0..COLS {
            b.pixel_tile(row, col);
        }
    }

    // ---------------------------------------------------------------
    // 2. 输入拉杆（左侧）
    // ---------------------------------------------------------------
    let mut lever_z = 100;
    let mut lever = |b: &mut Builder, name: &str, bit: usize| -> (u32, u32) {
        let p = b.input_lever(name, bit, 8, lever_z);
        lever_z += 6;
        p
    };
    lever(&mut b, "clk", 0);
    lever(&mut b, "we", 0);
    lever(&mut b, "addr", 0);
    lever(&mut b, "addr", 1);
    lever(&mut b, "data", 0);
    lever(&mut b, "data", 1);
    lever(&mut b, "data", 2);
    lever(&mut b, "data", 3);
    lever(&mut b, "rst", 0);

    // ---------------------------------------------------------------
    // 3. 扫描控制器：2 位 Johnson 计数器 + 4 路显示行锁存译码
    // ---------------------------------------------------------------
    let dff0 = b.dff_cell(24, 104);
    let dff1 = b.dff_cell(44, 104);
    b.define_source("q0", dff0.q);
    b.define_source("q1", dff1.q);
    // q0 是 q1'（进 DFF1.D）；q0' = !q1，由 nq1 经 NOT 后进 DFF0.D。
    // 两条 D 都再和 `!rst` 相与：`rst=1` 的上升沿把 Johnson 计数器同步清零到
    // 状态 00（扫描 row0），避免上电/粘贴瞬态决定初始相位。

    let not_t = CellTemplate::not_wall();
    let nand_t = CellTemplate::nand();
    let and_t = CellTemplate::and_cell();

    // 主级锁存脚直接接 clk：clk=0 时透明。
    b.define_sink(&input_net("clk", 0), dff0.lock_a, &[]);
    b.define_sink(&input_net("clk", 0), dff1.lock_a, &[]);

    // 从级锁存脚不能直接接 `!clk`：主级在 clk 下降沿先打开、反相延迟后
    // 从级才锁住，中间的重叠会让主级新值穿过从级（实测 q 在下降沿跳变）。
    // 改为在 clk 上升沿之后产生一个短选通脉冲 `strobe = clk & !clk_dly`，
    // 让从级只在脉冲期间透明：此时主级早已锁住，脉冲结束从级重新冻结，
    // 下降沿从级始终锁闭，不再有竞争。

    // nclk = !clk → dly1 = clk（延迟）→ dly2 = !clk（延迟）。
    let not_nclk = b.logic_cell(&not_t, (30, 116));
    b.define_source("nclk", not_nclk.source);
    connect_pin(&mut b, &input_net("clk", 0), &not_nclk.inputs[0]);
    let delay1 = b.logic_cell(&not_t, (76, 100));
    b.define_source("dly1", delay1.source);
    connect_pin(&mut b, "nclk", &delay1.inputs[0]);
    let delay2 = b.logic_cell(&not_t, (76, 108));
    b.define_source("dly2", delay2.source);
    connect_pin(&mut b, "dly1", &delay2.inputs[0]);

    // strobe = clk & dly2；lock_b = !strobe（低电平透明）。
    let strobe_and = b.logic_cell(&and_t, (90, 100));
    b.define_source("strobe", strobe_and.source);
    connect_pin(&mut b, &input_net("clk", 0), &strobe_and.inputs[0]);
    connect_pin(&mut b, "dly2", &strobe_and.inputs[1]);
    let lockb_not = b.logic_cell(&not_t, (104, 108));
    b.define_source("lock_b_sig", lockb_not.source);
    connect_pin(&mut b, "strobe", &lockb_not.inputs[0]);
    b.define_sink("lock_b_sig", dff0.lock_b, &[]);
    b.define_sink("lock_b_sig", dff1.lock_b, &[]);

    // q1 -> NOT -> nq1；q0 -> NOT -> nq0。
    let not_nq1 = b.logic_cell(&not_t, (58, 100));
    b.define_source("nq1", not_nq1.source);
    connect_pin(&mut b, "q1", &not_nq1.inputs[0]);

    let not_nq0 = b.logic_cell(&not_t, (58, 110));
    b.define_source("nq0", not_nq0.source);
    connect_pin(&mut b, "q0", &not_nq0.inputs[0]);

    // 同步复位门控：d1 = nrst & q0，d0 = nrst & nq1。
    let not_rst = b.logic_cell(&not_t, (116, 100));
    b.define_source("nrst", not_rst.source);
    connect_pin(&mut b, &input_net("rst", 0), &not_rst.inputs[0]);
    let and_d0 = b.logic_cell(&and_t, (116, 112));
    b.define_source("d0", and_d0.source);
    connect_pin(&mut b, "nq1", &and_d0.inputs[0]);
    connect_pin(&mut b, "nrst", &and_d0.inputs[1]);
    b.define_sink("d0", dff0.d, &[]);
    let and_d1 = b.logic_cell(&and_t, (132, 112));
    b.define_source("d1", and_d1.source);
    connect_pin(&mut b, "q0", &and_d1.inputs[0]);
    connect_pin(&mut b, "nrst", &and_d1.inputs[1]);
    b.define_sink("d1", dff1.d, &[]);

    // 4 路显示行锁存信号：lock_d[r] = !(row == r 选中)。
    // Johnson 状态 (q1,q0)：row0=00, row1=01, row2=11, row3=10。
    let lockd_cells = [
        ((24, 122), ["nq1", "nq0"]),
        ((60, 122), ["nq1", "q0"]),
        ((96, 122), ["q1", "q0"]),
        ((132, 122), ["q1", "nq0"]),
    ];
    for (r, (origin, nets)) in lockd_cells.iter().enumerate() {
        let pins = b.logic_cell(&nand_t, *origin);
        connect_pins(&mut b, &pins.inputs, nets);
        b.define_source(&format!("lock_d{r}"), pins.source);
    }

    // ---------------------------------------------------------------
    // 4. 写地址译码：addr 2→4，锁存信号 lock_v[r] = !(we & (addr==r))
    // ---------------------------------------------------------------
    let not_na0 = b.logic_cell(&not_t, (24, 136));
    b.define_source("na0", not_na0.source);
    connect_pin(&mut b, &input_net("addr", 0), &not_na0.inputs[0]);

    let not_na1 = b.logic_cell(&not_t, (48, 136));
    b.define_source("na1", not_na1.source);
    connect_pin(&mut b, &input_net("addr", 1), &not_na1.inputs[0]);

    // dec[r] 的输入顺序与 AND 模板的 (a, b) 一致：
    // dec0 = na1 & na0，dec1 = na1 & addr0，dec2 = addr1 & na0，dec3 = addr1 & addr0。
    let dec_cells = [
        ((24, 146), ["na1", "na0"]),
        ((60, 146), ["na1", "in:addr[0]"]),
        ((96, 146), ["in:addr[1]", "na0"]),
        ((132, 146), ["in:addr[1]", "in:addr[0]"]),
    ];
    for (r, (origin, nets)) in dec_cells.iter().enumerate() {
        let pins = b.logic_cell(&and_t, *origin);
        connect_pins(&mut b, &pins.inputs, nets);
        b.define_source(&format!("dec{r}"), pins.source);
    }

    // lock_v[r] = NAND(we, dec[r])。
    for r in 0..ROWS {
        let origin = match r {
            0 => (24, 162),
            1 => (60, 162),
            2 => (96, 162),
            _ => (132, 162),
        };
        let pins = b.logic_cell(&nand_t, origin);
        connect_pin(&mut b, &input_net("we", 0), &pins.inputs[0]);
        connect_pin(&mut b, &format!("dec{r}"), &pins.inputs[1]);
        b.define_source(&format!("lock_v{r}"), pins.source);
    }

    // ---------------------------------------------------------------
    // 5. 布线全部网络（协商式 PathFinder）
    // ---------------------------------------------------------------
    let mut net_names: Vec<String> = b.nets.keys().cloned().collect();
    net_names.sort();

    let mut nets = Vec::new();
    for name in &net_names {
        let spec = &b.nets[name];
        let source = spec
            .source
            .unwrap_or_else(|| panic!("网络 `{name}` 只有汇点没有源"));
        let mut goals: Vec<(u32, u32)> = Vec::new();
        let mut own: Vec<(u32, u32)> = Vec::new();
        for sink in &spec.sinks {
            if !goals.contains(&sink.goal) {
                goals.push(sink.goal);
            }
            own.push(sink.goal);
            own.extend(sink.own.iter().copied());
        }
        if goals.is_empty() {
            continue;
        }
        own.push(source);
        own.sort_unstable();
        own.dedup();
        nets.push(Net {
            name: name.clone(),
            source,
            goals,
            own,
        });
    }

    let total_nets = nets.len();
    let allowed_locks: BTreeSet<BlockPos> = b
        .intentional_locks
        .iter()
        .map(|&(x, z)| BlockPos::new(x, 1, z))
        .collect();
    let mut grid = negotiate_routes(
        &b.grid,
        &nets,
        &b.blocked,
        BOARD_WIDTH,
        BOARD_DEPTH,
        &allowed_locks,
    )?;
    grid.refresh_dust_shapes();
    grid.support_floor();

    let errors = grid.verify_with_allowed_locks(&allowed_locks);
    if !errors.is_empty() {
        return Err(DotMatrixError::Physical(errors));
    }

    Ok(DotMatrix {
        grid,
        inputs: b.inputs,
        pixels: b.pixels,
        rows: b.rows,
        cols: b.cols,
        matrix: b.matrix,
        nets: total_nets,
    })
}

/// 构建 8×8 点阵屏（3 位二进制扫描计数器 + 分半低延迟布局）。
///
/// 复用 16×16 的上下/左右分半布局与中央控制器带：行列坐标都取自 16×16 的
/// 上半前 4 行、下半前 4 行与左右各前 4 列，因此像素瓦片位置仍是已验证的
/// 16×16 网格子集。扫描计数器用 3 位二进制计数器（`q0..q2`）：低两位经
/// 2→4 预译码得到 `lo0..lo2/q10`，最高位与 `nq2` 分别经 `disp_en` 门控为
/// `hi0_g` / `hi1_g` 对应上下两半 4 行，每行在中央通道放显示左/右与写入
/// 左/右四个局部行选通 NAND。写地址用低两位 2→4 预译码与最高位 `we` 门控
/// 产生 `we_hi0` / `we_hi1`。二进制计数器仍会多位同时翻转，消隐链与
/// `disp_en` 选通门控沿用 16×16 设计；阵列只有 8 行且走线不更远，每步预算
/// 取 400 tick（与 16×16 相同）。
///
/// Build the 8×8 display with a 3-bit synchronous binary scan counter on the
/// same split low-latency floorplan as the 16×16. Rows and columns reuse the
/// first four top/bottom rows and left/right columns of the proven 16×16 grid.
/// The low two counter bits feed a 2→4 predecode (`lo0..lo2/q10`), while the high
/// bit and its complement are gated by `disp_en` into `hi0_g` / `hi1_g` for the
/// top and bottom four-row halves; every row has local left/right display and
/// write row-select NANDs in the central corridor. Write addresses use the same
/// 2→4 low-pair predecode and the high address bit gated by `we`. Multi-bit
/// counter transitions still require the 14-stage blanking chain; with only
/// eight rows and shorter routes the per-step budget remains 400 ticks.
pub fn build_8x8() -> Result<DotMatrix, DotMatrixError> {
    let mut row_z = Vec::with_capacity(ROWS_8);
    for r in 0..ROWS_8 {
        let z = if r < ROWS_8 / 2 {
            MATRIX_Z_16 + r as u32 * ROW_PITCH_16
        } else {
            BOTTOM_ROWS_Z_16 + (r - ROWS_8 / 2) as u32 * ROW_PITCH_16
        };
        row_z.push(z);
    }
    let mut col_x = Vec::with_capacity(COLS_8);
    // 右半阵列沿用 16×16 的起点（x=216），让中央控制拉杆与左半列的位置
    // 保持与 16×16 相同，避免与右半的数据拉杆冲突。
    // The right half starts at the 16×16 origin (x=216) so the central control
    // levers keep their proven x positions clear of the right-half data levers.
    let right_base = MATRIX_X_16 + (COLS_16 as u32 / 2) * COL_PITCH_16 + CORRIDOR_16;
    for c in 0..COLS_8 {
        let x = if c < COLS_8 / 2 {
            MATRIX_X_16 + c as u32 * COL_PITCH_16
        } else {
            right_base + (c - COLS_8 / 2) as u32 * COL_PITCH_16
        };
        col_x.push(x);
    }

    let mut b = Builder::with_axes(
        ROWS_8,
        COLS_8,
        BOARD_WIDTH_8,
        BOARD_DEPTH_8,
        row_z.clone(),
        col_x.clone(),
    );

    // ---------------------------------------------------------------
    // 1. 像素阵列（显存 + 显示锁存 + 灯）
    // 1. Pixel array (frame-buffer latch + display latch + lamp)
    // ---------------------------------------------------------------
    for row in 0..ROWS_8 {
        for col in 0..COLS_8 {
            b.pixel_tile(row, col);
        }
    }

    // ---------------------------------------------------------------
    // 2. 输入拉杆：每列数据拉杆放在该列正上方，控制/地址拉杆放中央空隙。
    // 2. Input levers: one data lever above each column, controls in the gap.
    // ---------------------------------------------------------------
    for (bit, x) in col_x.iter().enumerate() {
        b.input_lever("data", bit, *x - 2, 136);
    }
    let controls: [(&str, usize, u32); 6] = [
        ("clk", 0, 162),
        ("rst", 0, 150),
        ("we", 0, 138),
        ("addr", 0, 174),
        ("addr", 1, 186),
        ("addr", 2, 198),
    ];
    for (name, bit, x) in controls {
        b.input_lever(name, bit, x, 136);
    }

    let not_t = CellTemplate::not_wall();
    let nand_t = CellTemplate::nand();
    let and_t = CellTemplate::and_cell();

    // 最高位门控门：q2 与 nq2 分别经 disp_en 选通，对应上下两半 4 行。
    // High-bit gated ANDs: q2 and nq2 gated by disp_en for the two 4-row halves.
    let quad_z = [39u32, 309];
    let hi_sources = ["nq2", "q2"];
    for k in 0..2u32 {
        let hi = hi_sources[k as usize];
        b.logic_gate(
            &and_t,
            (196, quad_z[k as usize]),
            &format!("hi{k}_g"),
            &[hi, "disp_en"],
        );
    }

    // 每行中央通道四个局部行译码 NAND：显示左/右、写入左/右。
    // Four local row-decode NANDs per row in the central corridor.
    let lo_names = ["lo0", "lo1", "lo2", "q10"];
    let alo_names = ["alo0", "alo1", "alo2", "alo3"];
    for r in 0..ROWS_8 {
        let az = row_z[r];
        let hi_disp = format!("hi{}_g", r / 4);
        let lo_disp = lo_names[r % 4];
        b.logic_gate(
            &nand_t,
            (148, az),
            &format!("lock_dl{r}"),
            &[&hi_disp, lo_disp],
        );
        b.logic_gate(
            &nand_t,
            (184, az),
            &format!("lock_dr{r}"),
            &[&hi_disp, lo_disp],
        );
        let hi_write = format!("we_hi{}", r / 4);
        let lo_write = alo_names[r % 4];
        b.logic_gate(
            &nand_t,
            (160, az - 4),
            &format!("lock_vl{r}"),
            &[&hi_write, lo_write],
        );
        b.logic_gate(
            &nand_t,
            (172, az - 4),
            &format!("lock_vr{r}"),
            &[&hi_write, lo_write],
        );
    }

    // ---------------------------------------------------------------
    // 3. 扫描计数器：3 个 DFF 放在中央带上部
    // 3. Scan counter: three DFFs at the top of the central band
    // ---------------------------------------------------------------
    let dff0 = b.dff_cell(72, 146);
    let dff1 = b.dff_cell(104, 146);
    let dff2 = b.dff_cell(136, 146);
    b.define_source("q0", dff0.q);
    b.define_source("q1", dff1.q);
    b.define_source("q2", dff2.q);

    let clk = input_net("clk", 0);
    let rst = input_net("rst", 0);
    let we = input_net("we", 0);
    let addr_nets: Vec<String> = (0..3).map(|i| input_net("addr", i)).collect();

    for dff in [&dff0, &dff1, &dff2] {
        b.define_sink(&clk, dff.lock_a, &[]);
    }

    // ---------------------------------------------------------------
    // 4. 计数器核心：3 位二进制同步计数器、选通、预译码、消隐与写译码。
    // 4. Counter core: 3-bit synchronous binary counter, strobe, predecode,
    //    blanking, and write decode.
    // ---------------------------------------------------------------
    b.logic_gate(&not_t, (140, 156), "nrst", &[&rst]);

    let nq_x = [99u32, 133, 167];
    for (k, x) in nq_x.iter().enumerate() {
        let q = format!("q{k}");
        b.logic_gate(&not_t, (*x, 160), &format!("nq{k}"), &[&q]);
    }

    b.logic_gate(&not_t, (118, 174), "nclk", &[&clk]);
    b.logic_gate(&not_t, (134, 174), "dly1", &["nclk"]);
    b.logic_gate(&not_t, (150, 174), "dly2", &["dly1"]);
    b.logic_gate(&and_t, (166, 174), "strobe", &[&clk, "dly2"]);
    b.logic_gate(&not_t, (182, 174), "lock_b_sig", &["strobe"]);
    b.logic_gate(&not_t, (188, 188), "lock_b_b1", &["lock_b_sig"]);
    b.logic_gate(&not_t, (172, 188), "lock_b_b2", &["lock_b_b1"]);
    b.logic_gate(&not_t, (156, 188), "lock_b_b3", &["lock_b_b2"]);
    b.logic_gate(&not_t, (140, 188), "lock_b_b4", &["lock_b_b3"]);
    for dff in [&dff0, &dff1, &dff2] {
        b.define_sink("lock_b_b4", dff.lock_b, &[]);
    }

    // 下一状态（不进显示关键路径）：bit0/bit1 在左侧，bit2 在右侧，
    // 进位 q10 = q1 & q0 复用显示低两位预译码的输出。
    // Next-state logic (off the display critical path): bits 0/1 on the left,
    // bit 2 on the right; carry q10 = q1 & q0 reuses the low-pair predecode.
    b.logic_gate(&nand_t, (28, 170), "t1", &["q1", "q0"]);
    b.logic_gate(&nand_t, (50, 170), "u1", &["q1", "t1"]);
    b.logic_gate(&nand_t, (72, 170), "v1", &["q0", "t1"]);
    b.logic_gate(&nand_t, (28, 186), "xor1", &["u1", "v1"]);
    b.logic_gate(&and_t, (50, 186), "d1", &["xor1", "nrst"]);
    b.logic_gate(&and_t, (76, 186), "d0", &["nq0", "nrst"]);

    b.logic_gate(&nand_t, (232, 170), "t2", &["q2", "q10"]);
    b.logic_gate(&nand_t, (232, 186), "u2", &["q2", "t2"]);
    b.logic_gate(&nand_t, (254, 186), "v2", &["q10", "t2"]);
    b.logic_gate(&nand_t, (232, 202), "xor2", &["u2", "v2"]);
    b.logic_gate(&and_t, (254, 202), "d2", &["xor2", "nrst"]);

    b.define_sink("d0", dff0.d, &[]);
    b.define_sink("d1", dff1.d, &[]);
    b.define_sink("d2", dff2.d, &[]);

    // 显示用低两位预译码：输出源位置与 16×16 相同，位于中央通道附近。
    // Display low-pair predecode: same source positions as the 16×16 board.
    b.logic_gate(&and_t, (142, 206), "lo0", &["nq1", "nq0"]);
    b.logic_gate(&and_t, (164, 206), "lo1", &["nq1", "q0"]);
    b.logic_gate(&and_t, (142, 222), "lo2", &["q1", "nq0"]);
    b.logic_gate(&and_t, (164, 222), "q10", &["q1", "q0"]);

    // 显示消隐：沿用 16×16 的 14 级反相链，等计数器与译码稳定后再选通行。
    // Display blanking: same 14-stage inverter chain as the 16×16 board.
    for i in 0..14u32 {
        let k = i + 3;
        let prev = if k == 3 {
            "dly2".to_string()
        } else {
            format!("dly{}", k - 1)
        };
        b.logic_gate(&not_t, (110 + i * 10, 194), &format!("dly{k}"), &[&prev]);
    }
    b.logic_gate(&and_t, (250, 194), "disp_strobe", &[&clk, "dly16"]);
    b.logic_gate(&not_t, (264, 194), "disp_en", &["disp_strobe"]);

    // 写地址译码：3 位地址反相、低两位 2→4 预译码，最高位与 we 门控产生
    // we_hi0 / we_hi1。
    // Write-address decode: three address inverters, a 2→4 low-pair predecode,
    // and the high address bit gated with we into we_hi0 / we_hi1.
    for (k, addr) in addr_nets.iter().enumerate() {
        b.logic_gate(
            &not_t,
            (24 + k as u32 * 16, 222),
            &format!("na{k}"),
            &[addr.as_str()],
        );
    }
    let a0 = addr_nets[0].as_str();
    let a1 = addr_nets[1].as_str();
    let a2 = addr_nets[2].as_str();
    let alo_x = [24u32, 48, 72, 96];
    b.logic_gate(&and_t, (alo_x[0], 234), "alo0", &["na1", "na0"]);
    b.logic_gate(&and_t, (alo_x[1], 234), "alo1", &["na1", a0]);
    b.logic_gate(&and_t, (alo_x[2], 234), "alo2", &[a1, "na0"]);
    b.logic_gate(&and_t, (alo_x[3], 234), "alo3", &[a1, a0]);
    let we_hi_x = [132u32, 156];
    let we_hi_src = ["na2", a2];
    for k in 0..2u32 {
        b.logic_gate(
            &and_t,
            (we_hi_x[k as usize], 250),
            &format!("we_hi{k}"),
            &[we.as_str(), we_hi_src[k as usize]],
        );
    }

    finish_matrix(b)
}

/// 构建 16×16 点阵屏（低延迟平面布局）。
///
/// 像素阵列在列方向拆成左右两半、在行方向拆成上下两半，控制器带放在中间；
/// 每行在中央通道里放两组低有效行选通译码门（显示左/右各一，写左/右各一），
/// 4 位计数器、预译码与消隐链集中在中央带内，并把数据拉杆分布到各列上方、
/// 控制/地址拉杆放到中央空隙，缩短时钟、数据、消隐和行选通到像素的走线。
///
/// Build the 16×16 display with a compact low-latency floorplan: pixels are
/// split into left/right and top/bottom halves, the controller band sits in
/// the middle, and each pixel row has local active-low display and write
/// row-select decoders in the central corridor (one per 8-column half). The
/// 4-bit counter, predecode, and blanking chain stay in the central band, while
/// data levers sit above their columns and control/address levers sit in the
/// central gap, shortening clock, data, blanking, and row-select routes.
pub fn build_16x16() -> Result<DotMatrix, DotMatrixError> {
    let mut row_z = Vec::with_capacity(ROWS_16);
    for r in 0..ROWS_16 {
        let z = if r < ROWS_16 / 2 {
            MATRIX_Z_16 + r as u32 * ROW_PITCH_16
        } else {
            BOTTOM_ROWS_Z_16 + (r - ROWS_16 / 2) as u32 * ROW_PITCH_16
        };
        row_z.push(z);
    }
    let mut col_x = Vec::with_capacity(COLS_16);
    let right_base = MATRIX_X_16 + (COLS_16 as u32 / 2) * COL_PITCH_16 + CORRIDOR_16;
    for c in 0..COLS_16 {
        let x = if c < COLS_16 / 2 {
            MATRIX_X_16 + c as u32 * COL_PITCH_16
        } else {
            right_base + (c - COLS_16 / 2) as u32 * COL_PITCH_16
        };
        col_x.push(x);
    }

    let mut b = Builder::with_axes(
        ROWS_16,
        COLS_16,
        BOARD_WIDTH_16,
        BOARD_DEPTH_16,
        row_z.clone(),
        col_x.clone(),
    );

    // ---------------------------------------------------------------
    // 1. 像素阵列（显存 + 显示锁存 + 灯）
    // 1. Pixel array (frame-buffer latch + display latch + lamp)
    // ---------------------------------------------------------------
    for row in 0..ROWS_16 {
        for col in 0..COLS_16 {
            b.pixel_tile(row, col);
        }
    }

    // ---------------------------------------------------------------
    // 2. 输入拉杆：每列数据拉杆放在该列正上方、控制器带上沿，
    //    使数据总线到上下两半像素的竖向距离均衡；控制/地址拉杆排在
    //    左右半区之间的中央空档，紧邻计数/译码核心。
    // 2. Input levers: one data lever per column above its column at the top
    //    of the controller band (balanced distance to both pixel halves), and
    //    control/address levers in the central gap next to the counter core.
    // ---------------------------------------------------------------
    for (bit, x) in col_x.iter().enumerate() {
        b.input_lever("data", bit, *x - 2, 136);
    }
    let controls: [(&str, usize, u32); 7] = [
        ("clk", 0, 162),
        ("rst", 0, 150),
        ("we", 0, 138),
        ("addr", 0, 174),
        ("addr", 1, 186),
        ("addr", 2, 198),
        ("addr", 3, 210),
    ];
    for (name, bit, x) in controls {
        b.input_lever(name, bit, x, 136);
    }

    let not_t = CellTemplate::not_wall();
    let nand_t = CellTemplate::nand();
    let and_t = CellTemplate::and_cell();

    // 每行中央通道放四个局部行译码 NAND：显示左/右、写入左/右。
    // 显示门与像素行同 z（输出直接对齐 lock_d）；写入门高 2 格对齐 lock_v。
    // 高两位门控 AND 放在通道右沿、按四分之一阵列的 z 中心分布。
    // Four local row-decode NANDs per row in the central corridor: display
    // left/right and write left/right. Display gates align with pixel-row z
    // (output at lock_d z); write gates sit two above (output at lock_v z).
    // Quadrant high-pair gated ANDs sit along the corridor's right edge at
    // each quadrant's vertical midpoint.
    let lo_names = ["lo0", "lo1", "lo2", "q10"];
    let alo_names = ["alo0", "alo1", "alo2", "alo3"];
    let quad_z = [39u32, 103, 309, 373];
    for k in 0..4u32 {
        let hi = format!("hi{k}");
        b.logic_gate(
            &and_t,
            (196, quad_z[k as usize]),
            &format!("hi{k}_g"),
            &[&hi, "disp_en"],
        );
    }
    for r in 0..ROWS_16 {
        let az = row_z[r];
        let hi_disp = format!("hi{}_g", r / 4);
        let lo_disp = lo_names[r % 4];
        b.logic_gate(
            &nand_t,
            (148, az),
            &format!("lock_dl{r}"),
            &[&hi_disp, lo_disp],
        );
        b.logic_gate(
            &nand_t,
            (184, az),
            &format!("lock_dr{r}"),
            &[&hi_disp, lo_disp],
        );
        let hi_write = format!("we_hi{}", r / 4);
        let lo_write = alo_names[r % 4];
        b.logic_gate(
            &nand_t,
            (160, az - 4),
            &format!("lock_vl{r}"),
            &[&hi_write, lo_write],
        );
        b.logic_gate(
            &nand_t,
            (172, az - 4),
            &format!("lock_vr{r}"),
            &[&hi_write, lo_write],
        );
    }

    // ---------------------------------------------------------------
    // 3. 扫描计数器：4 个 DFF 放在中央带上部，与门阵紧邻
    // 3. Scan counter: four DFFs at the top of the central band
    // ---------------------------------------------------------------
    let dff0 = b.dff_cell(72, 146);
    let dff1 = b.dff_cell(104, 146);
    let dff2 = b.dff_cell(136, 146);
    let dff3 = b.dff_cell(168, 146);
    b.define_source("q0", dff0.q);
    b.define_source("q1", dff1.q);
    b.define_source("q2", dff2.q);
    b.define_source("q3", dff3.q);

    let clk = input_net("clk", 0);
    let rst = input_net("rst", 0);
    let we = input_net("we", 0);
    let addr_nets: Vec<String> = (0..4).map(|i| input_net("addr", i)).collect();

    for dff in [&dff0, &dff1, &dff2, &dff3] {
        b.define_sink(&clk, dff.lock_a, &[]);
    }

    // ---------------------------------------------------------------
    // 4. 计数器核心：四个 DFF 居中排布，时钟脉冲、反相/预译码、
    //    写译码按关键路径由近到远布置。
    //    - 直接由 clk 驱动的锁存脚/选通/移位链紧贴 DFF 下方；
    //    - 扫描用 2→4 预译码放在中央通道左侧，输出到左右显示门都很短；
    //    - 高两位预译码放在 hi_g 门附近，消隐链单行紧凑排布；
    //    - 写地址译码放左侧，we_hi 居中，缩短写入行选通的竖向路径。
    // 4. Counter core: four DFFs centered; clock pulse, inverters and
    //    predecode, and write decode are placed by critical-path proximity.
    // ---------------------------------------------------------------
    b.logic_gate(&not_t, (140, 156), "nrst", &[&rst]);

    let nq_x = [99u32, 133, 167, 201];
    for (k, x) in nq_x.iter().enumerate() {
        let q = format!("q{k}");
        b.logic_gate(&not_t, (*x, 160), &format!("nq{k}"), &[&q]);
    }

    // clk → nclk → dly1 → dly2 → strobe → lock_b_sig → b1..b4。
    // 整条脉冲链位于 DFF 上方/下方居中位置，b4 到四个 DFF 的 lock_b 都短。
    b.logic_gate(&not_t, (118, 174), "nclk", &[&clk]);
    b.logic_gate(&not_t, (134, 174), "dly1", &["nclk"]);
    b.logic_gate(&not_t, (150, 174), "dly2", &["dly1"]);
    b.logic_gate(&and_t, (166, 174), "strobe", &[&clk, "dly2"]);
    b.logic_gate(&not_t, (182, 174), "lock_b_sig", &["strobe"]);
    b.logic_gate(&not_t, (188, 188), "lock_b_b1", &["lock_b_sig"]);
    b.logic_gate(&not_t, (172, 188), "lock_b_b2", &["lock_b_b1"]);
    b.logic_gate(&not_t, (156, 188), "lock_b_b3", &["lock_b_b2"]);
    b.logic_gate(&not_t, (140, 188), "lock_b_b4", &["lock_b_b3"]);
    for dff in [&dff0, &dff1, &dff2, &dff3] {
        b.define_sink("lock_b_b4", dff.lock_b, &[]);
    }

    // 下一状态（不进显示关键路径）：放在核心左右两侧。
    // Next-state logic (off the display critical path): left/right of the core.
    b.logic_gate(&nand_t, (28, 170), "t1", &["q1", "q0"]);
    b.logic_gate(&nand_t, (50, 170), "u1", &["q1", "t1"]);
    b.logic_gate(&nand_t, (72, 170), "v1", &["q0", "t1"]);
    b.logic_gate(&nand_t, (28, 186), "xor1", &["u1", "v1"]);
    b.logic_gate(&and_t, (50, 186), "d1", &["xor1", "nrst"]);
    b.logic_gate(&and_t, (76, 186), "d0", &["nq0", "nrst"]);

    b.logic_gate(&nand_t, (232, 170), "t2", &["q2", "q10"]);
    b.logic_gate(&and_t, (254, 170), "q210", &["q2", "q10"]);
    b.logic_gate(&nand_t, (232, 186), "u2", &["q2", "t2"]);
    b.logic_gate(&nand_t, (254, 186), "v2", &["q10", "t2"]);
    b.logic_gate(&nand_t, (232, 202), "xor2", &["u2", "v2"]);
    b.logic_gate(&and_t, (254, 202), "d2", &["xor2", "nrst"]);
    b.logic_gate(&nand_t, (232, 218), "t3", &["q3", "q210"]);
    b.logic_gate(&nand_t, (254, 218), "u3", &["q3", "t3"]);
    b.logic_gate(&nand_t, (276, 218), "v3", &["q210", "t3"]);
    b.logic_gate(&nand_t, (232, 234), "xor3", &["u3", "v3"]);
    b.logic_gate(&and_t, (254, 234), "d3", &["xor3", "nrst"]);

    b.define_sink("d0", dff0.d, &[]);
    b.define_sink("d1", dff1.d, &[]);
    b.define_sink("d2", dff2.d, &[]);
    b.define_sink("d3", dff3.d, &[]);

    // 显示用低两位预译码：输出源在 x≈152..174，位于中央通道附近，
    // 到任意行的左右显示门竖向距离约 180–190。
    // Display low-pair predecode: sources at x≈152..174 near the corridor,
    // ~180–190 vertical distance to left/right display gates of any row.
    b.logic_gate(&and_t, (142, 206), "lo0", &["nq1", "nq0"]);
    b.logic_gate(&and_t, (164, 206), "lo1", &["nq1", "q0"]);
    b.logic_gate(&and_t, (142, 222), "lo2", &["q1", "nq0"]);
    b.logic_gate(&and_t, (164, 222), "q10", &["q1", "q0"]);

    // 高两位预译码：每个 hi_k 只驱动对应四分之一的 hi_g 门。
    // High-pair predecode: each hi_k drives only its quadrant's hi_g gate.
    b.logic_gate(&and_t, (182, 214), "hi0", &["nq3", "nq2"]);
    b.logic_gate(&and_t, (206, 214), "hi1", &["nq3", "q2"]);
    b.logic_gate(&and_t, (182, 230), "hi2", &["q3", "nq2"]);
    b.logic_gate(&and_t, (206, 230), "hi3", &["q3", "q2"]);

    // 显示消隐：14 级反相链单行紧凑排布，级间布线只有 3 格，
    // 大幅压缩空白间隔的走线延迟；disp_strobe/disp_en 紧接链尾。
    // Display blanking: 14-stage inverter chain packed on one row with only
    // 3 cells between stages, and disp_strobe/disp_en right after the tail.
    for i in 0..14u32 {
        let k = i + 3;
        let prev = if k == 3 {
            "dly2".to_string()
        } else {
            format!("dly{}", k - 1)
        };
        b.logic_gate(&not_t, (110 + i * 10, 194), &format!("dly{k}"), &[&prev]);
    }
    b.logic_gate(&and_t, (250, 194), "disp_strobe", &[&clk, "dly16"]);
    b.logic_gate(&not_t, (264, 194), "disp_en", &["disp_strobe"]);

    // 写地址译码：地址反相/低两位/高两位在左侧，we_hi 居中。
    // Write-address decode: inverters/low/high predecode on the left, we_hi centered.
    for (k, addr) in addr_nets.iter().enumerate() {
        b.logic_gate(
            &not_t,
            (24 + k as u32 * 16, 222),
            &format!("na{k}"),
            &[addr.as_str()],
        );
    }
    let a0 = addr_nets[0].as_str();
    let a1 = addr_nets[1].as_str();
    let a2 = addr_nets[2].as_str();
    let a3 = addr_nets[3].as_str();
    let alo_x = [24u32, 48, 72, 96];
    b.logic_gate(&and_t, (alo_x[0], 234), "alo0", &["na1", "na0"]);
    b.logic_gate(&and_t, (alo_x[1], 234), "alo1", &["na1", a0]);
    b.logic_gate(&and_t, (alo_x[2], 234), "alo2", &[a1, "na0"]);
    b.logic_gate(&and_t, (alo_x[3], 234), "alo3", &[a1, a0]);
    b.logic_gate(&and_t, (alo_x[0], 250), "ahi0", &["na3", "na2"]);
    b.logic_gate(&and_t, (alo_x[1], 250), "ahi1", &["na3", a2]);
    b.logic_gate(&and_t, (alo_x[2], 250), "ahi2", &[a3, "na2"]);
    b.logic_gate(&and_t, (alo_x[3], 250), "ahi3", &[a3, a2]);
    for k in 0..4u32 {
        let hi = format!("ahi{k}");
        b.logic_gate(
            &and_t,
            (132 + k * 24, 250),
            &format!("we_hi{k}"),
            &[&we, &hi],
        );
    }

    finish_matrix(b)
}

fn finish_matrix(b: Builder) -> Result<DotMatrix, DotMatrixError> {
    // ---------------------------------------------------------------
    // 布线全部网络（协商式 PathFinder）
    // Route all nets with negotiated PathFinder routing.
    // ---------------------------------------------------------------
    let mut net_names: Vec<String> = b.nets.keys().cloned().collect();
    net_names.sort();

    let mut nets = Vec::new();
    for name in &net_names {
        let spec = &b.nets[name];
        let source = spec
            .source
            .unwrap_or_else(|| panic!("网络 `{name}` 只有汇点没有源"));
        let mut goals: Vec<(u32, u32)> = Vec::new();
        let mut own: Vec<(u32, u32)> = Vec::new();
        for sink in &spec.sinks {
            if !goals.contains(&sink.goal) {
                goals.push(sink.goal);
            }
            own.push(sink.goal);
            own.extend(sink.own.iter().copied());
        }
        // 先接近处汇点：多目标树的支路若先奔远点，容易从近处引脚旁边擦过，
        // 把还没接的引脚用「禁止贴邻」规则封死。
        goals.sort_by_key(|&(x, z)| (x.abs_diff(source.0) + z.abs_diff(source.1), x, z));
        if goals.is_empty() {
            continue;
        }
        own.push(source);
        own.sort_unstable();
        own.dedup();
        nets.push(Net {
            name: name.clone(),
            source,
            goals,
            own,
        });
    }

    let total_nets = nets.len();
    let allowed_locks: BTreeSet<BlockPos> = b
        .intentional_locks
        .iter()
        .map(|&(x, z)| BlockPos::new(x, 1, z))
        .collect();
    let mut grid = negotiate_routes(&b.grid, &nets, &b.blocked, b.width, b.depth, &allowed_locks)?;
    grid.refresh_dust_shapes();
    grid.support_floor();

    let errors = grid.verify_with_allowed_locks(&allowed_locks);
    if !errors.is_empty() {
        return Err(DotMatrixError::Physical(errors));
    }

    Ok(DotMatrix {
        grid,
        inputs: b.inputs,
        pixels: b.pixels,
        rows: b.rows,
        cols: b.cols,
        matrix: b.matrix,
        nets: total_nets,
    })
}
#[cfg(test)]
mod tests {
    use super::*;

    /// 8×8 全量构建（含协商布线）在 release 下约 7 秒，默认跳过；改动共享
    /// 布局或布线后用 `cargo test --release -p redforge-core --lib dot_matrix_8x8 -- --ignored`
    /// 显式运行。
    ///
    /// The full 8×8 build takes ~7 s in release because of negotiated routing,
    /// so it is ignored by default; run it explicitly in release after layout
    /// or router edits.
    #[test]
    #[ignore = "8×8 negotiated routing is slow; run explicitly in release"]
    fn dot_matrix_8x8_builds_and_verifies() {
        let dm = build_8x8().expect("8x8 dot matrix should build");
        assert_eq!(dm.inputs.len(), 14);
        assert_eq!(dm.nets, 104);
        assert_eq!(dm.pixels.len(), 64);
        assert_eq!(dm.rows, ROWS_8);
        assert_eq!(dm.cols, COLS_8);
        assert_eq!(dm.grid.size(), [271, 4, 341]);
        assert_eq!(dm.grid.blocks().count(), 34_617);
        let col_x = |col: usize| {
            if col < COLS_8 / 2 {
                MATRIX_X_16 + col as u32 * COL_PITCH_16
            } else {
                MATRIX_X_16
                    + (COLS_16 as u32 / 2) * COL_PITCH_16
                    + CORRIDOR_16
                    + (col - COLS_8 / 2) as u32 * COL_PITCH_16
            }
        };
        let row_z = |row: usize| {
            if row < ROWS_8 / 2 {
                MATRIX_Z_16 + row as u32 * ROW_PITCH_16
            } else {
                BOTTOM_ROWS_Z_16 + (row - ROWS_8 / 2) as u32 * ROW_PITCH_16
            }
        };
        for row in 0..ROWS_8 {
            for col in 0..COLS_8 {
                let idx = dm.matrix[row][col];
                assert_eq!(dm.pixels[idx].row, row);
                assert_eq!(dm.pixels[idx].col, col);
                assert_eq!(
                    dm.lamp_pos(row, col),
                    BlockPos::new(col_x(col) + 5, 1, row_z(row))
                );
            }
        }
        for bit in 0..COLS_8 {
            assert_eq!(dm.input_lever("data", bit), Some((col_x(bit) - 2, 136)));
        }
        for (name, bit, x) in [
            ("clk", 0, 162),
            ("rst", 0, 150),
            ("we", 0, 138),
            ("addr", 0, 174),
            ("addr", 1, 186),
            ("addr", 2, 198),
        ] {
            assert_eq!(dm.input_lever(name, bit), Some((x, 136)));
        }
        // 64 个像素瓦片 × 4 个刻意的锁定坐标 + 3 个 DFF × 4 = 268。
        let raw = dm.grid.verify();
        assert_eq!(raw.len(), 268);
        assert!(raw
            .iter()
            .all(|e| matches!(e, PhysicalError::LockedRepeater { .. })));
        let allowed: BTreeSet<BlockPos> = raw
            .iter()
            .filter_map(|e| match e {
                PhysicalError::LockedRepeater { pos, .. } => Some(*pos),
                _ => None,
            })
            .collect();
        assert_eq!(allowed.len(), 268);
        assert!(dm.grid.verify_with_allowed_locks(&allowed).is_empty());
    }

    /// 16×16 全量构建（含协商布线）在 release 下约 18 秒，默认仍跳过；改动点阵屏
    /// 布局或布线后用 `cargo test --release -p redforge-core --lib dot_matrix_16x16 -- --ignored`
    /// 显式运行。
    ///
    /// The full 16×16 build takes ~18 s in release because of negotiated routing,
    /// so it is ignored by default; run it explicitly in release after layout or
    /// router edits.
    #[test]
    #[ignore = "16×16 negotiated routing is slow; run explicitly in release"]
    fn dot_matrix_16x16_builds_and_verifies() {
        let dm = build_16x16().expect("16x16 dot matrix should build");
        assert_eq!(dm.inputs.len(), 23);
        assert_eq!(dm.nets, 166);
        assert_eq!(dm.pixels.len(), 256);
        assert_eq!(dm.rows, ROWS_16);
        assert_eq!(dm.cols, COLS_16);
        assert_eq!(dm.grid.size(), [334, 4, 405]);
        assert_eq!(dm.grid.blocks().count(), 71_624);
        let col_x = |col: usize| {
            if col < COLS_16 / 2 {
                MATRIX_X_16 + col as u32 * COL_PITCH_16
            } else {
                MATRIX_X_16
                    + (COLS_16 as u32 / 2) * COL_PITCH_16
                    + CORRIDOR_16
                    + (col - COLS_16 / 2) as u32 * COL_PITCH_16
            }
        };
        let row_z = |row: usize| {
            if row < ROWS_16 / 2 {
                MATRIX_Z_16 + row as u32 * ROW_PITCH_16
            } else {
                BOTTOM_ROWS_Z_16 + (row - ROWS_16 / 2) as u32 * ROW_PITCH_16
            }
        };
        for row in 0..ROWS_16 {
            for col in 0..COLS_16 {
                let idx = dm.matrix[row][col];
                assert_eq!(dm.pixels[idx].row, row);
                assert_eq!(dm.pixels[idx].col, col);
                assert_eq!(
                    dm.lamp_pos(row, col),
                    BlockPos::new(col_x(col) + 5, 1, row_z(row))
                );
            }
        }
        for bit in 0..COLS_16 {
            assert_eq!(dm.input_lever("data", bit), Some((col_x(bit) - 2, 136)));
        }
        for (name, bit, x) in [
            ("clk", 0, 162),
            ("rst", 0, 150),
            ("we", 0, 138),
            ("addr", 0, 174),
            ("addr", 1, 186),
            ("addr", 2, 198),
            ("addr", 3, 210),
        ] {
            assert_eq!(dm.input_lever(name, bit), Some((x, 136)));
        }
        // 256 个像素瓦片 × 4 个刻意的锁定坐标 + 4 个 DFF × 4 = 1040。
        let raw = dm.grid.verify();
        assert_eq!(raw.len(), 1040);
        assert!(raw
            .iter()
            .all(|e| matches!(e, PhysicalError::LockedRepeater { .. })));
        let allowed: BTreeSet<BlockPos> = raw
            .iter()
            .filter_map(|e| match e {
                PhysicalError::LockedRepeater { pos, .. } => Some(*pos),
                _ => None,
            })
            .collect();
        assert_eq!(allowed.len(), 1040);
        assert!(dm.grid.verify_with_allowed_locks(&allowed).is_empty());
    }

    #[test]
    fn dot_matrix_4x4_builds_and_verifies() {
        let dm = build_4x4().expect("dot matrix should build");
        assert_eq!(dm.inputs.len(), 9);
        assert_eq!(dm.nets, 35);
        assert_eq!(dm.pixels.len(), 16);
        for row in 0..ROWS {
            for col in 0..COLS {
                let idx = dm.matrix[row][col];
                assert_eq!(dm.pixels[idx].row, row);
                assert_eq!(dm.pixels[idx].col, col);
                assert_eq!(
                    dm.lamp_pos(row, col),
                    BlockPos::new(
                        MATRIX_X + col as u32 * COL_PITCH + 5,
                        1,
                        MATRIX_Z + row as u32 * ROW_PITCH
                    )
                );
            }
        }
        let port = |name: &str, bit: usize| {
            dm.inputs
                .iter()
                .find(|p| p.name == name && p.bit == bit)
                .map(|p| p.lever)
        };
        assert_eq!(port("clk", 0), Some((8, 100)));
        assert_eq!(port("we", 0), Some((8, 106)));
        assert_eq!(port("addr", 0), Some((8, 112)));
        assert_eq!(port("addr", 1), Some((8, 118)));
        assert_eq!(port("data", 0), Some((8, 124)));
        assert_eq!(port("data", 1), Some((8, 130)));
        assert_eq!(port("data", 2), Some((8, 136)));
        assert_eq!(port("data", 3), Some((8, 142)));
        assert_eq!(port("rst", 0), Some((8, 148)));
        assert_eq!(dm.input_lever("rst", 0), Some((8, 148)));
        assert_eq!(dm.input_lever("clk", 1), None);
        assert_eq!(dm.grid.size(), [143, 4, 167]);
        assert_eq!(dm.grid.blocks().count(), 10_781);

        // 不传白名单时，只应报告 72 条刻意锁定（36 对，每对两端各报一次；
        // 16 像素瓦片 × 2 + 2 个 DFF × 2 = 36 个主中继器被侧中继器锁定）。
        let raw = dm.grid.verify();
        assert_eq!(raw.len(), 72);
        assert!(raw
            .iter()
            .all(|e| matches!(e, PhysicalError::LockedRepeater { .. })));
        let mut closed: BTreeSet<BlockPos> = BTreeSet::new();
        let mut locked_mains: BTreeSet<BlockPos> = BTreeSet::new();
        let mut expect_tile = |ax: u32, az: u32| {
            for (x, z) in [(ax, az - 1), (ax, az), (ax + 2, az), (ax + 2, az + 1)] {
                closed.insert(BlockPos::new(x, 1, z));
            }
            locked_mains.insert(BlockPos::new(ax, 1, az));
            locked_mains.insert(BlockPos::new(ax + 2, 1, az));
        };
        for row in 0..ROWS {
            for col in 0..COLS {
                let ax = MATRIX_X + col as u32 * COL_PITCH;
                let az = MATRIX_Z + row as u32 * ROW_PITCH;
                expect_tile(ax, az);
            }
        }
        for (ax, az) in [(24, 104), (44, 104)] {
            expect_tile(ax, az);
        }
        assert_eq!(closed.len(), 72);
        assert_eq!(locked_mains.len(), 36);
        let mut reported: BTreeSet<BlockPos> = BTreeSet::new();
        for error in &raw {
            if let PhysicalError::LockedRepeater { pos, other } = error {
                assert!(closed.contains(pos) && closed.contains(other));
                assert_ne!(pos, other);
                assert_eq!(
                    (pos.x as i64 - other.x as i64).abs() + (pos.z as i64 - other.z as i64).abs(),
                    1,
                    "锁定对必须相邻: {pos:?} {other:?}"
                );
                reported.insert(*pos);
            }
        }
        assert_eq!(reported, closed);
        assert!(dm.grid.verify_with_allowed_locks(&closed).is_empty());
        // 白名单不是空放行：无论摘掉主中继器还是锁定它的侧中继器，都必须报错。
        for removed in [
            BlockPos::new(MATRIX_X, 1, MATRIX_Z),
            BlockPos::new(MATRIX_X, 1, MATRIX_Z - 1),
            BlockPos::new(24, 1, 104),
            BlockPos::new(24, 1, 103),
        ] {
            let mut missing_one = closed.clone();
            missing_one.remove(&removed);
            let errors = dm.grid.verify_with_allowed_locks(&missing_one);
            assert!(
                errors.iter().any(|e| matches!(
                    e,
                    PhysicalError::LockedRepeater { pos, .. } if *pos == removed
                )),
                "摘掉白名单坐标 {removed:?} 后应报告 LockedRepeater"
            );
        }
    }
}
