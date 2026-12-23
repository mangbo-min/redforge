//! P3 点阵屏：独立 4×4 / 16×16 帧缓冲 + 扫描显示控制器。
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
//! 边界：4×4 和 16×16 都是单色 1 位/像素的独立显示模块，不是通用显存编译器；
//! DSL 还没有数组/动态索引，点阵屏暂时通过专用构建器生成。
//!
//! English summary: P3 dot matrix displays are independent monochrome
//! frame-buffer modules. A 4×4 variant uses a 2-bit Johnson scan counter,
//! while the 16×16 variant uses a 4-bit synchronous binary counter with
//! two-stage row/write decoding. Because a binary counter can flip several
//! bits at once, the 16×16 display latches are blanked by `disp_en` (a
//! stretched strobe from a 14-stage inverter chain, NAND-gated into
//! `hi{k}_g`) while the counter and decoders settle; the DFF `lock_b` path
//! has a 4-inverter delay buffer so blanking always asserts first. The
//! external interface stays a simple `clk/rst/we + addr/data` bus; all
//! scanning and lamp driving happen inside the module. Both boards export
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
/// 16×16 板面尺寸。像素阵列占上方约 270×260，控制器在下方。
const BOARD_WIDTH_16: u32 = 304;
const BOARD_DEPTH_16: u32 = 420;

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
    matrix_x: u32,
    matrix_z: u32,
    width: u32,
    depth: u32,
    matrix: Vec<Vec<usize>>,
}

