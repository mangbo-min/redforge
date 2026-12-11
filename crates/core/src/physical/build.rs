//! 从位级网表生成**真实红石**电路（M3-c）。
//!
//! M3-b 的增加器是手写坐标的演示板：9 个 NAND 单元的位置和每条网络都在代码里
//! 写死。本模块把这一步自动化：
//!
//! 1. [`lower_to_nand`] 把 [`BitDesign`] 中的 AND / OR / XOR / NOT / MUX
//!    全部拆成 NAND（NAND 是功能完备的），同时做常量折叠与相同门复用；
//! 2. [`build`] 按逻辑层级摆放 NAND 单元，为每个输入端口留出西侧接入格，
//!    用 M3-b 的 A* 路由器把驱动点连到所有汇点，长线自动插中继器；
//! 3. 输入拉杆、输出红石灯和电源由构建器统一生成，返回带坐标的端口表，
//!    harness 可以直接据此生成 spec。
//!
//! 限制：M4 起 `Dff` 会展开成主从两级门控 D 锁存器。锁存器由两个交叉
//! 耦合 NAND 组成，因此展开后的网表允许**反馈环**；线性布局按门序号摆放，
//! 反馈线由同一个 A* 路由器回绕。含时序单元的网表不使用按逻辑层分列的布局，
//! 因为那需要无环拓扑序。
//!
//! 物理正确性仍由 [`PhysicalGrid::verify`] 兜底，逻辑正确性由
//! [`NandNetlist::eval`]（组合）和 harness 的逐 tick 序列（时序）共同验证。

use std::collections::{HashMap, HashSet};
use std::fmt;

use crate::bitblast::{BitDesign, BitDriver, BitGate, BitOp};

use super::cells::{CellInstance, CellTemplate};
use super::route::{insert_tree_repeaters, route_tree_checked, RouteOptions};
use super::{BlockPos, PhysicalBlock, PhysicalGrid, Shape};

/// NAND 单元模板的宽度与深度（与 [`CellTemplate::nand`] 一致）。
const CELL_WIDTH: u32 = 6;
const CELL_DEPTH: u32 = 5;

/// 输出夹具的排布方式。
///
/// 默认是右侧一列红石灯；`SevenSegment` 把 7 个输出位按 `a..g` 摆成
/// 一个紧凑的七段数码管，每段一盏灯。后者适合 `output [6:0] seg` 的
/// 译码器，粘贴后可以直接看出显示的数字。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OutputStyle {
    /// 每个输出位一盏灯，沿板子右侧竖直排列。
    #[default]
    Columns,
    /// 7 位输出按七段数码管形状摆放（bit 0 = a … bit 6 = g）。
    SevenSegment,
}

/// 紧凑七段数码管的灯位（相对显示面板左上角，`(x, z)`）。
///
/// 每段只放一盏灯，保持扇出和 harness 用例都可控；灯位之间的间距保证
/// 任何一段的馈线和它的南北隔离石都不会贴到另一段的灯：
///
/// ```text
///             a
///         f       b
///             g
///         e       c
///             d
/// ```
const SEGMENT_LAMPS: [(u32, u32); 7] = [
    (9, 0),   // a, bit 0
    (15, 4),  // b, bit 1
    (15, 12), // c, bit 2
    (9, 16),  // d, bit 3
    (3, 12),  // e, bit 4
    (3, 4),   // f, bit 5
    (9, 8),   // g, bit 6
];

/// 显示面板的尺寸与它和逻辑区之间的走线走廊宽度。
const SEGMENT_PANEL_WIDTH: u32 = 16;
const SEGMENT_PANEL_DEPTH: u32 = 18;
const SEGMENT_PANEL_GAP: u32 = 8;

/// 构建失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    /// 设计里有时序单元；当前物理后端只支持组合逻辑。
    SequentialUnsupported { gate: String },
    /// 某个逻辑门的输入数量不符合预期。
    BadArity {
        gate: String,
        op: &'static str,
        expected: usize,
        actual: usize,
    },
    /// 某条网络在给定板面内无法布通。
    RouteFailed {
        from: (u32, u32),
        to: (u32, u32),
        net: String,
    },
    /// 七段显示夹具要求正好 7 个输出位。
    DisplayNeedsSevenOutputs { actual: usize },
    /// 板面尺寸溢出（极端大的设计）。
    TooLarge,
}

impl BuildError {
    /// 稳定的错误分类，供 CLI / Studio 做结构化展示。
    pub fn kind(&self) -> &'static str {
        match self {
            BuildError::SequentialUnsupported { .. } => "sequential_unsupported",
            BuildError::BadArity { .. } => "bad_arity",
            BuildError::RouteFailed { .. } => "route_failed",
            BuildError::DisplayNeedsSevenOutputs { .. } => "display_needs_seven_outputs",
            BuildError::TooLarge => "too_large",
        }
    }
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::SequentialUnsupported { gate } => {
                write!(f, "物理后端只支持组合逻辑，门 `{gate}` 是时序单元（Dff）")
            }
            BuildError::BadArity {
                gate,
                op,
                expected,
                actual,
            } => write!(
                f,
                "门 `{gate}`（{op}）期望 {expected} 个输入，实际 {actual} 个"
            ),
            BuildError::RouteFailed { from, to, net } => {
                write!(f, "网络 `{net}` 从 {from:?} 到 {to:?} 布线失败")
            }
            BuildError::DisplayNeedsSevenOutputs { actual } => {
                write!(f, "七段显示夹具需要正好 7 个输出位，当前有 {actual} 个")
            }
            BuildError::TooLarge => write!(f, "设计超出物理后端支持的板面尺寸"),
        }
    }
}

impl std::error::Error for BuildError {}

/// 位级网表中的一个信号源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Signal {
    /// 顶层输入的第 `usize` 位（按端口顺序、LSB 在前扁平化）。
    Input(usize),
    /// 常量 0 / 1。
    Const(bool),
    /// 第 `usize` 个 NAND 门的输出。
    Gate(usize),
}

/// 一个 2 输入 NAND 门。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NandGate {
    pub a: Signal,
    pub b: Signal,
}

/// 扁平的输入位名称。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputBit {
    pub name: String,
    /// 端口内的位下标，LSB 为 0。
    pub bit: usize,
}

/// 一个输出位及其驱动信号。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputBit {
    pub name: String,
    pub bit: usize,
    pub signal: Signal,
}

/// 只含 NAND 的网表。时序设计降级后会包含反馈环。
#[derive(Debug, Clone, Default)]
pub struct NandNetlist {
    pub name: String,
    pub inputs: Vec<InputBit>,
    pub outputs: Vec<OutputBit>,
    pub gates: Vec<NandGate>,
    /// 是否包含 `Dff` 展开出的反馈网络。
    pub sequential: bool,
}

impl NandNetlist {
    /// 按输入向量求值，返回输出位（顺序与 [`Self::outputs`] 一致）。
    ///
    /// 纯逻辑求值，不涉及红石时序；用于验证降级本身是否等价。
    ///
    /// 只适用于组合网表。时序网表含反馈环，需要逐 tick 仿真，见 harness。
    pub fn eval(&self, inputs: &[bool]) -> Vec<bool> {
        assert!(
            !self.sequential,
            "eval() 只适用于组合网表；时序网表请用 harness 逐 tick 验证"
        );
        assert_eq!(
            inputs.len(),
            self.inputs.len(),
            "input vector has wrong width"
        );
        let mut values: Vec<bool> = Vec::with_capacity(self.gates.len());
        let value_of = |sig: Signal, values: &[bool]| -> bool {
            match sig {
                Signal::Const(v) => v,
                Signal::Input(i) => inputs[i],
                Signal::Gate(g) => values[g],
            }
        };
        for gate in &self.gates {
            let a = value_of(gate.a, &values);
            let b = value_of(gate.b, &values);
            values.push(!(a && b));
        }
        self.outputs
            .iter()
            .map(|o| value_of(o.signal, &values))
            .collect()
    }
}