impl Builder {
    fn new(rows: usize, cols: usize, width: u32, depth: u32, matrix_x: u32, matrix_z: u32) -> Self {
        Self {
            grid: PhysicalGrid::new(),
            blocked: HashSet::new(),
            nets: HashMap::new(),
            intentional_locks: HashSet::new(),
            inputs: Vec::new(),
            pixels: Vec::new(),
            rows,
            cols,
            matrix_x,
            matrix_z,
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
        let ax = self.matrix_x + col as u32 * COL_PITCH;
        let az = self.matrix_z + row as u32 * ROW_PITCH;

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
        self.define_sink(&format!("lock_v{row}"), lock_v, &[]);
        self.define_sink(&format!("lock_d{row}"), lock_d, &[]);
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

    let verbose = std::env::var_os("RF_ROUTE_VERBOSE").is_some();
    let route_start = std::time::Instant::now();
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
        let mut per_net_conflicts: Vec<usize> = if verbose {
            vec![0; nets.len()]
        } else {
            Vec::new()
        };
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
                    if verbose {
                        per_net_conflicts[ri] += 1;
                    }
                    conflict_nets.insert(ri);
                }
            }
        }
        if verbose {
            eprintln!(
                "[route] iter {iteration}: dirty={} conflicts={conflict_cells} elapsed={:.1}s",
                dirty.len(),
                route_start.elapsed().as_secs_f64()
            );
            let mut ranked: Vec<usize> = (0..nets.len()).collect();
            ranked.sort_unstable_by_key(|&i| std::cmp::Reverse(per_net_conflicts[i]));
            let top: Vec<String> = ranked
                .iter()
                .take(12)
                .filter(|&&i| per_net_conflicts[i] > 0)
                .map(|&i| format!("{}={}", nets[i].name, per_net_conflicts[i]))
                .collect();
            if !top.is_empty() {
                eprintln!("[route]   hot: {}", top.join(" "));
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
            if verbose {
                eprintln!(
                    "[route]   materialized: disconnected={} physical_errors={} elapsed={:.1}s",
                    disconnected.len(),
                    physical_errors.len(),
                    route_start.elapsed().as_secs_f64()
                );
            }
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

/// 构建 16×16 点阵屏：256 个像素瓦片、4 位二进制行计数器和 16 路行/写译码。
///
/// 像素阵列仍是 [`build_4x4`] 的两级中继器锁存瓦片，只是按 16×16 平铺；
/// 控制器使用 4 位同步二进制计数器（Johnson 计数器要 16 行需要 8 个 DFF，
/// 二进制计数只需 4 个 DFF + 译码门）。`rst` 在 `clk` 上升沿同步清零。
///
/// Build the 16×16 display: 256 pixel tiles, a 4-bit synchronous binary row
/// counter, and 16-way scan/write row decoders. The pixels reuse the same
/// two-stage repeater-latch tile as [`build_4x4`]; `rst` clears the counter
/// synchronously on a rising `clk` edge (row 0).
pub fn build_16x16() -> Result<DotMatrix, DotMatrixError> {
    let mut b = Builder::new(
        ROWS_16,
        COLS_16,
        BOARD_WIDTH_16,
        BOARD_DEPTH_16,
        MATRIX_X_16,
        MATRIX_Z_16,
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
    // 2. 输入拉杆：数据总线在左上，控制/地址在左中（靠近控制器）
    // 2. Input levers: data bus at top-left, control/address near controller
    // ---------------------------------------------------------------
    for bit in 0..COLS_16 {
        b.input_lever("data", bit, 8, 20 + bit as u32 * 6);
    }
    let mut lever_z = 200;
    let controls: [(&str, usize); 7] = [
        ("clk", 0),
        ("rst", 0),
        ("we", 0),
        ("addr", 0),
        ("addr", 1),
        ("addr", 2),
        ("addr", 3),
    ];
    for (name, bit) in controls {
        b.input_lever(name, bit, 8, lever_z);
        lever_z += 6;
    }

    // ---------------------------------------------------------------
    // 3. 扫描计数器：4 位同步二进制计数器 + 统一选通脉冲
    // 3. Scan counter: 4-bit synchronous binary counter + shared strobe
    // ---------------------------------------------------------------
    let dff0 = b.dff_cell(48, 288);
    let dff1 = b.dff_cell(80, 288);
    let dff2 = b.dff_cell(112, 288);
    let dff3 = b.dff_cell(144, 288);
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

    let not_t = CellTemplate::not_wall();
    let nand_t = CellTemplate::nand();
    let and_t = CellTemplate::and_cell();
    // 控制器门阵留出布线通道：横向 20 格、纵向 12 格间距，避免 107 个门
    // 的引脚与反馈线在 14×10 密网格里互相饿死。
    let at = |col: u32, row: u32| (24 + col * 20, 306 + row * 12);

    // 第 0 行：复位/时钟选通/四个扫描位反相。
    // DFF 的 `lock_b` 经过 4 级反相缓冲（保持极性、增加延迟），保证显示消隐
    // 先于计数位变化生效，而不是让两条分支赛跑。
    // Row 0: reset, clock strobe, and inverters for the four counter bits.
    // The DFF lock_b path goes through a 4-inverter delay buffer so display
    // blanking always asserts before any counter bit can move.
    b.logic_gate(&not_t, at(0, 0), "nrst", &[&rst]);
    b.logic_gate(&not_t, at(1, 0), "nclk", &[&clk]);
    b.logic_gate(&not_t, at(2, 0), "dly1", &["nclk"]);
    b.logic_gate(&not_t, at(3, 0), "dly2", &["dly1"]);
    b.logic_gate(&and_t, at(4, 0), "strobe", &[&clk, "dly2"]);
    b.logic_gate(&not_t, at(5, 0), "lock_b_sig", &["strobe"]);
    b.logic_gate(&not_t, at(10, 0), "lock_b_b1", &["lock_b_sig"]);
    b.logic_gate(&not_t, at(11, 0), "lock_b_b2", &["lock_b_b1"]);
    b.logic_gate(&not_t, at(12, 0), "lock_b_b3", &["lock_b_b2"]);
    b.logic_gate(&not_t, at(13, 0), "lock_b_b4", &["lock_b_b3"]);
    for dff in [&dff0, &dff1, &dff2, &dff3] {
        b.define_sink("lock_b_b4", dff.lock_b, &[]);
    }
    b.logic_gate(&not_t, at(6, 0), "nq0", &["q0"]);
    b.logic_gate(&not_t, at(7, 0), "nq1", &["q1"]);
    b.logic_gate(&not_t, at(8, 0), "nq2", &["q2"]);
    b.logic_gate(&not_t, at(9, 0), "nq3", &["q3"]);

    // 第 1 行：q1/q2 的异或与下一状态。
    // q1' = q1 xor q0；q2' = q2 xor (q1 & q0)；q10 = q1 & q0 还兼作显示低两位译码。
    // Row 1: XOR/next-state logic for q1 and q2; q10 also serves as decode lo[3].
    b.logic_gate(&nand_t, at(0, 1), "t1", &["q1", "q0"]);
    b.logic_gate(&nand_t, at(1, 1), "u1", &["q1", "t1"]);
    b.logic_gate(&nand_t, at(2, 1), "v1", &["q0", "t1"]);
    b.logic_gate(&nand_t, at(3, 1), "xor1", &["u1", "v1"]);
    b.logic_gate(&and_t, at(4, 1), "d1", &["xor1", "nrst"]);
    b.logic_gate(&and_t, at(5, 1), "q10", &["q1", "q0"]);
    b.logic_gate(&nand_t, at(6, 1), "t2", &["q2", "q10"]);
    b.logic_gate(&nand_t, at(7, 1), "u2", &["q2", "t2"]);
    b.logic_gate(&nand_t, at(8, 1), "v2", &["q10", "t2"]);
    b.logic_gate(&nand_t, at(9, 1), "xor2", &["u2", "v2"]);
    b.logic_gate(&and_t, at(10, 1), "d2", &["xor2", "nrst"]);

    // 第 2 行：q3 的下一状态、d0，以及显示译码的 2→4 预译码。
    // q3' = q3 xor (q2 & q1 & q0)。高两位预译码也放在这一行，紧邻下一行
    // 的选通门控级，避免 16×16 的预译码/分发放到控制器远端引发拥塞。
    // Row 2: next state for q3/d0 and 2→4 predecode for the display rows.
    b.logic_gate(&and_t, at(0, 2), "q210", &["q2", "q10"]);
    b.logic_gate(&nand_t, at(1, 2), "t3", &["q3", "q210"]);
    b.logic_gate(&nand_t, at(2, 2), "u3", &["q3", "t3"]);
    b.logic_gate(&nand_t, at(3, 2), "v3", &["q210", "t3"]);
    b.logic_gate(&nand_t, at(4, 2), "xor3", &["u3", "v3"]);
    b.logic_gate(&and_t, at(5, 2), "d3", &["xor3", "nrst"]);
    b.logic_gate(&and_t, at(6, 2), "d0", &["nq0", "nrst"]);
    b.logic_gate(&and_t, at(7, 2), "lo0", &["nq1", "nq0"]);
    b.logic_gate(&and_t, at(8, 2), "lo1", &["nq1", "q0"]);
    b.logic_gate(&and_t, at(9, 2), "lo2", &["q1", "nq0"]);
    b.logic_gate(&and_t, at(10, 2), "hi0", &["nq3", "nq2"]);
    b.logic_gate(&and_t, at(11, 2), "hi1", &["nq3", "q2"]);
    b.logic_gate(&and_t, at(12, 2), "hi2", &["q3", "nq2"]);
    b.logic_gate(&and_t, at(13, 2), "hi3", &["q3", "q2"]);

    b.define_sink("d0", dff0.d, &[]);
    b.define_sink("d1", dff1.d, &[]);
    b.define_sink("d2", dff2.d, &[]);
    b.define_sink("d3", dff3.d, &[]);

    // 显示消隐：把短选通脉冲展宽成一条长脉冲后取反，得到 `disp_en`。
    // `disp_en=0` 期间所有行的 `hi{k}_g` 被压成 0，显示锁存全部锁闭；等
    // 计数器各比特与两级预译码都稳定后再打开选中行，避免二进制计数器
    // 多位同时翻转时的译码毛刺提前点亮别的行。14 级反相链故意分散在控制器
    // 右侧空白列，既提供足够的展宽时间，也避开主信号走廊。
    // Display blanking: stretch the short strobe into a long pulse and invert
    // it to `disp_en`. While disp_en=0 every hi_g is forced low, locking all
    // display latches until the counter bits and predecode settle. The 14-stage
    // inverter chain sits in the free right-hand columns for delay without
    // crowding the main signal channels.
    let delay_positions = [
        (5u32, 8u32),
        (5, 9),
        (5, 10),
        (5, 11),
        (5, 12),
        (5, 13),
        (6, 10),
        (6, 11),
        (6, 12),
        (6, 13),
        (7, 10),
        (7, 11),
        (7, 12),
        (7, 13),
    ];
    for (i, k) in (3..=16u32).enumerate() {
        let prev = if k == 3 {
            "dly2".to_string()
        } else {
            format!("dly{}", k - 1)
        };
        let (row, col) = delay_positions[i];
        b.logic_gate(&not_t, at(col, row), &format!("dly{k}"), &[&prev]);
    }
    b.logic_gate(&and_t, at(11, 1), "disp_strobe", &[&clk, "dly16"]);
    b.logic_gate(&not_t, at(12, 1), "disp_en", &["disp_strobe"]);

    // 第 3 行：lock_d0..7 + 用 `disp_en` 门控的显示高两位预译码。
    // 显示消隐先于计数位变化生效，并一直保持到预译码稳定；这比只借用
    // `lock_b_sig` 的直接分支更稳，因为 DFF 与显示门控不再共享一条竞争路径。
    // hi_g 放在对应 hi 的正下方，缩短预译码到行锁存译码的走线。
    // Row 3: lock_d0..7 + display high-pair predecode gated by disp_en.
    let lo_names = ["lo0", "lo1", "lo2", "q10"];
    for r in 0..8usize {
        let hi = format!("hi{}_g", r / 4);
        let lo = lo_names[r % 4];
        b.logic_gate(&nand_t, at(r as u32, 3), &format!("lock_d{r}"), &[&hi, lo]);
    }
    for k in 0..4u32 {
        let hi = format!("hi{k}");
        b.logic_gate(
            &and_t,
            at(10 + k, 3),
            &format!("hi{k}_g"),
            &[&hi, "disp_en"],
        );
    }

    // 第 4 行：写地址反相 + lock_d8..15。
    // Row 4: write-address inverters + lock_d8..15.
    for (k, addr) in addr_nets.iter().enumerate() {
        b.logic_gate(&not_t, at(k as u32, 4), &format!("na{k}"), &[addr.as_str()]);
    }
    for r in 8..16usize {
        let hi = format!("hi{}_g", r / 4);
        let lo = lo_names[r % 4];
        b.logic_gate(
            &nand_t,
            at((r - 4) as u32, 4),
            &format!("lock_d{r}"),
            &[&hi, lo],
        );
    }

    // 第 5 行：写地址低/高两位预译码。
    // Row 5: write-address low/high predecode.
    b.logic_gate(&and_t, at(0, 5), "alo0", &["na1", "na0"]);
    b.logic_gate(&and_t, at(1, 5), "alo1", &["na1", &addr_nets[0]]);
    b.logic_gate(&and_t, at(2, 5), "alo2", &[&addr_nets[1], "na0"]);
    b.logic_gate(&and_t, at(3, 5), "alo3", &[&addr_nets[1], &addr_nets[0]]);
    b.logic_gate(&and_t, at(4, 5), "ahi0", &["na3", "na2"]);
    b.logic_gate(&and_t, at(5, 5), "ahi1", &["na3", &addr_nets[2]]);
    b.logic_gate(&and_t, at(6, 5), "ahi2", &[&addr_nets[3], "na2"]);
    b.logic_gate(&and_t, at(7, 5), "ahi3", &[&addr_nets[3], &addr_nets[2]]);

    // 第 6 行：we 门控高两位地址（we_hi0..3）。
    // Row 6: gate the high-pair write predecode with we (we_hi0..3).
    for k in 0..4u32 {
        let hi = format!("ahi{k}");
        b.logic_gate(&and_t, at(4 + k, 6), &format!("we_hi{k}"), &[&we, &hi]);
    }

    // 第 7–8 行：lock_v0..15 = NAND(we_hi[r/4], alo[r%4])。
    // 先算 we & hi，再由 NAND 合成 4 输入写译码（低有效）。
    // Rows 7–8: lock_v0..15; AND(we, hi) then NAND with lo forms the
    // active-low 4-input write decode.
    let alo_names = ["alo0", "alo1", "alo2", "alo3"];
    for r in 0..16usize {
        let hi = format!("we_hi{}", r / 4);
        let lo = alo_names[r % 4];
        let row = 7 + (r / 8) as u32;
        let col = (r % 8) as u32;
        b.logic_gate(&nand_t, at(col, row), &format!("lock_v{r}"), &[&hi, lo]);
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
        assert_eq!(dm.nets, 134);
        assert_eq!(dm.pixels.len(), 256);
        assert_eq!(dm.rows, ROWS_16);
        assert_eq!(dm.cols, COLS_16);
        assert_eq!(dm.grid.size(), [295, 4, 409]);
        assert_eq!(dm.grid.blocks().count(), 76_395);
        for row in 0..ROWS_16 {
            for col in 0..COLS_16 {
                let idx = dm.matrix[row][col];
                assert_eq!(dm.pixels[idx].row, row);
                assert_eq!(dm.pixels[idx].col, col);
                assert_eq!(
                    dm.lamp_pos(row, col),
                    BlockPos::new(
                        MATRIX_X_16 + col as u32 * COL_PITCH + 5,
                        1,
                        MATRIX_Z_16 + row as u32 * ROW_PITCH
                    )
                );
            }
        }
        for bit in 0..COLS_16 {
            assert_eq!(dm.input_lever("data", bit), Some((8, 20 + bit as u32 * 6)));
        }
        for (name, bit, z) in [
            ("clk", 0, 200),
            ("rst", 0, 206),
            ("we", 0, 212),
            ("addr", 0, 218),
            ("addr", 1, 224),
            ("addr", 2, 230),
            ("addr", 3, 236),
        ] {
            assert_eq!(dm.input_lever(name, bit), Some((8, z)));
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