/// 把位级设计拆成只含 NAND 的组合网表。
///
/// * `Not a` → `NAND(a, a)`
/// * `And a,b` → `NAND(NAND(a,b), NAND(a,b))`
/// * `Or a,b` → `NAND(NAND(a,a), NAND(b,b))`
/// * `Xor a,b` → 4 个 NAND
/// * `Mux sel,a,b` → `(sel & a) | (!sel & b)`，4 个 NAND
///
/// 常量会被折叠；相同的 NAND 输入对会复用同一个门，因此扇出可能大于 1。
pub fn lower_to_nand(design: &BitDesign) -> Result<NandNetlist, BuildError> {
    Lowerer::new(design).run()
}

struct Lowerer<'a> {
    design: &'a BitDesign,
    out: NandNetlist,
    bit_signal: HashMap<usize, Signal>,
    gate_signal: HashMap<usize, Signal>,
    cache: HashMap<(Signal, Signal), usize>,
}

impl<'a> Lowerer<'a> {
    fn new(design: &'a BitDesign) -> Self {
        Self {
            design,
            out: NandNetlist {
                name: design.name.clone(),
                ..Default::default()
            },
            bit_signal: HashMap::new(),
            gate_signal: HashMap::new(),
            cache: HashMap::new(),
        }
    }

    fn run(mut self) -> Result<NandNetlist, BuildError> {
        let mut flat = 0usize;
        for port in &self.design.inputs {
            for (bit, id) in port.bits.iter().enumerate() {
                self.bit_signal.insert(*id, Signal::Input(flat));
                self.out.inputs.push(InputBit {
                    name: port.name.clone(),
                    bit,
                });
                flat += 1;
            }
        }
        for port in &self.design.outputs {
            for (bit, id) in port.bits.iter().enumerate() {
                let signal = self.signal_of_bit(*id)?;
                self.out.outputs.push(OutputBit {
                    name: port.name.clone(),
                    bit,
                    signal,
                });
            }
        }
        Ok(self.out)
    }

    fn signal_of_bit(&mut self, id: usize) -> Result<Signal, BuildError> {
        if let Some(sig) = self.bit_signal.get(&id) {
            return Ok(*sig);
        }
        let driver = match self.design.bits.get(id) {
            Some(v) => v.driver,
            None => return Ok(Signal::Const(false)),
        };
        let sig = match driver {
            BitDriver::Input => {
                // 未登记的输入位只可能来自异常构造；给一个稳定占位。
                let index = self.out.inputs.len();
                self.out.inputs.push(InputBit {
                    name: format!("in{index}"),
                    bit: 0,
                });
                Signal::Input(index)
            }
            BitDriver::Const(v) => Signal::Const(v),
            BitDriver::Gate(gi) => self.materialize(gi)?,
        };
        self.bit_signal.insert(id, sig);
        Ok(sig)
    }

    fn materialize(&mut self, gi: usize) -> Result<Signal, BuildError> {
        if let Some(sig) = self.gate_signal.get(&gi) {
            return Ok(*sig);
        }
        let gate = match self.design.gates.get(gi) {
            Some(g) => g.clone(),
            None => return Ok(Signal::Const(false)),
        };
        if gate.op == BitOp::Dff {
            return self.materialize_dff(gi, &gate);
        }
        let mut args = Vec::with_capacity(gate.args.len());
        for id in &gate.args {
            args.push(self.signal_of_bit(*id)?);
        }
        let arity = match gate.op {
            BitOp::Not => 1,
            BitOp::And | BitOp::Or | BitOp::Xor => 2,
            BitOp::Mux => 3,
            BitOp::Dff => 2,
        };
        if args.len() != arity {
            return Err(BuildError::BadArity {
                gate: gate.name.clone(),
                op: gate.op.as_str(),
                expected: arity,
                actual: args.len(),
            });
        }
        let sig = match gate.op {
            BitOp::Not => self.nand(args[0], args[0]),
            BitOp::And => {
                let t = self.nand(args[0], args[1]);
                self.nand(t, t)
            }
            BitOp::Or => {
                let na = self.nand(args[0], args[0]);
                let nb = self.nand(args[1], args[1]);
                self.nand(na, nb)
            }
            BitOp::Xor => {
                let t = self.nand(args[0], args[1]);
                let u = self.nand(args[0], t);
                let v = self.nand(args[1], t);
                self.nand(u, v)
            }
            BitOp::Mux => {
                let sel = args[0];
                let ns = self.nand(sel, sel);
                let t1 = self.nand(sel, args[1]);
                let t2 = self.nand(ns, args[2]);
                self.nand(t1, t2)
            }
            BitOp::Dff => unreachable!("Dff is expanded before this match"),
        };
        self.gate_signal.insert(gi, sig);
        Ok(sig)
    }

    fn nand(&mut self, a: Signal, b: Signal) -> Signal {
        if a == Signal::Const(false) || b == Signal::Const(false) {
            return Signal::Const(true);
        }
        if a == Signal::Const(true) {
            return self.invert(b);
        }
        if b == Signal::Const(true) {
            return self.invert(a);
        }
        if a == b {
            return self.invert(a);
        }
        let key = if a <= b { (a, b) } else { (b, a) };
        if let Some(gi) = self.cache.get(&key) {
            return Signal::Gate(*gi);
        }
        let gi = self.out.gates.len();
        self.out.gates.push(NandGate { a: key.0, b: key.1 });
        self.cache.insert(key, gi);
        Signal::Gate(gi)
    }

    fn invert(&mut self, a: Signal) -> Signal {
        match a {
            Signal::Const(v) => Signal::Const(!v),
            _ => {
                let key = (a, a);
                if let Some(gi) = self.cache.get(&key) {
                    return Signal::Gate(*gi);
                }
                let gi = self.out.gates.len();
                self.out.gates.push(NandGate { a, b: a });
                self.cache.insert(key, gi);
                Signal::Gate(gi)
            }
        }
    }

    /// 把 `Dff` 展开成主从两级门控 D 锁存器。
    ///
    /// 每级锁存器四个 NAND：
    ///
    /// ```text
    /// s = NAND(d, en)        // 低有效置位
    /// r = NAND(s, en)        // 低有效复位；en=1 时 r = d
    /// q = NAND(s, qb)
    /// qb = NAND(r, q)
    /// ```
    ///
    /// `en=1` 时 `(s, r) = (!d, d)`，锁存器跟随输入；`en=0` 时
    /// `s = r = 1`，交叉耦合环保持状态。主级用 `!clk`、从级用 `clk`，
    /// 上升沿把主级锁存的值送入从级。
    ///
    /// 内部门先分配、后填输入，因此 `q` 反馈到 `d`（例如 `q <= !q`）能
    /// 正确解析到本单元的最终输出，而不是占位值。
    fn materialize_dff(&mut self, gi: usize, gate: &BitGate) -> Result<Signal, BuildError> {
        if gate.args.len() != 2 {
            return Err(BuildError::BadArity {
                gate: gate.name.clone(),
                op: gate.op.as_str(),
                expected: 2,
                actual: gate.args.len(),
            });
        }

        // 先分配所有内部门，让交叉耦合与自反馈都能引用稳定的门编号。
        let nclk = self.alloc_gate();
        let s_m = self.alloc_gate();
        let r_m = self.alloc_gate();
        let q_m = self.alloc_gate();
        let qb_m = self.alloc_gate();
        let s_s = self.alloc_gate();
        let r_s = self.alloc_gate();
        let q_s = self.alloc_gate();
        let qb_s = self.alloc_gate();
        // 占位映射：自反馈在解析 d 之前先拿到从级状态。
        self.gate_signal.insert(gi, q_s);

        // 异步复位直接作用在两级锁存器的低有效 s/r 轨上：
        // 复位值为 0 时强制 `s=1, r=0`；为 1 时强制 `s=0, r=1`。
        // 这比只在输出端门控可靠：否则复位释放后会把锁存器里未清的旧值
        // 直接放出来（上电时交叉耦合环可能随机落在 1）。
        let reset_control = match gate.reset.as_ref() {
            Some(r) => {
                let raw = self.signal_of_bit(r.signal)?;
                let active = if r.active_low { self.invert(raw) } else { raw };
                let nactive = self.invert(active);
                let value = self.signal_of_bit(r.value)?;
                Some((active, nactive, value))
            }
            None => None,
        };

        let d = self.signal_of_bit(gate.args[0])?;
        let clk = self.signal_of_bit(gate.args[1])?;

        // 主级：clk 为低时透明；从级：clk 为高时透明。
        // 先填低有效 s/r 轨，再按需叠加复位门控；复位门控是额外门，
        // 不影响无复位设计的 9 门结构。
        self.set_gate(nclk, clk, clk);
        self.set_gate(s_m, d, nclk);
        self.set_gate(r_m, s_m, nclk);
        self.set_gate(s_s, q_m, clk);
        self.set_gate(r_s, s_s, clk);
        let (s_m_in, r_m_in) = self.reset_rails(s_m, r_m, reset_control);
        let (s_s_in, r_s_in) = self.reset_rails(s_s, r_s, reset_control);

        self.set_gate(q_m, s_m_in, qb_m);
        self.set_gate(qb_m, r_m_in, q_m);
        self.set_gate(q_s, s_s_in, qb_s);
        self.set_gate(qb_s, r_s_in, q_s);

        self.out.sequential = true;
        Ok(q_s)
    }

    fn alloc_gate(&mut self) -> Signal {
        let idx = self.out.gates.len();
        self.out.gates.push(NandGate {
            a: Signal::Const(false),
            b: Signal::Const(false),
        });
        Signal::Gate(idx)
    }

    fn set_gate(&mut self, sig: Signal, a: Signal, b: Signal) {
        if let Signal::Gate(idx) = sig {
            self.out.gates[idx] = NandGate { a, b };
        }
    }

    fn mux(&mut self, sel: Signal, a: Signal, b: Signal) -> Signal {
        let ns = self.nand(sel, sel);
        let t1 = self.nand(sel, a);
        let t2 = self.nand(ns, b);
        self.nand(t1, t2)
    }

    /// 把复位控制叠加到锁存器的低有效置位/复位轨上。
    ///
    /// 复位值为 0：`s = s OR active`，`r = r AND !active`。
    /// 复位值为 1：`s = s AND !active`，`r = r OR active`。
    fn reset_rails(
        &mut self,
        s: Signal,
        r: Signal,
        control: Option<(Signal, Signal, Signal)>,
    ) -> (Signal, Signal) {
        let (active, nactive, value) = match control {
            Some(control) => control,
            None => return (s, r),
        };
        match value {
            Signal::Const(false) => {
                let ns = self.invert(s);
                let s = self.nand(ns, nactive); // s OR active
                let t = self.nand(r, nactive);
                let r = self.invert(t); // r AND !active
                (s, r)
            }
            Signal::Const(true) => {
                let t = self.nand(s, nactive);
                let s = self.invert(t); // s AND !active
                let nr = self.invert(r);
                let r = self.nand(nr, nactive); // r OR active
                (s, r)
            }
            _ => {
                let nv = self.invert(value);
                let s = self.mux(active, nv, s);
                let r = self.mux(active, value, r);
                (s, r)
            }
        }
    }
}

/// 一个已经摆到板面上的 NAND 单元。
#[derive(Debug, Clone)]
struct PlacedGate {
    cell: CellInstance,
}

impl PlacedGate {
    /// 单元输出引出的末端格。
    ///
    /// 模板输出端口在单元东边缘。这里向东再固定引出两格：第一格是恢复满
    /// 功率的中继器，第二格是路由的**源**。预置的红石线会让其他网络无法在
    /// 它四邻铺线（同层相邻红石线会短路），因此这个出口永远不会被后来的
    /// 网络封死；中继器保证源格是 15 点满功率。
    fn source(&self) -> (u32, u32) {
        (self.cell.output.0 + 2, self.cell.output.1)
    }

    /// 从端口到引出末端的整段本网络格。
    fn lead(&self) -> [(u32, u32); 3] {
        [
            self.cell.output,
            (self.cell.output.0 + 1, self.cell.output.1),
            self.source(),
        ]
    }
}

/// 构建结果中的输入端口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltInput {
    pub name: String,
    pub bit: usize,
    /// 拉杆位置。
    pub lever: (u32, u32),
    /// 拉杆驱动的红石线格，也是这条输入网络的根。
    pub source: (u32, u32),
}

/// 构建结果中的输出端口。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltOutput {
    pub name: String,
    pub bit: usize,
    /// 红石灯位置。
    pub lamp: (u32, u32),
    pub signal: Signal,
}

/// 一块已经完成布线、可以直接导出的电路。
#[derive(Debug, Clone)]
pub struct Built {
    pub grid: PhysicalGrid,
    pub nand_cells: usize,
    pub inputs: Vec<BuiltInput>,
    pub outputs: Vec<BuiltOutput>,
}

impl Built {
    /// 红石灯所在的方块坐标（`y = 1`）。
    pub fn lamp_pos(&self, output: &BuiltOutput) -> BlockPos {
        BlockPos::new(output.lamp.0, 1, output.lamp.1)
    }

    /// 拉杆所在的方块坐标（`y = 1`）。
    pub fn lever_pos(&self, input: &BuiltInput) -> BlockPos {
        BlockPos::new(input.lever.0, 1, input.lever.1)
    }
}

#[derive(Debug, Clone, Copy)]
struct BuildConfig {
    pitch_x: u32,
    pitch_z: u32,
    long_first: bool,
    /// `true`：按门序号从左到右排；`false`：按逻辑层分列，同层门纵向堆叠。
    linear: bool,
    /// 线性布局每行放多少个门；0 表示不换行。时序网表用它把长板折成多行，
    /// 既缩短反馈线，也避免超过 MCHPRS 的 512 格 plot 宽度。
    per_row: u32,
}

/// 物理布线的布局策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LayoutStrategy {
    /// 依次尝试分层与线性布局，直到有一种布通（默认）。
    #[default]
    Auto,
    /// 只尝试按逻辑层分列的布局。
    Layered,
    /// 只尝试线性 / 折叠布局。
    Linear,
}

impl LayoutStrategy {
    pub const fn name(self) -> &'static str {
        match self {
            LayoutStrategy::Auto => "auto",
            LayoutStrategy::Layered => "layered",
            LayoutStrategy::Linear => "linear",
        }
    }

    /// 解析 Studio / CLI 传来的策略名；未知值回退到自动。
    pub fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "layered" | "layer" => LayoutStrategy::Layered,
            "linear" | "folded" => LayoutStrategy::Linear,
            _ => LayoutStrategy::Auto,
        }
    }
}

/// 一次布局尝试失败时留下的记录。
#[derive(Debug, Clone)]
pub struct BuildAttempt {
    pub pitch_x: u32,
    pub pitch_z: u32,
    pub linear: bool,
    pub per_row: u32,
    pub error: BuildError,
}

impl BuildAttempt {
    /// 给人看的布局描述，例如 `线性 · 每行 8 门 · 16×11`。
    pub fn layout_name(&self) -> String {
        let family = if self.linear { "线性" } else { "分层" };
        let wrap = if self.per_row == 0 {
            "不折行".to_string()
        } else {
            format!("每行 {} 门", self.per_row)
        };
        format!("{family} · {wrap} · 间距 {}×{}", self.pitch_x, self.pitch_z)
    }
}

/// 所有布局尝试都失败时的完整报告。
#[derive(Debug, Clone)]
pub struct BuildFailure {
    /// 最终（最后一次）失败原因。
    pub error: BuildError,
    /// 每种布局的失败记录；降级到 NAND 阶段就失败时为空。
    pub attempts: Vec<BuildAttempt>,
}

impl BuildFailure {
    fn from_error(error: BuildError) -> Self {
        BuildFailure {
            error,
            attempts: Vec::new(),
        }
    }
}

/// 从位级网表生成完整电路。失败时自动换更宽的布线通道重试。
///
/// 输出名为 `seg` 且正好 7 位的设计会自动使用七段显示夹具；其他设计
/// 仍是一列红石灯。需要强制选择时用 [`build_net_with_style`]。
pub fn build(design: &BitDesign) -> Result<Built, BuildError> {
    let net = lower_to_nand(design)?;
    build_net(&net)
}

/// 与 [`build`] 相同，但失败时返回每一次布局尝试的记录。
pub fn build_report(design: &BitDesign) -> Result<Built, BuildFailure> {
    build_report_with_strategy(design, LayoutStrategy::Auto)
}

/// 按指定布局策略构建，失败时返回每一次尝试的记录。
pub fn build_report_with_strategy(
    design: &BitDesign,
    strategy: LayoutStrategy,
) -> Result<Built, BuildFailure> {
    let net = lower_to_nand(design).map_err(BuildFailure::from_error)?;
    build_net_report_with_strategy(&net, detect_output_style(&net), strategy)
}

/// 自动选择输出夹具时，七段布局允许的最大 NAND 门数。
///
/// 七段面板会把输出网络拉到板子最右侧；对大译码器来说，额外的长线和
/// 更宽的 A* 搜索空间代价很高。小设计（包括纯接线的套件）自动使用七段，
/// 大设计保持原来的灯列，避免一次物理构建跑成“分钟级”。
const DISPLAY_AUTO_MAX_GATES: usize = 32;

/// 按网表输出自动选择输出夹具。
pub fn detect_output_style(net: &NandNetlist) -> OutputStyle {
    let seven_segment = net.outputs.len() == 7
        && net.gates.len() <= DISPLAY_AUTO_MAX_GATES
        && net
            .outputs
            .iter()
            .enumerate()
            .all(|(bit, out)| out.name == "seg" && out.bit == bit);
    if seven_segment {
        OutputStyle::SevenSegment
    } else {
        OutputStyle::Columns
    }
}

/// 直接从 NAND 网表生成完整电路。
///
/// 与 [`build`] 的区别是不再经过 DSL / 位级展开，便于单独测试 DFF 宏；
/// 时序网表只尝试线性布局，因为按逻辑层分列需要无环拓扑序。
pub fn build_net(net: &NandNetlist) -> Result<Built, BuildError> {
    build_net_with_style(net, detect_output_style(net))
}

/// 显式指定输出夹具的构建入口。
pub fn build_net_with_style(net: &NandNetlist, style: OutputStyle) -> Result<Built, BuildError> {
    build_net_report_with_strategy(net, style, LayoutStrategy::Auto)
        .map_err(|failure| failure.error)
}

/// 自动选择布局策略，失败时返回每一种布局的尝试记录。
pub fn build_net_report(net: &NandNetlist, style: OutputStyle) -> Result<Built, BuildFailure> {
    build_net_report_with_strategy(net, style, LayoutStrategy::Auto)
}

/// 按指定策略逐种尝试布局，并收集所有失败记录。
pub fn build_net_report_with_strategy(
    net: &NandNetlist,
    style: OutputStyle,
    strategy: LayoutStrategy,
) -> Result<Built, BuildFailure> {
    if style == OutputStyle::SevenSegment && net.outputs.len() != 7 {
        return Err(BuildFailure::from_error(
            BuildError::DisplayNeedsSevenOutputs {
                actual: net.outputs.len(),
            },
        ));
    }
    let mut attempts = Vec::new();
    for config in configs_for(net, strategy) {
        match build_with_config(net, config, style) {
            Ok(built) => return Ok(built),
            Err(error) => attempts.push(BuildAttempt {
                pitch_x: config.pitch_x,
                pitch_z: config.pitch_z,
                linear: config.linear,
                per_row: config.per_row,
                error,
            }),
        }
    }
    let error = attempts
        .last()
        .map(|attempt| attempt.error.clone())
        .unwrap_or(BuildError::TooLarge);
    Err(BuildFailure { error, attempts })
}

/// 组合逻辑先试分层再试线性；时序网表没有拓扑层，只能线性。
fn configs_for(net: &NandNetlist, strategy: LayoutStrategy) -> Vec<BuildConfig> {
    let combinational = [
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: false,
            linear: true,
            per_row: 0,
        },
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: true,
            linear: true,
            per_row: 0,
        },
        BuildConfig {
            pitch_x: 20,
            pitch_z: 13,
            long_first: false,
            linear: true,
            per_row: 0,
        },
        BuildConfig {
            pitch_x: 20,
            pitch_z: 13,
            long_first: true,
            linear: true,
            per_row: 0,
        },
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: false,
            linear: false,
            per_row: 12,
        },
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: true,
            linear: false,
            per_row: 12,
        },
        BuildConfig {
            pitch_x: 20,
            pitch_z: 13,
            long_first: false,
            linear: false,
            per_row: 8,
        },
        BuildConfig {
            pitch_x: 24,
            pitch_z: 15,
            long_first: true,
            linear: false,
            per_row: 0,
        },
        // 大组合设计也需要“折起来的线性布局”：门按顺序折行，布线余量比按层
        // 折叠更均匀，作为分层布局失败后的备选。
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: false,
            linear: true,
            per_row: 8,
        },
        BuildConfig {
            pitch_x: 20,
            pitch_z: 13,
            long_first: false,
            linear: true,
            per_row: 12,
        },
    ];
    // 时序网表没有拓扑层，只能线性排布；折叠成多行以缩短反馈线。
    let sequential = [
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: false,
            linear: true,
            per_row: 0,
        },
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: true,
            linear: true,
            per_row: 0,
        },
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: false,
            linear: true,
            per_row: 8,
        },
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: true,
            linear: true,
            per_row: 8,
        },
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: false,
            linear: true,
            per_row: 12,
        },
        BuildConfig {
            pitch_x: 16,
            pitch_z: 11,
            long_first: false,
            linear: true,
            per_row: 10,
        },
        BuildConfig {
            pitch_x: 20,
            pitch_z: 13,
            long_first: false,
            linear: true,
            per_row: 7,
        },
        BuildConfig {
            pitch_x: 20,
            pitch_z: 13,
            long_first: true,
            linear: true,
            per_row: 7,
        },
        BuildConfig {
            pitch_x: 24,
            pitch_z: 15,
            long_first: true,
            linear: true,
            per_row: 6,
        },
    ];
    let base: &[BuildConfig] = if net.sequential {
        &sequential
    } else {
        &combinational
    };
    let mut filtered: Vec<BuildConfig> = base
        .iter()
        .copied()
        .filter(|cfg| match strategy {
            LayoutStrategy::Auto => true,
            LayoutStrategy::Layered => !cfg.linear,
            LayoutStrategy::Linear => cfg.linear,
        })
        .collect();
    // 大组合设计如果先试“单行线性”，板宽会到上千格，A* 在巨大空板上浪费几分钟。
    // 门数超过阈值时先过滤掉过宽的配置，再让 auto 按估算板面从小到大排序；
    // 显式指定 layered / linear 时保持策划者原顺序，只做过宽过滤。
    if !net.sequential && net.gates.len() > LARGE_COMBINATIONAL_GATES {
        filtered.retain(|cfg| estimated_width(net, cfg) <= MAX_AUTO_WIDTH);
        if filtered.is_empty() {
            let mut all = base.to_vec();
            all.sort_by_key(|cfg| estimated_width(net, cfg));
            filtered.push(all[0]);
        }
        if strategy == LayoutStrategy::Auto {
            filtered.sort_by_key(|cfg| estimated_area(net, cfg));
        }
    }
    // 时序网表只有线性配置；显式要求分层时退回全部，避免空集合。
    if filtered.is_empty() {
        base.to_vec()
    } else {
        filtered
    }
}

/// 大组合设计的门槛：超过后 Auto 按估算板面排序，优先跑折叠布局。
const LARGE_COMBINATIONAL_GATES: usize = 48;

/// Auto 模式下超过这个估算宽度就不再尝试：A* 在几千格宽的空板上几乎不可能
/// 在合理时间内布通，先失败比先跑十分钟更诚实。
const MAX_AUTO_WIDTH: u64 = 512;

/// 粗估某种布局的板面面积，只用于排序，不需要和真实尺寸完全一致。
fn estimated_area(net: &NandNetlist, cfg: &BuildConfig) -> u64 {
    let (max_col, max_rows) = estimated_bounds(net, cfg);
    (max_col * u64::from(cfg.pitch_x) + 26) * (max_rows * u64::from(cfg.pitch_z) + 46)
}

fn estimated_width(net: &NandNetlist, cfg: &BuildConfig) -> u64 {
    let (max_col, _) = estimated_bounds(net, cfg);
    max_col * u64::from(cfg.pitch_x) + 26
}

fn estimated_bounds(net: &NandNetlist, cfg: &BuildConfig) -> (u64, u64) {
    let gates = net.gates.len().max(1) as u64;
    if cfg.linear {
        let per_row = if cfg.per_row == 0 {
            gates
        } else {
            u64::from(cfg.per_row.max(1))
        };
        let max_col = if gates >= per_row {
            per_row - 1
        } else {
            gates - 1
        };
        return (max_col, (gates - 1) / per_row);
    }
    let max_cols = if cfg.per_row == 0 {
        u32::MAX
    } else {
        cfg.per_row
    };
    let mut counts: HashMap<u32, u64> = HashMap::new();
    for &layer in &layers_of(net) {
        *counts
            .entry(layer.saturating_sub(1) % max_cols)
            .or_insert(0) += 1;
    }
    let max_col = counts.len().saturating_sub(1) as u64;
    let max_rows = counts
        .values()
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_sub(1);
    (max_col, max_rows)
}

fn build_with_config(
    net: &NandNetlist,
    cfg: BuildConfig,
    style: OutputStyle,
) -> Result<Built, BuildError> {
    const LEFT: u32 = 10;
    const TOP: u32 = 6;
    const RIGHT: u32 = 16;
    const BOTTOM: u32 = 40;
    const INPUT_PITCH: u32 = 3;
    const OUTPUT_PITCH: u32 = 3;

    let layers = layers_of(net);
    let (cols, rows, max_col, max_rows) = if cfg.linear {
        let per_row = if cfg.per_row == 0 {
            net.gates.len().max(1) as u32
        } else {
            cfg.per_row
        };
        let cols: Vec<u32> = (0..net.gates.len() as u32).map(|i| i % per_row).collect();
        let rows: Vec<u32> = (0..net.gates.len() as u32).map(|i| i / per_row).collect();
        let max_col = cols.iter().copied().max().unwrap_or(0);
        let max_rows = rows.iter().copied().max().unwrap_or(0);
        (cols, rows, max_col, max_rows)
    } else {
        // 按逻辑层分列；`per_row` 在这里表示最多折成多少列（0 = 不折）。
        // 大译码器按层展开会得到 70+ 列、上千格宽的板子，A* 在那种板面上
        // 几乎不可用。把列折回来、同列向下堆叠，可以显著缩小搜索空间。
        let max_cols = if cfg.per_row == 0 {
            u32::MAX
        } else {
            cfg.per_row
        };
        let mut col_rows: HashMap<u32, u32> = HashMap::new();
        let mut rows = Vec::with_capacity(net.gates.len());
        let mut cols = Vec::with_capacity(net.gates.len());
        for &layer in &layers {
            let col = layer.saturating_sub(1) % max_cols;
            let row = col_rows.entry(col).or_insert(0);
            rows.push(*row);
            *row += 1;
            cols.push(col);
        }
        let max_col = cols.iter().copied().max().unwrap_or(0);
        let max_rows = col_rows.values().copied().max().unwrap_or(0);
        (cols, rows, max_col, max_rows)
    };

    let input_bottom = 2 + net.inputs.len().saturating_sub(1) as u32 * INPUT_PITCH + 4;
    let output_bottom = if style == OutputStyle::Columns {
        2 + net.outputs.len().saturating_sub(1) as u32 * OUTPUT_PITCH + 4
    } else {
        0
    };

    let base_width = LEFT + max_col * cfg.pitch_x + CELL_WIDTH + RIGHT;
    let mut width = base_width;
    let mut depth = TOP + max_rows * cfg.pitch_z + CELL_DEPTH + BOTTOM;
    depth = depth.max(input_bottom).max(output_bottom);
    let panel_origin = if style == OutputStyle::SevenSegment {
        let origin = (base_width + SEGMENT_PANEL_GAP, TOP);
        width = origin.0 + SEGMENT_PANEL_WIDTH + 2;
        depth = depth.max(origin.1 + SEGMENT_PANEL_DEPTH + 4);
        Some(origin)
    } else {
        None
    };
    if width > 4096 || depth > 4096 {
        return Err(BuildError::TooLarge);
    }
    // 时序板没有拓扑层，线性布局一宽就很容易被 MCHPRS 的 plot 裁掉，
    // 反馈线也会拉得过长。超过 400 格直接交给 `per_row` 折叠配置。
    if net.sequential && width > 400 {
        return Err(BuildError::TooLarge);
    }

    let mut grid = PhysicalGrid::new();
    let dust = || PhysicalBlock::Dust {
        east: Shape::None,
        north: Shape::None,
        south: Shape::None,
        west: Shape::None,
    };
    let template = CellTemplate::nand();
    let mut gates = Vec::with_capacity(net.gates.len());
    for gi in 0..net.gates.len() {
        let origin = (LEFT + cols[gi] * cfg.pitch_x, TOP + rows[gi] * cfg.pitch_z);
        let cell = template.stamp(&mut grid, origin);
        // 输出引出线：端口 → 中继器 → 路由源。
        //
        // 模板输出端口紧贴单元内部的合并列，本身只有约 12 点功率；如果路由
        // 直接从端口出发，第一段超过 10 格就会衰减到 0，后续中继器即使插在
        // 12 格外也收不到信号（M3-c 调试时实际踩到过）。在引出线上加一级
        // 中继器，把每条网络的源恢复成满功率 15，长线和拐角都不再受单元
        // 内部功率余量影响。
        grid.set(
            BlockPos::new(cell.output.0 + 1, 1, cell.output.1),
            PhysicalBlock::Repeater {
                delay: 1,
                facing: super::Dir4::West,
                locked: false,
                powered: false,
            },
        );
        grid.set(BlockPos::new(cell.output.0 + 2, 1, cell.output.1), dust());
        gates.push(PlacedGate { cell });
    }

    // 所有输入端口先放接入格，保证端口西侧不会被别的网络占用。
    let mut blocked: HashSet<(u32, u32)> = HashSet::new();
    for gate in &gates {
        blocked.extend(gate.cell.blocked_cells());
        for (_, port) in &gate.cell.inputs {
            if port.1 > 0 {
                blocked.insert((port.0, port.1 - 1));
            }
            if port.1 + 1 < depth {
                blocked.insert((port.0, port.1 + 1));
            }
        }
    }
    for gate in &gates {
        for (_, port) in &gate.cell.inputs {
            grid.set(BlockPos::new(port.0 - 1, 1, port.1), dust());
        }
    }

    // 输入夹具：每根输入线一个拉杆 + 一格源红石线。
    let mut inputs = Vec::with_capacity(net.inputs.len());
    for (i, bit) in net.inputs.iter().enumerate() {
        let z = 2 + i as u32 * INPUT_PITCH;
        let lever = (1, z);
        let source = (2, z);
        grid.set(
            BlockPos::new(lever.0, 1, lever.1),
            PhysicalBlock::Lever { powered: false },
        );
        grid.set(BlockPos::new(source.0, 1, source.1), dust());
        // 拉杆会和四邻的红石线直接相连。源格属于本输入网络，其他三面必须
        // 禁止别的网络落脚，否则一条沿板边的线会把相邻拉杆短接。
        block_around(&mut blocked, lever.0, lever.1, width, depth);
        inputs.push(BuiltInput {
            name: bit.name.clone(),
            bit: bit.bit,
            lever,
            source,
        });
    }

    // 输出夹具的几何：
    // * `Columns`：右侧一列灯，灯西侧是馈线，再西侧是布线终点；
    // * `SevenSegment`：7 盏灯按 a..g 摆成数码管，每盏灯的馈线都从西侧
    //   接入，同样预留「馈线 + 终点」两格，保证灯前最后一段是直通线。
    #[derive(Clone, Copy)]
    struct OutputFixture {
        lamp: (u32, u32),
        feed: (u32, u32),
        goal: (u32, u32),
    }
    let fixtures: Vec<OutputFixture> = (0..net.outputs.len())
        .map(|i| match style {
            OutputStyle::Columns => {
                let z = 2 + i as u32 * OUTPUT_PITCH;
                OutputFixture {
                    lamp: (width - 2, z),
                    feed: (width - 3, z),
                    goal: (width - 4, z),
                }
            }
            OutputStyle::SevenSegment => {
                let (ox, oz) = panel_origin.expect("seven-segment panel origin");
                let (lx, lz) = SEGMENT_LAMPS[i];
                let lamp = (ox + lx, oz + lz);
                OutputFixture {
                    lamp,
                    feed: (lamp.0 - 1, lamp.1),
                    goal: (lamp.0 - 2, lamp.1),
                }
            }
        })
        .collect();

    let mut outputs = Vec::with_capacity(net.outputs.len());
    for (i, out) in net.outputs.iter().enumerate() {
        let OutputFixture { lamp, feed, goal } = fixtures[i];
        grid.set(
            BlockPos::new(lamp.0, 1, lamp.1),
            PhysicalBlock::RedstoneLamp { lit: false },
        );
        grid.set(BlockPos::new(feed.0, 1, feed.1), dust());
        // 灯会被四邻红石线点亮；除本输出网络的馈线格外，禁止别的网络靠近。
        block_around(&mut blocked, lamp.0, lamp.1, width, depth);
        if style == OutputStyle::SevenSegment {
            // 馈线必须是纯西—东直通。只靠 `blocked` 会把上下两格在所有高度
            // 都封死，七段面板太密时容易布不通。改成在馈线北/南放石头：
            // 逻辑平面和一层桥都进不来，但二层桥仍可从石头上方跨过；馈线
            // 头顶没有红石线，形状不会被改成 Up。
            for dz in [-1i64, 1] {
                let z = feed.1 as i64 + dz;
                if z >= 0 && (z as u32) < depth {
                    let guard = BlockPos::new(feed.0, 1, z as u32);
                    if grid.get(guard).is_none() {
                        grid.set(guard, PhysicalBlock::Stone);
                    }
                }
            }
        }
        if out.signal == Signal::Const(true) {
            grid.set(
                BlockPos::new(goal.0, 1, goal.1),
                PhysicalBlock::RedstoneBlock,
            );
            block_around(&mut blocked, goal.0, goal.1, width, depth);
        }
        outputs.push(BuiltOutput {
            name: out.name.clone(),
            bit: out.bit,
            lamp,
            signal: out.signal,
        });
    }

    // 收集每条网络（按驱动信号）的汇点。
    struct Sink {
        goal: (u32, u32),
        own: Vec<(u32, u32)>,
    }
    let mut nets: HashMap<Signal, Vec<Sink>> = HashMap::new();
    for (gi, gate) in gates.iter().enumerate() {
        let nand = net.gates[gi];
        let sigs = [nand.a, nand.b];
        for (index, (_, port)) in gate.cell.inputs.iter().enumerate() {
            let goal = (port.0 - 1, port.1);
            nets.entry(sigs[index]).or_default().push(Sink {
                goal,
                own: vec![*port, goal],
            });
        }
    }
    for (i, out) in net.outputs.iter().enumerate() {
        if out.signal == Signal::Const(false) || out.signal == Signal::Const(true) {
            continue;
        }
        let OutputFixture { feed, goal, .. } = fixtures[i];
        // 灯前那一格必须是「直通」红石线。MCHPRS（以及部分版本的原版判定）
        // 里，纯水平拐角（南北 + 东）不会点亮正东的红石灯，而直通或「上台阶 + 东」
        // 会。因此把馈线前一格作为布线终点，并预置馈线，保证它是直的。
        nets.entry(out.signal).or_default().push(Sink {
            goal,
            own: vec![feed, goal],
        });
    }

    // 固定网络顺序：`HashMap` 的迭代顺序随进程随机，会让同一设计每次生成
    // 不同的（虽然都正确的）布线与方块数。按信号排序保证可复现。
    let mut nets: Vec<(Signal, Vec<Sink>)> = nets.into_iter().collect();
    nets.sort_by_key(|(sig, _)| *sig);

    // 每条网络：驱动源 + 全部汇点（汇点各自已占的端口格）。
    struct NetRoute {
        sig: Signal,
        source: (u32, u32),
        own: Vec<(u32, u32)>,
        goals: Vec<(u32, u32)>,
        span: u32,
    }
    let mut routes: Vec<NetRoute> = Vec::with_capacity(nets.len());
    for (sig, sinks) in nets {
        let source = source_of(&gates, &inputs, sig);
        let mut own = HashSet::new();
        own.insert(source);
        if let Signal::Gate(gate) = sig {
            if let Some(placed) = gates.get(gate) {
                own.extend(placed.lead());
            }
        }
        for sink in &sinks {
            own.extend(sink.own.iter().copied());
        }
        let goals: Vec<(u32, u32)> = sinks
            .iter()
            .map(|s| s.goal)
            .filter(|goal| *goal != source)
            .collect();
        if goals.is_empty() {
            continue;
        }
        let span = goals
            .iter()
            .map(|goal| manhattan(source, *goal))
            .max()
            .unwrap_or(0);
        routes.push(NetRoute {
            sig,
            source,
            own: own.into_iter().collect(),
            goals,
            span,
        });
    }

    // A* 是贪心的：先布的长线容易把后来者围死，占用顺序与走线行对结果影响
    // 很大。这里在「只含单元与夹具」的底板上反复尝试不同的网络顺序和行代价，
    // 直到整块板布通。底板每次克隆，失败的一轮不会留下任何线。
    let base = grid.clone();
    let band_lo = TOP;
    let band_hi = TOP + CELL_DEPTH;
    let spans: Vec<u32> = routes.iter().map(|r| r.span).collect();
    let source_x: Vec<u32> = routes.iter().map(|r| r.source.0).collect();
    let sink_count: Vec<usize> = routes.iter().map(|r| r.goals.len()).collect();
    let mut last = None;
    let debug_build = std::env::var_os("RF_DEBUG_BUILD").is_some();
    if debug_build {
        eprintln!(
            "config linear={} per_row={} pitch={}x{} -> {}x{}",
            cfg.linear, cfg.per_row, cfg.pitch_x, cfg.pitch_z, width, depth
        );
    }
    let attempts = ROUTE_ATTEMPTS;
    // 失败网络优先：某一轮被堵死的网络，下一轮先布它，避免随机洗牌
    // 永远轮不到关键网络（大设计里这类“受害者”会一直变）。
    let mut failed_nets: Vec<usize> = Vec::new();

    for attempt in 0..attempts {
        let mut trial = base.clone();
        let mut order = route_order(
            routes.len(),
            if cfg.long_first { attempt + 1 } else { attempt },
            &spans,
            &source_x,
            &sink_count,
        );
        if !failed_nets.is_empty() {
            let front: Vec<usize> = failed_nets
                .iter()
                .rev()
                .copied()
                .filter(|ri| order.contains(ri))
                .collect();
            order.retain(|ri| !front.contains(ri));
            let mut reordered = front;
            reordered.extend(order);
            order = reordered;
        }
        let penalty = route_penalty(attempt, band_lo, band_hi, depth);
        let mut failure = None;
        let debug = std::env::var_os("RF_DUMP_ROUTES").is_some();
        if debug {
            eprintln!("--- attempt {attempt} ---");
        }
        for &ri in &order {
            let route = &routes[ri];
            let own: HashSet<(u32, u32)> = route.own.iter().copied().collect();
            let owned: HashSet<(u32, u32, u8)> = own.iter().map(|&(x, z)| (x, z, 0)).collect();
            let opts = RouteOptions {
                width,
                depth,
                own: &own,
                owned: &owned,
                blocked: &blocked,
                row_penalty: &penalty,
                // 第 0 轮不加扰动，保持小设计的既有结果；之后每轮换一种
                // 等长路径偏好，给死锁留出回旋余地。
                jitter: attempt as u32,
            };
            match route_tree_checked(&mut trial, &opts, route.source, &route.goals) {
                Ok(paths) => {
                    if debug {
                        eprintln!(
                            "net {:?} src {:?} goals {:?}",
                            route.sig, route.source, route.goals
                        );
                        let mut own_sorted: Vec<_> = route.own.clone();
                        own_sorted.sort_unstable();
                        eprintln!("  own {:?}", own_sorted);
                        for path in &paths {
                            let text: Vec<String> = path
                                .iter()
                                .map(|n| format!("({},{},L{})", n.x, n.z, n.level))
                                .collect();
                            eprintln!("  {}", text.join(" "));
                        }
                    }
                    insert_tree_repeaters(&mut trial, &paths);
                }
                Err(goal) => {
                    last = Some(BuildError::RouteFailed {
                        from: route.source,
                        to: goal,
                        net: format!("{:?}", route.sig),
                    });
                    failure = last.clone();
                    if !failed_nets.contains(&ri) {
                        failed_nets.push(ri);
                    }
                    if debug_build {
                        eprintln!(
                            "  attempt {attempt} failed at net {:?} src {:?} goals {:?} (goal {:?})",
                            route.sig, route.source, route.goals, goal
                        );
                    }
                    break;
                }
            }
        }
        if failure.is_none() {
            if debug_build {
                eprintln!("  attempt {attempt} routed {} nets", routes.len());
            }
            let mut grid = trial;
            grid.support_floor();
            grid.refresh_dust_shapes();
            return Ok(Built {
                nand_cells: gates.len(),
                grid,
                inputs,
                outputs,
            });
        }
    }

    Err(last.unwrap_or(BuildError::TooLarge))
}

/// 布线尝试次数：顺序 + 行代价的组合。
const ROUTE_ATTEMPTS: usize = 24;

/// 第 `attempt` 轮的布线顺序。
///
/// 前几轮用确定的启发式（短线优先、长线优先、从左/从右），之后用固定种子的
/// 洗牌枚举更多排列，保证结果可复现。
fn route_order(
    count: usize,
    attempt: usize,
    spans: &[u32],
    source_x: &[u32],
    sink_count: &[usize],
) -> Vec<usize> {
    let mut order: Vec<usize> = (0..count).collect();
    match attempt {
        0 => order.sort_by_key(|&i| (spans[i], i)),
        1 => order.sort_by_key(|&i| (u32::MAX - spans[i], i)),
        2 => order.sort_by_key(|&i| (source_x[i], i)),
        3 => order.sort_by_key(|&i| (u32::MAX - source_x[i], i)),
        4 => order.sort_by_key(|&i| (sink_count[i], spans[i], i)),
        5 => order.sort_by_key(|&i| (usize::MAX - sink_count[i], spans[i], i)),
        _ => {
            let mut state =
                0x9E37_79B9_7F4A_7C15u64 ^ (attempt as u64).wrapping_mul(0x2545_F491_4F6C_DD1D);
            let mut next = || {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                state
            };
            for i in (1..count).rev() {
                let j = (next() % (i as u64 + 1)) as usize;
                order.swap(i, j);
            }
        }
    }
    order
}

/// 第 `attempt` 轮的「行代价」：把长线推离单元行，减少互相围堵。
fn route_penalty(attempt: usize, band_lo: u32, band_hi: u32, depth: u32) -> Vec<(u32, u32, u32)> {
    match attempt % 6 {
        0 => Vec::new(),
        1 => vec![(band_lo, band_hi, 6)],
        2 => vec![(band_lo.saturating_sub(1), band_hi + 1, 10)],
        3 => vec![(0, band_lo.saturating_sub(1), 2)],
        4 => vec![(band_hi + 1, depth.saturating_sub(1), 2)],
        _ => vec![
            (band_lo, band_hi, 3),
            (band_hi + 1, depth.saturating_sub(1), 1),
        ],
    }
}

fn layers_of(net: &NandNetlist) -> Vec<u32> {
    let mut layers = Vec::with_capacity(net.gates.len());
    for gate in &net.gates {
        let a = layer_of_signal(gate.a, &layers);
        let b = layer_of_signal(gate.b, &layers);
        layers.push(a.max(b) + 1);
    }
    layers
}

fn layer_of_signal(sig: Signal, layers: &[u32]) -> u32 {
    match sig {
        Signal::Input(_) | Signal::Const(_) => 0,
        Signal::Gate(g) => layers.get(g).copied().unwrap_or(0),
    }
}

/// 找到某个信号驱动的已放置 NAND 单元的输出端口。
/// 禁止布线踩到夹具（拉杆/灯/红石块）的四邻。
///
/// 这些方块不像红石线那样参与 `is_free` 的「相邻红石线」检查，但它们在
/// 原版里同样会和四邻红石线直接相连：拉杆会驱动相邻线，灯会被相邻线点亮，
/// 红石块会驱动相邻线。夹具自身的接入格（输入源、输出终点）在网络的
/// `own` 集合里，仍可被本网络使用。
fn block_around(blocked: &mut HashSet<(u32, u32)>, x: u32, z: u32, width: u32, depth: u32) {
    if x > 0 {
        blocked.insert((x - 1, z));
    }
    if x + 1 < width {
        blocked.insert((x + 1, z));
    }
    if z > 0 {
        blocked.insert((x, z - 1));
    }
    if z + 1 < depth {
        blocked.insert((x, z + 1));
    }
}

fn source_of(gates: &[PlacedGate], inputs: &[BuiltInput], sig: Signal) -> (u32, u32) {
    match sig {
        Signal::Input(i) => inputs.get(i).map(|input| input.source).unwrap_or((2, 2)),
        Signal::Gate(g) => gates.get(g).map(PlacedGate::source).unwrap_or((2, 2)),
        Signal::Const(_) => (2, 2),
    }
}

fn manhattan(a: (u32, u32), b: (u32, u32)) -> u32 {
    a.0.abs_diff(b.0) + a.1.abs_diff(b.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitblast::blast;

    fn design_of(src: &str) -> BitDesign {
        let (_, net, mut bag) = crate::compile_source(src, None);
        assert!(!bag.has_errors(), "{:?}", bag.items);
        let design = blast(&net, &mut bag);
        assert!(!bag.has_errors(), "{:?}", bag.items);
        design
    }

    #[test]
    fn xor_lowers_to_four_nand_gates() {
        let design = design_of("module m(input a, input b, output y) { assign y = a ^ b; }");
        let net = lower_to_nand(&design).expect("lower");
        assert_eq!(net.gates.len(), 4);
        for a in [false, true] {
            for b in [false, true] {
                let out = net.eval(&[a, b]);
                assert_eq!(out, vec![a ^ b], "a={a} b={b}");
            }
        }
    }

    #[test]
    fn logic_is_preserved_with_mixed_gates() {
        let src = "module m(input [1:0] a, input [1:0] b, input s, output [2:0] y) {
            assign y = s ? (a + b) : (a & b);
        }";
        let design = design_of(src);
        let net = lower_to_nand(&design).expect("lower");
        assert!(net.gates.len() > 4);
        for value_a in 0..4u32 {
            for value_b in 0..4u32 {
                for s in [false, true] {
                    let inputs = [
                        value_a & 1 == 1,
                        value_a & 2 == 2,
                        value_b & 1 == 1,
                        value_b & 2 == 2,
                        s,
                    ];
                    let got = net.eval(&inputs);
                    let got = got
                        .iter()
                        .enumerate()
                        .fold(0u32, |acc, (i, bit)| acc | (u32::from(*bit) << i));
                    let want = if s {
                        (value_a + value_b) & 7
                    } else {
                        value_a & value_b
                    };
                    assert_eq!(got, want, "a={value_a} b={value_b} s={s}");
                }
            }
        }
    }

    #[test]
    fn constants_fold_away() {
        let design =
            design_of("module m(input a, output [1:0] y) { assign y = {1'b1, a & 1'b0}; }");
        let net = lower_to_nand(&design).expect("lower");
        assert_eq!(net.gates.len(), 0, "gates: {:?}", net.gates);
        assert_eq!(net.eval(&[false]), vec![false, true]);
        assert_eq!(net.eval(&[true]), vec![false, true]);
    }

    #[test]
    fn dff_lowers_to_feedback_network() {
        let design = design_of(
            "module m(input clk, input d, output q) { reg r; always @(posedge clk) { r <= d; } assign q = r; }",
        );
        let net = lower_to_nand(&design).expect("lower");
        assert!(net.sequential);
        // 主从两级，每级 4 个 NAND，再加时钟反相。
        assert_eq!(net.gates.len(), 9);
        let has_feedback = net.gates.iter().enumerate().any(|(i, g)| {
            matches!(g.a, Signal::Gate(j) if j > i) || matches!(g.b, Signal::Gate(j) if j > i)
        });
        assert!(
            has_feedback,
            "latch must reference a later gate: {:?}",
            net.gates
        );

        let built = build_net(&net).expect("build");
        assert_eq!(built.inputs.len(), 2);
        assert_eq!(built.outputs.len(), 1);
        assert_eq!(built.grid.verify(), Vec::new());
    }

    #[test]
    fn dff_reset_adds_gating_but_stays_buildable() {
        let design = design_of(
            "module m(input clk, input d, input rst_n, output q) {
                reg r;
                always @(posedge clk or negedge rst_n) { if (!rst_n) r <= 1'b0; else r <= d; }
                assign q = r;
            }",
        );
        let net = lower_to_nand(&design).expect("lower");
        assert!(net.sequential);
        assert!(net.gates.len() > 9, "reset gating should add gates");
        let built = build_net(&net).expect("build");
        assert_eq!(built.grid.verify(), Vec::new());
    }

    #[test]
    fn full_adder_builds_and_verifies() {
        let src = "module m(
            input a, input b, input cin,
            output sum, output cout
        ) {
            wire [1:0] t = {1'b0, a} + {1'b0, b} + cin;
            assign sum = t[0];
            assign cout = t[1];
        }";
        let design = design_of(src);
        let net = lower_to_nand(&design).expect("lower");
        for value in 0..8u32 {
            let inputs = [value & 1 == 1, value & 2 == 2, value & 4 == 4];
            let got = net.eval(&inputs);
            let sum = u32::from(got[0]);
            let cout = u32::from(got[1]);
            let a = u32::from(inputs[0]);
            let b = u32::from(inputs[1]);
            let cin = u32::from(inputs[2]);
            assert_eq!(sum, (a + b + cin) & 1, "sum for {value}");
            assert_eq!(cout, (a + b + cin) >> 1, "cout for {value}");
        }

        let built = build(&design).expect("build");
        assert_eq!(built.inputs.len(), 3);
        assert_eq!(built.outputs.len(), 2);
        assert!(built.nand_cells >= 9);
        assert_eq!(built.grid.verify(), Vec::new());
    }

    #[test]
    fn output_feeds_enter_the_lamp_straight_from_the_west() {
        // MCHPRS 不会用「南北 + 东」这种水平拐角的红石线点亮正东的灯，只有
        // 直通（或上台阶 + 东）才行。输出夹具必须保证灯前一格西侧有连线，
        // 否则真值表在灯这一步就会错。用全加器覆盖两个输出。
        let src = "module m(
            input a, input b, input cin,
            output sum, output cout
        ) {
            wire [1:0] t = {1'b0, a} + {1'b0, b} + cin;
            assign sum = t[0];
            assign cout = t[1];
        }";
        let design = design_of(src);
        let built = build(&design).expect("build");
        for out in &built.outputs {
            let lamp = BlockPos::new(out.lamp.0, 1, out.lamp.1);
            assert!(
                matches!(
                    built.grid.get(lamp),
                    Some(PhysicalBlock::RedstoneLamp { .. })
                ),
                "missing lamp for {out:?}"
            );
            let feed = BlockPos::new(out.lamp.0 - 1, 1, out.lamp.1);
            match built.grid.get(feed) {
                Some(PhysicalBlock::Dust { east, west, .. }) => {
                    assert_eq!(*east, Shape::Side, "feed must point at the lamp: {out:?}");
                    assert_ne!(
                        *west,
                        Shape::None,
                        "feed must not be a bare corner: {out:?}"
                    );
                }
                other => panic!("expected dust west of {out:?}, got {other:?}"),
            }
        }
    }

    #[test]
    fn seven_segment_output_uses_the_digit_layout() {
        // 直接驱动 7 位输出，避免在单元测试里构建完整译码器（那属于物理
        // 端到端验收，成本高）；这里只检查夹具几何和馈线形状。
        let src = "module m(input [6:0] value, output [6:0] seg) { assign seg = value; }";
        let design = design_of(src);
        let net = lower_to_nand(&design).expect("lower");
        assert_eq!(net.outputs.len(), 7);
        assert_eq!(detect_output_style(&net), OutputStyle::SevenSegment);

        let built = build(&design).expect("build seven-segment display");
        assert_eq!(built.outputs.len(), 7);
        assert_eq!(built.grid.verify(), Vec::new());
        assert_eq!(built.inputs.len(), 7);

        let base_lamp = built.outputs[0].lamp;
        let base_local = SEGMENT_LAMPS[0];
        for (i, out) in built.outputs.iter().enumerate() {
            let expected = (
                base_lamp.0 + SEGMENT_LAMPS[i].0 - base_local.0,
                base_lamp.1 + SEGMENT_LAMPS[i].1 - base_local.1,
            );
            assert_eq!(
                out.lamp, expected,
                "segment {i} should sit at its a..g position"
            );
            let lamp = BlockPos::new(out.lamp.0, 1, out.lamp.1);
            assert!(
                matches!(
                    built.grid.get(lamp),
                    Some(PhysicalBlock::RedstoneLamp { .. })
                ),
                "missing lamp for segment {i}"
            );
            let feed = BlockPos::new(out.lamp.0 - 1, 1, out.lamp.1);
            match built.grid.get(feed) {
                Some(PhysicalBlock::Dust { east, west, .. }) => {
                    assert_eq!(*east, Shape::Side, "segment {i} feed must face east");
                    assert_eq!(*west, Shape::Side, "segment {i} feed must be straight");
                }
                other => panic!("expected dust west of segment {i}, got {other:?}"),
            }
        }
    }

    #[test]
    fn seven_segment_style_rejects_a_non_seven_bit_output() {
        let design = design_of("module m(input a, output [3:0] y) { assign y = {a, a, a, a}; }");
        let net = lower_to_nand(&design).expect("lower");
        assert!(matches!(
            build_net_with_style(&net, OutputStyle::SevenSegment),
            Err(BuildError::DisplayNeedsSevenOutputs { actual: 4 })
        ));
    }

    #[test]
    fn layout_strategy_filters_the_config_list() {
        let design = design_of("module m(input a, input b, output y) { assign y = a & b; }");
        let net = lower_to_nand(&design).expect("lower");

        let auto = configs_for(&net, LayoutStrategy::Auto);
        assert!(auto.iter().any(|cfg| !cfg.linear));
        assert!(auto.iter().any(|cfg| cfg.linear));

        let layered = configs_for(&net, LayoutStrategy::Layered);
        assert!(!layered.is_empty());
        assert!(layered.iter().all(|cfg| !cfg.linear));

        let linear = configs_for(&net, LayoutStrategy::Linear);
        assert!(!linear.is_empty());
        assert!(linear.iter().all(|cfg| cfg.linear));

        assert_eq!(LayoutStrategy::parse("LAYERED"), LayoutStrategy::Layered);
        assert_eq!(LayoutStrategy::parse("folded"), LayoutStrategy::Linear);
        assert_eq!(LayoutStrategy::parse("anything"), LayoutStrategy::Auto);
    }

    #[test]
    fn large_combinational_design_starts_with_folded_layout() {
        let design = design_of(
            "module m(input [31:0] a, input [31:0] b, output [31:0] y) { assign y = a + b; }",
        );
        let net = lower_to_nand(&design).expect("lower");
        assert!(net.gates.len() > LARGE_COMBINATIONAL_GATES);

        let auto = configs_for(&net, LayoutStrategy::Auto);
        assert!(auto[0].per_row != 0, "大组合设计的 auto 应先试折叠布局");
        assert!(
            auto.iter()
                .all(|cfg| estimated_width(&net, cfg) <= MAX_AUTO_WIDTH),
            "过宽的配置应该被过滤"
        );
        assert!(
            auto.iter().all(|cfg| cfg.per_row != 0),
            "单行布局应被宽度过滤掉"
        );
        assert!(
            auto.windows(2)
                .all(|pair| estimated_area(&net, &pair[0]) <= estimated_area(&net, &pair[1])),
            "auto 应按估算板面从小到大尝试"
        );
    }

    #[test]
    fn build_report_carries_a_structured_failure() {
        let design = design_of("module m(input a, output [3:0] y) { assign y = {a, a, a, a}; }");
        let net = lower_to_nand(&design).expect("lower");
        let failure =
            build_net_report_with_strategy(&net, OutputStyle::SevenSegment, LayoutStrategy::Auto)
                .expect_err("four outputs cannot use the seven-segment fixture");
        assert!(failure.attempts.is_empty());
        assert_eq!(failure.error.kind(), "display_needs_seven_outputs");
    }

    #[test]
    fn attempt_layout_name_is_readable() {
        let attempt = BuildAttempt {
            pitch_x: 16,
            pitch_z: 11,
            linear: true,
            per_row: 8,
            error: BuildError::TooLarge,
        };
        assert_eq!(attempt.layout_name(), "线性 · 每行 8 门 · 间距 16×11");
    }
}
