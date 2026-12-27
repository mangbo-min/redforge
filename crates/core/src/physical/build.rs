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

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;

use crate::bitblast::{BitDesign, BitDriver, BitGate, BitOp};

use super::cells::{CellInstance, CellTemplate};
use super::route::{
    insert_tree_repeaters, insert_tree_repeaters_acyclic, place_route, route_state_decode,
    route_state_index, route_tree_checked, RouteNode, RouteOptions, SoftCosts, MAX_LEVEL,
};
use super::{BlockPos, Dir4, PhysicalBlock, PhysicalGrid, Shape};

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
    /// 路由器认为布通了，但按真实红石语义复核时网络断开或与别的网络短接。
    NetNotConnected {
        net: String,
        goal: (u32, u32),
        shorted_with: Option<String>,
    },
    /// 网络都连通，但板子结构自检失败（悬空支撑、形状错误、红石线贴住强充能方块）。
    PhysicalVerifyFailed { first: String, count: usize },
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
            BuildError::NetNotConnected { .. } => "net_not_connected",
            BuildError::PhysicalVerifyFailed { .. } => "physical_verify_failed",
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
            BuildError::NetNotConnected {
                net,
                goal,
                shorted_with,
            } => match shorted_with {
                Some(other) => write!(
                    f,
                    "网络 `{net}` 在真实红石复核中与 `{other}` 短接（汇点 {goal:?}）"
                ),
                None => write!(
                    f,
                    "网络 `{net}` 布通后真实红石复核未到达汇点 {goal:?}（换层被支撑石压断）"
                ),
            },
            BuildError::PhysicalVerifyFailed { first, count } => write!(
                f,
                "板子结构自检失败（{count} 项，首项 {first}）；这不是连通性问题，通常意味着布线贴住了会强充能的方块"
            ),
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
            BitOp::Not | BitOp::Buf => 1,
            BitOp::And | BitOp::Or | BitOp::Xor | BitOp::Nand | BitOp::Nor => 2,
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
            BitOp::Buf => args[0],
            BitOp::Nand => self.nand(args[0], args[1]),
            BitOp::Nor => {
                let na = self.nand(args[0], args[0]);
                let nb = self.nand(args[1], args[1]);
                let or = self.nand(na, nb);
                self.nand(or, or)
            }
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

/// 一条待布线网络：驱动源、已占端口格与全部汇点。
struct NetRoute {
    sig: Signal,
    source: (u32, u32),
    own: Vec<(u32, u32)>,
    goals: Vec<(u32, u32)>,
    span: u32,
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
        Self::parse_checked(value).unwrap_or(LayoutStrategy::Auto)
    }

    /// 严格解析策略名；未知值返回 `None`（用于 `@redstone(layout=...)` 校验）。
    /// Strict parser returning `None` for unknown values.
    pub fn parse_checked(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(LayoutStrategy::Auto),
            "layered" | "layer" => Some(LayoutStrategy::Layered),
            "linear" | "folded" => Some(LayoutStrategy::Linear),
            _ => None,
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
    build_report_with_options(design, strategy, None)
}

/// 按显式布局策略与可选输出夹具覆盖构建（`@redstone(output=...)` / 命令行参数）。
/// `output_override = None` 时按网表自动选择夹具。
/// Build with an explicit layout strategy and optional output-fixture override.
pub fn build_report_with_options(
    design: &BitDesign,
    strategy: LayoutStrategy,
    output_override: Option<OutputStyle>,
) -> Result<Built, BuildFailure> {
    let net = lower_to_nand(design).map_err(BuildFailure::from_error)?;
    let style = output_override.unwrap_or_else(|| detect_output_style(&net));
    build_net_report_with_strategy(&net, style, strategy)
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
        // 宽行距分层布局：端口和门之间留出更多空位，是 4/8 位加法器这类
        // “中等规模、端口密集”设计的可靠配置。显式要求分层时优先尝试。
        BuildConfig {
            pitch_x: 24,
            pitch_z: 15,
            long_first: false,
            linear: false,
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
    // Auto 模式先过滤掉过宽的配置，再按估算板面从小到大排序；显式指定
    // layered / linear 时尊重用户选择，不再偷偷过滤掉宽板。
    if !net.sequential
        && net.gates.len() > LARGE_COMBINATIONAL_GATES
        && strategy == LayoutStrategy::Auto
    {
        filtered.retain(|cfg| estimated_width(net, cfg) <= MAX_AUTO_WIDTH);
        if filtered.is_empty() {
            let mut all = base.to_vec();
            all.sort_by_key(|cfg| estimated_width(net, cfg));
            filtered.push(all[0]);
        }
        // 端口密集的大设计（加法器、译码器）实测在宽行距分层布局下更容易
        // 布通；先用分层配置，再按估算板面尝试折叠线性配置。
        filtered.sort_by_key(|cfg| (cfg.linear, estimated_area(net, cfg)));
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

/// 协商式布线兜底只尝试估算面积不超过该值的紧凑配置。
const NEGOTIATE_MAX_AREA: u64 = 80_000;

/// Auto 模式下超过这个估算宽度就不再尝试：A* 在几千格宽的空板上几乎不可能
/// 在合理时间内布通。1024 仍能容纳 8 位加法器的宽行距分层布局（约 600 格宽），
/// 同时挡掉 32 位加法器那种两三千格宽的单行板。
const MAX_AUTO_WIDTH: u64 = 1024;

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

/// 某个状态是否与“其他网络”的占用冲突（与 [`SoftCosts::penalty`] 同口径）。
pub(crate) fn state_conflicts_with_other(
    width: u32,
    depth: u32,
    x: u32,
    z: u32,
    level: u8,
    mut other: impl FnMut(u32, u32, u8) -> bool,
) -> bool {
    if other(x, z, level) {
        return true;
    }
    if level > 0 && other(x, z, level - 1) {
        return true;
    }
    if level < MAX_LEVEL && other(x, z, level + 1) {
        return true;
    }
    let neighbors = [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)];
    for (dx, dz) in neighbors {
        let nx = x as i64 + dx as i64;
        let nz = z as i64 + dz as i64;
        if nx < 0 || nz < 0 || nx >= width as i64 || nz >= depth as i64 {
            continue;
        }
        let (nx, nz) = (nx as u32, nz as u32);
        if other(nx, nz, level) {
            return true;
        }
        if level < MAX_LEVEL && other(nx, nz, level + 1) {
            return true;
        }
        if level > 0 && other(nx, nz, level - 1) {
            return true;
        }
    }
    if level == MAX_LEVEL && other(x, z, 0) {
        for (dx, dz) in neighbors {
            let nx = x as i64 + dx as i64;
            let nz = z as i64 + dz as i64;
            if nx < 0 || nz < 0 || nx >= width as i64 || nz >= depth as i64 {
                continue;
            }
            if other(nx as u32, nz as u32, 1) {
                return true;
            }
        }
    }
    false
}

/// 协商式布线（PathFinder）兜底：独占式贪心 + 拆线失败后再试。
///
/// 所有网络先允许“软冲突”同时存在：别的网络的占用不再直接禁止当前路径，
/// 而是按冲突格数收即时代价；每轮统计仍然冲突的格并累积历史拥塞代价，直到
/// 冲突归零再物化到真实网格、复核并返回。只在正常配置全部失败后调用，因此
/// 不改变已验收板子的几何。
fn negotiate_routes(
    base: &PhysicalGrid,
    routes: &[NetRoute],
    blocked: &HashSet<(u32, u32)>,
    width: u32,
    depth: u32,
    debug_build: bool,
    sequential: bool,
) -> Option<PhysicalGrid> {
    const MAX_ITERATIONS: usize = 150;
    const INITIAL_PRESENT: u32 = 2;
    const PRESENT_CAP: u32 = 1024;

    let states = width as usize * depth as usize * (MAX_LEVEL as usize + 1);
    let mut usage = vec![0u16; states];
    let mut history = vec![0u32; states];

    // 每条网络的终点格先作为虚拟占用计入（终点只属于它自己的网络）。
    let mut goal_states: Vec<HashSet<usize>> = Vec::with_capacity(routes.len());
    let mut occ: Vec<HashSet<usize>> = Vec::with_capacity(routes.len());
    for route in routes {
        let goals: HashSet<usize> = route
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

    let spans: Vec<u32> = routes.iter().map(|r| r.span).collect();
    let source_x: Vec<u32> = routes.iter().map(|r| r.source.0).collect();
    let sink_count: Vec<usize> = routes.iter().map(|r| r.goals.len()).collect();
    let mut present_weight = INITIAL_PRESENT;
    let mut jitter = 0u32;
    let mut paths_all: Vec<Vec<Vec<RouteNode>>> = vec![Vec::new(); routes.len()];
    // 第一轮所有网络都要布；之后只重布仍在冲突里的网络，迭代成本随冲突数下降。
    let mut dirty: Vec<usize> = (0..routes.len()).collect();

    for iteration in 0..MAX_ITERATIONS {
        let order = route_order(routes.len(), iteration, &spans, &source_x, &sink_count);
        let penalty: Vec<(u32, u32, u32)> = Vec::new();
        for &ri in &order {
            if !dirty.contains(&ri) {
                continue;
            }
            let route = &routes[ri];
            // 先把自己的旧占用从全局表里拿掉，剩下的就是“其他网络”。
            for &s in &occ[ri] {
                usage[s] = usage[s].saturating_sub(1);
            }
            let own: HashSet<(u32, u32)> = route.own.iter().copied().collect();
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
                row_penalty: &penalty,
                // 时序网表的反馈/复位轨常出现两条等长路径反复互换的僵局：
                // 每一轮协商给等长候选一个确定性的轮次扰动，帮助跳出
                // 2 个冲突格的平台期。组合网表保持原有扰动，避免改变
                // 已验收大板的布线几何。
                // Sequential nets can trade equal-length reset/feedback paths
                // forever; a deterministic per-iteration tie-break breaks
                // the two-cell plateau. Combinational routing keeps its
                // original jitter so accepted geometries stay identical.
                jitter: if sequential {
                    jitter.wrapping_add(iteration as u32)
                } else {
                    jitter
                },
                soft: Some(&soft),
            };
            let mut local = base.clone();
            match route_tree_checked(&mut local, &opts, route.source, &route.goals) {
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
                    if debug_build {
                        eprintln!(
                            "  negotiate iter {iteration}: net [{ri}] {:?} unroutable on base (goal {:?})",
                            route.sig, goal
                        );
                    }
                    return None;
                }
            }
        }

        // 统计冲突并累积历史拥塞代价。冲突是双向扫描的：A 的格看见 B 时给
        // A 记一笔，B 的格也会看见 A，所以两侧的冲突格都会涨历史代价。
        let history_inc = present_weight;
        let mut conflict_cells = 0usize;
        let mut conflict_nets: HashSet<usize> = HashSet::new();
        for (ri, occ_ri) in occ.iter().enumerate() {
            for &s in occ_ri {
                let (x, z, level) = route_state_decode(width, s);
                let other = |nx: u32, nz: u32, nl: u8| -> bool {
                    let t = route_state_index(width, nx, nz, nl);
                    let u = usage[t] as usize;
                    let own_here = usize::from(occ_ri.contains(&t));
                    u > own_here
                };
                if state_conflicts_with_other(width, depth, x, z, level, other) {
                    history[s] = history[s].saturating_add(history_inc);
                    conflict_cells += 1;
                    conflict_nets.insert(ri);
                }
            }
        }

        if conflict_cells == 0 {
            let audit_input: Vec<NetEndpoints<'_>> = routes
                .iter()
                .map(|r| (r.source, r.goals.as_slice()))
                .collect();
            let mut trial = base.clone();
            for paths in &paths_all {
                for path in paths {
                    place_route(&mut trial, path);
                }
                insert_tree_repeaters_acyclic(&mut trial, paths);
            }
            trial.support_floor();
            trial.refresh_dust_shapes();
            let audits = audit_nets(&trial, &audit_input);
            let physical_errors = trial.verify();
            if audits.is_empty() && physical_errors.is_empty() {
                if debug_build {
                    eprintln!("  negotiate converged in {} iterations", iteration + 1);
                }
                return Some(trial);
            }
            if debug_build {
                eprintln!(
                    "  negotiate iter {iteration}: zero conflicts but audit={} verify={} (first audit: {:?}, first error: {:?})",
                    audits.len(),
                    physical_errors.len(),
                    audits.first().map(|a| (a.net, a.goal, a.shorted_with)),
                    physical_errors.first(),
                );
                for a in audits.iter().take(40) {
                    eprintln!(
                        "    audit net={} goal={:?} shorted={:?}",
                        a.net, a.goal, a.shorted_with
                    );
                }
            }
            // 物化后仍连通/结构有问题的网络：给它们的路径格加历史代价，
            // 下一轮换一条路；没有具体网络时（纯结构错误）推动全体重布。
            let mut affected: HashSet<usize> = audits.iter().map(|a| a.net).collect();
            if affected.is_empty() {
                affected.extend(0..routes.len());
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
        if debug_build && (iteration < 8 || iteration % 5 == 0 || conflict_cells <= 6) {
            let mut nets: Vec<usize> = conflict_nets.iter().copied().collect();
            nets.sort_unstable();
            eprintln!(
                "  negotiate iter {iteration}: {conflict_cells} conflict cells, {} nets {:?}, present_weight={present_weight}",
                nets.len(),
                if nets.len() <= 12 { format!("{nets:?}") } else { String::new() },
            );
        }
        dirty = conflict_nets.into_iter().collect();
        dirty.sort_unstable();
        present_weight = ((present_weight * 3) / 2)
            .max(present_weight.saturating_add(1))
            .min(PRESENT_CAP);
    }
    None
}

fn build_with_config(
    net: &NandNetlist,
    cfg: BuildConfig,
    style: OutputStyle,
) -> Result<Built, BuildError> {
    const TOP: u32 = 6;
    const RIGHT: u32 = 16;
    const BOTTOM: u32 = 40;
    const INPUT_PITCH: u32 = 3;
    const OUTPUT_PITCH: u32 = 3;

    // 大设计的输入网络都要从左侧拉杆挤到第一列门的入口（x = left-1）。
    // 16 根输入线共用 7 格宽的通道时，入口会被先布网络封死。门数超过阈值时
    // 按输入数加宽左边距，给每根输入线留出可分散的横向空间。
    let left = if net.gates.len() > LARGE_COMBINATIONAL_GATES {
        (10 + net.inputs.len() as u32 * 2).min(74)
    } else {
        10
    };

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

    let base_width = left + max_col * cfg.pitch_x + CELL_WIDTH + RIGHT;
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
        let origin = (left + cols[gi] * cfg.pitch_x, TOP + rows[gi] * cfg.pitch_z);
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
        // 单元包围盒外紧挨强充能方块/火把的格子也必须留空，否则别的网络的
        // 红石线会被顺带点亮（见 `CellInstance::sensitive`）。
        blocked.extend(gate.cell.sensitive.iter().copied());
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
    // * `Columns`：右侧一列灯，灯西侧是馈线（中继器），再西侧是布线终点；
    // * `SevenSegment`：7 盏灯按 a..g 摆成数码管，每盏灯的馈线都从西侧
    //   接入，同样预留「馈线 + 终点」两格。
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
        // 灯前那一格必须是中继器，不能是红石线。
        //
        // 1.20.4 实测（干净区域、可复现）：红石线一旦带有 `up` 换层，它就不会
        // 再点亮正东的红石灯——方块状态里 `east` 会退化成 `none`，即使显式
        // `/setblock` 写 `east=side` 也会被立刻改回 `none`；而同样这根线驱动
        // 中继器（`facing=west`）完全正常。deco45 的 y[1] 正是踩在这里
        // （15/16），七段译码器的多盏灯也是同一原因。
        //
        // 中继器输入来自西侧的布线终点（`goal`），输出正东进灯；`facing`
        // 取西表示输入侧在西。这样灯前最后一段不再依赖红石线形状。
        grid.set(
            BlockPos::new(feed.0, 1, feed.1),
            PhysicalBlock::Repeater {
                delay: 1,
                facing: super::Dir4::West,
                locked: false,
                powered: false,
            },
        );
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
        // 灯前那一格 `feed` 是中继器（见上），这里的布线终点是它西侧的
        // `goal`。中继器只要求 `goal` 有信号，不再依赖红石线的形状。
        nets.entry(out.signal).or_default().push(Sink {
            goal,
            own: vec![feed, goal],
        });
    }

    // 常量驱动源：常量 1 用常开拉杆驱动一格专用红石线，常量 0 用一格悬空
    // 红石线。旧实现把所有常量都接到 `(2, 2)`，那正好是第一个输入拉杆的
    // 源格，只要常量网络和 Input(0) 同时出现就会在复核中短接。
    // 只在常量确实需要驱动门输入时才放夹具，避免改变没有常量网络的板子几何。
    // Constant drivers: true uses an always-on lever feeding a dedicated dust
    // cell; false uses an unpowered dust cell. Only stamp fixtures when a
    // constant actually feeds gate inputs, so boards without constants keep
    // their exact geometry.
    let mut const_sources: HashMap<Signal, (u32, u32)> = HashMap::new();
    let const_z = input_bottom.saturating_sub(2).max(1);
    for (slot, sig) in [Signal::Const(true), Signal::Const(false)]
        .into_iter()
        .enumerate()
    {
        if !nets.contains_key(&sig) {
            continue;
        }
        let x = 2 + slot as u32 * 3;
        let source = (x, const_z);
        grid.set(BlockPos::new(source.0, 1, source.1), dust());
        if sig == Signal::Const(true) {
            // 有源拉杆是原版认可的合法常量源；红石块直接贴红石线会被
            // `PhysicalGrid::verify` 判为 CoupledDust（强充能方块耦合）。
            // 输入夹具的拉杆正是同样的结构，只是常量源保持常开。
            grid.set(
                BlockPos::new(x - 1, 1, const_z),
                PhysicalBlock::Lever { powered: true },
            );
            block_around(&mut blocked, x - 1, const_z, width, depth);
        }
        // 常量格本身保留给常量网络，其它网络不能从它四邻接入。
        blocked.insert(source);
        const_sources.insert(sig, source);
    }

    // 固定网络顺序：`HashMap` 的迭代顺序随进程随机，会让同一设计每次生成
    // 不同的（虽然都正确的）布线与方块数。按信号排序保证可复现。
    let mut nets: Vec<(Signal, Vec<Sink>)> = nets.into_iter().collect();
    nets.sort_by_key(|(sig, _)| *sig);

    // 每条网络：驱动源 + 全部汇点（汇点各自已占的端口格）。
    let mut routes: Vec<NetRoute> = Vec::with_capacity(nets.len());
    for (sig, sinks) in nets {
        let source = match sig {
            Signal::Const(_) => const_sources[&sig],
            _ => source_of(&gates, &inputs, sig),
        };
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
    // 单个配置允许的拆线总次数。超过说明“拆了也布不回去”，继续换顺序
    // 只是在同一块死锁里打转，直接放弃这个配置，把时间留给下一个。
    let reroute_budget = routes.len().saturating_mul(2).saturating_add(64);
    let mut reroutes_used = 0usize;
    // 连续“拆满仍失败”的轮数；以及连续“找不到可拆网络”的轮数。两者都用来
    // 避免在一个注定失败的配置上耗掉几十轮 A*。
    let mut churn_attempts = 0usize;
    let mut dry_attempts = 0usize;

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
        // 拆线重布：失败时踢掉挡住入口的网络，让失败网络先布，被踢的网络
        // 稍后重试。固定顺序 + 贪心 A* 的死锁只能靠这种“回溯”打破。
        let mut pending: VecDeque<usize> = order.into_iter().collect();
        let mut committed: Vec<(usize, Vec<Vec<RouteNode>>)> = Vec::new();
        let mut reroutes = 0usize;
        let mut guard = 0usize;
        let mut hit_cap = false;
        while let Some(ri) = pending.pop_front() {
            guard += 1;
            // 每次拆线会把 1 条失败网络和 1 条被拆网络放回队列；上限按
            // “网络数 + 2×拆线数”给，避免一条死锁路径无限循环。
            if guard
                > routes
                    .len()
                    .saturating_add(reroutes.saturating_mul(2))
                    .saturating_add(8)
            {
                failure = last.clone();
                hit_cap = true;
                break;
            }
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
                soft: None,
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
                    committed.push((ri, paths));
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
                            "  attempt {attempt} failed at net [{ri}] {:?} src {:?} goals {:?} (goal {:?})",
                            route.sig, route.source, route.goals, goal
                        );
                        let mut around = Vec::new();
                        for (dx, dz) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                            let nx = goal.0 as i64 + dx;
                            let nz = goal.1 as i64 + dz;
                            if nx < 0 || nz < 0 {
                                around.push("edge".to_string());
                                continue;
                            }
                            let (nx, nz) = (nx as u32, nz as u32);
                            let owner = committed
                                .iter()
                                .position(|(_, paths)| {
                                    paths.iter().flatten().any(|n| n.x == nx && n.z == nz)
                                })
                                .map(|idx| format!("#{idx}"))
                                .unwrap_or_else(|| "-".to_string());
                            let kind = match trial.get(BlockPos::new(nx, 1, nz)) {
                                None => "air",
                                Some(PhysicalBlock::Dust { .. }) if own.contains(&(nx, nz)) => {
                                    "own-dust"
                                }
                                Some(PhysicalBlock::Dust { .. }) => "dust",
                                Some(PhysicalBlock::Stone) => "stone",
                                Some(PhysicalBlock::Repeater { .. }) => "repeater",
                                Some(_) => "other",
                            };
                            around.push(format!(
                                "({nx},{nz})={kind}/{owner}{}",
                                if blocked.contains(&(nx, nz)) {
                                    "/B"
                                } else {
                                    ""
                                }
                            ));
                        }
                        let over = committed
                            .iter()
                            .position(|(_, paths)| {
                                paths
                                    .iter()
                                    .flatten()
                                    .any(|n| n.x == goal.0 && n.z == goal.1 && n.level > 0)
                            })
                            .map(|idx| format!("#{idx}"))
                            .unwrap_or_else(|| "-".to_string());
                        eprintln!(
                            "    goal {:?} own={} bridge-over={} around: {}",
                            goal,
                            own.contains(&goal),
                            over,
                            around.join(" ")
                        );
                    }
                    // 找挡住失败入口的已布网络，拆掉它并把失败网络排回队首。
                    if reroutes < MAX_REROUTES && reroutes_used < reroute_budget {
                        if let Some(victim) = blocker_index(&committed, goal) {
                            reroutes += 1;
                            reroutes_used += 1;
                            let (victim_net, _) = committed.remove(victim);
                            pending.push_back(victim_net);
                            trial = base.clone();
                            for (_, paths) in &committed {
                                for path in paths {
                                    place_route(&mut trial, path);
                                }
                                insert_tree_repeaters(&mut trial, paths);
                            }
                            pending.push_front(ri);
                            failure = None;
                            continue;
                        }
                    }
                    // 拆线次数用尽（本轮或本配置）说明这一轮已经“拆不动了”；
                    // 先换一种网络顺序再试，连续两轮都拆满才放弃整个配置。
                    if reroutes >= MAX_REROUTES || reroutes_used >= reroute_budget {
                        hit_cap = true;
                    }
                    break;
                }
            }
        }
        if failure.is_none() {
            // 路由器报告布通不等于真能传信号：后布的桥可能用支撑石压断先布
            // 低层线的斜向换层。这里按原版红石语义做一次整体复核，有问题的
            // 网络优先重布，宁可多跑一轮也不交付“看起来布通”的错板子。
            let audit_input: Vec<NetEndpoints<'_>> = routes
                .iter()
                .map(|r| (r.source, r.goals.as_slice()))
                .collect();
            let audits = audit_nets(&trial, &audit_input);
            if audits.is_empty() {
                if debug_build {
                    eprintln!(
                        "  attempt {attempt} routed {} nets ({} reroutes)",
                        routes.len(),
                        reroutes
                    );
                }
                let mut grid = trial;
                grid.support_floor();
                grid.refresh_dust_shapes();
                // 结构自检兜底：连通性审计看不到「红石线贴住强充能方块」这类
                // 隐性耦合，也不检查支撑与形状。宁可在构建期换配置重布，也不
                // 交付一块能连通但值错的板子。
                let physical_errors = grid.verify();
                if physical_errors.is_empty() {
                    return Ok(Built {
                        nand_cells: gates.len(),
                        grid,
                        inputs,
                        outputs,
                    });
                }
                if debug_build {
                    eprintln!(
                        "  attempt {attempt} routed {} nets but physical verify failed on {} errors (first: {:?})",
                        routes.len(),
                        physical_errors.len(),
                        physical_errors[0]
                    );
                }
                last = Some(BuildError::PhysicalVerifyFailed {
                    first: format!("{:?}", physical_errors[0]),
                    count: physical_errors.len(),
                });
            } else {
                for audit in &audits {
                    if !failed_nets.contains(&audit.net) {
                        failed_nets.push(audit.net);
                    }
                }
                let first = &audits[0];
                last = Some(BuildError::NetNotConnected {
                    net: format!("{:?}", routes[first.net].sig),
                    goal: first.goal.unwrap_or(routes[first.net].goals[0]),
                    shorted_with: first
                        .shorted_with
                        .map(|other| format!("{:?}", routes[other].sig)),
                });
                if debug_build {
                    let names: Vec<String> = audits
                        .iter()
                        .map(|a| format!("[{}] {:?}", a.net, routes[a.net].sig))
                        .collect();
                    eprintln!(
                        "  attempt {attempt} routed {} nets but real redstone audit failed on {}",
                        routes.len(),
                        names.join(", ")
                    );
                }
            }
        }
        if hit_cap {
            churn_attempts += 1;
            dry_attempts = 0;
            if debug_build {
                eprintln!(
                    "  attempt {attempt} hit reroute cap ({} reroutes total, budget {reroute_budget})",
                    reroutes_used
                );
            }
            // 换顺序重跑只对“偶发死锁”有效；连续两轮拆满仍然失败，说明
            // 这个配置本身布不开，把时间留给下一个配置。
            if churn_attempts >= 2 || reroutes_used >= reroute_budget {
                break;
            }
        } else {
            dry_attempts += 1;
            if dry_attempts >= 8 {
                if debug_build {
                    eprintln!(
                        "  attempt {attempt}: 8 rounds without an eviction, giving up config"
                    );
                }
                break;
            }
        }
    }

    // 协商式布线迭代很贵：只对板面紧凑的折叠配置启用。分层配置即使估算
    // 面积不大，实际布线也要遍历 3 层状态空间，单轮就比折叠板慢一个量级。
    // 正常尝试仍然先跑完，不改变已验收板子。
    //
    // v1.0 阶段 2 起，时序网表（异步复位 + 自反馈、2 位计数器）在全部正常
    // 布局与拆线重布失败后也进入同一兜底：它们的短反馈与复位轨正是独占式
    // 贪心 A* 最容易布出短接/死锁的形态。
    let negotiable = if net.sequential {
        true
    } else {
        net.gates.len() > LARGE_COMBINATIONAL_GATES
    };
    if negotiable && cfg.linear && estimated_area(net, &cfg) <= NEGOTIATE_MAX_AREA {
        if debug_build {
            eprintln!("  normal attempts exhausted, trying negotiated routing");
        }
        if let Some(grid) = negotiate_routes(
            &base,
            &routes,
            &blocked,
            width,
            depth,
            debug_build,
            net.sequential,
        ) {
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

/// 单轮最多拆线重布多少次。拆满后不放弃配置，先换一种网络顺序再试。
const MAX_REROUTES: usize = 64;

/// 一条网络的源点与全部汇点（板面坐标 `(x, z)`）。
///
/// 复核只需要端点，不需要整条 `Route`，用别名把签名压平。
type NetEndpoints<'a> = ((u32, u32), &'a [(u32, u32)]);

/// 一条网络在真实红石复核中发现的问题。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NetAudit {
    /// 网络下标。
    net: usize,
    /// 没到达的汇点；短接时退化为第一个汇点。
    goal: Option<(u32, u32)>,
    /// 与哪条网络共用同一个连通分量（短接）。
    shorted_with: Option<usize>,
}

/// 按原版红石规则复核布线结果。
///
/// A* 的可用性模型只看「这一步当时是否合法」：它允许后布的桥把支撑石放到
/// 先布低层线的头顶，从而悄悄压断那条线的斜向换层；两条网络也可能在别的
/// 层短接而路由器毫无察觉。这里重建红石线 / 中继器的连通图：
///
/// - 同层相邻红石线相连；红石线只在朝向轴上接中继器；
/// - 斜向换层要求上层线有实心支撑，且下层线头顶是空气；
/// - 中继器沿朝向前后两侧连接红石线。
///
/// 然后逐条网络核对源点 `(x, 1, z)` 与全部汇点是否同属一个分量，并检查不同
/// 网络是否共用分量。返回有问题的网络，供构建器优先重布。
fn audit_nets(grid: &PhysicalGrid, nets: &[NetEndpoints<'_>]) -> Vec<NetAudit> {
    let mut index: HashMap<BlockPos, usize> = HashMap::new();
    let mut wires: Vec<BlockPos> = Vec::new();
    for (pos, block) in grid.blocks() {
        if matches!(
            block,
            PhysicalBlock::Dust { .. } | PhysicalBlock::Repeater { .. }
        ) {
            index.insert(*pos, wires.len());
            wires.push(*pos);
        }
    }
    let mut parent: Vec<usize> = (0..wires.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    fn union(parent: &mut [usize], a: usize, b: usize) {
        let (ra, rb) = (find(parent, a), find(parent, b));
        if ra != rb {
            parent[rb] = ra;
        }
    }
    let is_solid = |pos: BlockPos| grid.get(pos).is_some_and(|b| b.is_solid());
    for (i, &pos) in wires.iter().enumerate() {
        let Some(block) = grid.get(pos) else {
            continue;
        };
        match block {
            PhysicalBlock::Dust { .. } => {
                for dir in [Dir4::North, Dir4::South, Dir4::East, Dir4::West] {
                    let (dx, dz) = dir.delta();
                    let nx = pos.x as i64 + dx as i64;
                    let nz = pos.z as i64 + dz as i64;
                    if nx < 0 || nz < 0 {
                        continue;
                    }
                    let (nx, nz) = (nx as u32, nz as u32);
                    // 同层：红石线直连；中继器只在朝向前后相连。
                    let side = BlockPos::new(nx, pos.y, nz);
                    let linked = match grid.get(side) {
                        Some(PhysicalBlock::Dust { .. }) => true,
                        Some(PhysicalBlock::Repeater { facing, .. }) => {
                            let (fx, fz) = facing.delta();
                            (dx, dz) == (fx, fz) || (dx, dz) == (-fx, -fz)
                        }
                        _ => false,
                    };
                    if linked {
                        if let Some(&neighbor) = index.get(&side) {
                            union(&mut parent, i, neighbor);
                        }
                    }
                    // 斜向换层：本线在下，上到 y + 1 的斜邻线。
                    let up = BlockPos::new(nx, pos.y + 1, nz);
                    if matches!(grid.get(up), Some(PhysicalBlock::Dust { .. }))
                        && is_solid(BlockPos::new(nx, pos.y, nz))
                        && !is_solid(BlockPos::new(pos.x, pos.y + 1, pos.z))
                    {
                        if let Some(&neighbor) = index.get(&up) {
                            union(&mut parent, i, neighbor);
                        }
                    }
                    // 斜向换层：本线在上，下到 y - 1 的斜邻线。
                    if pos.y == 0 {
                        continue;
                    }
                    let down = BlockPos::new(nx, pos.y - 1, nz);
                    if matches!(grid.get(down), Some(PhysicalBlock::Dust { .. }))
                        && is_solid(BlockPos::new(pos.x, pos.y - 1, pos.z))
                        && !is_solid(BlockPos::new(nx, pos.y, nz))
                    {
                        if let Some(&neighbor) = index.get(&down) {
                            union(&mut parent, i, neighbor);
                        }
                    }
                }
            }
            PhysicalBlock::Repeater { facing, .. } => {
                let (fx, fz) = facing.delta();
                for sign in [1i64, -1] {
                    let nx = pos.x as i64 + sign * fx as i64;
                    let nz = pos.z as i64 + sign * fz as i64;
                    if nx < 0 || nz < 0 {
                        continue;
                    }
                    let other = BlockPos::new(nx as u32, pos.y, nz as u32);
                    if matches!(grid.get(other), Some(PhysicalBlock::Dust { .. })) {
                        if let Some(&neighbor) = index.get(&other) {
                            union(&mut parent, i, neighbor);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut roots = vec![0usize; wires.len()];
    for (i, root) in roots.iter_mut().enumerate() {
        *root = find(&mut parent, i);
    }

    let mut audits: HashMap<usize, NetAudit> = HashMap::new();
    let mut owner: HashMap<usize, usize> = HashMap::new();
    for (net, &((sx, sz), goals)) in nets.iter().enumerate() {
        let Some(&src) = index.get(&BlockPos::new(sx, 1, sz)) else {
            audits.insert(
                net,
                NetAudit {
                    net,
                    goal: goals.first().copied(),
                    shorted_with: None,
                },
            );
            continue;
        };
        let root = roots[src];
        match owner.get(&root) {
            Some(&other) if other != net => {
                let entry = audits.entry(other).or_insert(NetAudit {
                    net: other,
                    goal: nets[other].1.first().copied(),
                    shorted_with: None,
                });
                entry.shorted_with.get_or_insert(net);
                audits.insert(
                    net,
                    NetAudit {
                        net,
                        goal: goals.first().copied(),
                        shorted_with: Some(other),
                    },
                );
            }
            Some(_) => {}
            None => {
                owner.insert(root, net);
            }
        }
        let broken = goals.iter().copied().find(|&(gx, gz)| {
            index
                .get(&BlockPos::new(gx, 1, gz))
                .is_none_or(|&goal| roots[goal] != root)
        });
        if let Some(goal) = broken {
            let entry = audits.entry(net).or_insert(NetAudit {
                net,
                goal: None,
                shorted_with: None,
            });
            entry.goal.get_or_insert(goal);
        }
    }
    let mut list: Vec<NetAudit> = audits.into_values().collect();
    list.sort_unstable_by_key(|audit| audit.net);
    list
}

/// 在已布网络里找离失败入口最近的路径，作为拆线候选。
///
/// 只找 `goal` 附近 4 格以内的路径：那是把端口入口封死的最可能元凶。
/// 找不到（例如被门单元或夹具挡住）就不拆线，直接换下一轮顺序。
///
/// 一次只拆一条实测比“拆 2–3 条”更快：多条一起拆会把附近的布线推倒重来，
/// 重放成本高，而且新路径仍可能互相挡住。
fn blocker_index(committed: &[(usize, Vec<Vec<RouteNode>>)], goal: (u32, u32)) -> Option<usize> {
    let mut best: Option<(u32, usize)> = None;
    for (idx, (_, paths)) in committed.iter().enumerate() {
        for node in paths.iter().flatten() {
            let distance = node.x.abs_diff(goal.0) + node.z.abs_diff(goal.1);
            if distance <= 4 && best.is_none_or(|(best_distance, _)| distance < best_distance) {
                best = Some((distance, idx));
            }
        }
    }
    best.map(|(_, idx)| idx)
}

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
        Signal::Const(_) => unreachable!("constant sources come from dedicated fixtures"),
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
    fn blocker_index_prefers_nearest_path() {
        let committed = vec![
            (
                3,
                vec![vec![
                    RouteNode::new(10, 10, 0),
                    RouteNode::new(11, 10, 0),
                    RouteNode::new(12, 10, 0),
                ]],
            ),
            (
                7,
                vec![vec![RouteNode::new(40, 40, 0), RouteNode::new(41, 40, 0)]],
            ),
        ];
        // 入口紧贴第一条网络的末端：拆第 0 条。
        assert_eq!(blocker_index(&committed, (13, 10)), Some(0));
        // 入口紧贴第二条网络：拆第 1 条。
        assert_eq!(blocker_index(&committed, (42, 40)), Some(1));
        // 附近没有已布线：不拆线，直接换顺序。
        assert_eq!(blocker_index(&committed, (80, 80)), None);
        // 超过半径 4 就不算阻挡。
        assert_eq!(blocker_index(&committed, (17, 10)), None);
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
    fn constant_sources_do_not_share_the_first_input_source() {
        // 旧实现把所有 `Signal::Const` 的源都放在 `(2, 2)`，和 `Input(0)` 的源格
        // 重合；只要常量和第一个输入同时驱动门输入，复核必然报短接。这里手动
        // 构造降级后的 NAND 网表，覆盖常量 1/0 各自拥有独立夹具的回归。
        // Old builds placed every `Signal::Const` source at `(2, 2)`, the same
        // cell as `Input(0)`; any board using both shorted during verification.
        let net = NandNetlist {
            name: "constant_sources".into(),
            inputs: vec![InputBit {
                name: "a".into(),
                bit: 0,
            }],
            outputs: vec![
                OutputBit {
                    name: "y_true".into(),
                    bit: 0,
                    signal: Signal::Gate(0),
                },
                OutputBit {
                    name: "y_false".into(),
                    bit: 0,
                    signal: Signal::Gate(1),
                },
            ],
            gates: vec![
                NandGate {
                    a: Signal::Input(0),
                    b: Signal::Const(true),
                },
                NandGate {
                    a: Signal::Input(0),
                    b: Signal::Const(false),
                },
            ],
            sequential: false,
        };
        let built =
            build_net_report_with_strategy(&net, OutputStyle::Columns, LayoutStrategy::Linear)
                .expect("constant-source netlist must build");
        assert_eq!(built.grid.verify(), Vec::new());
        assert_eq!(built.inputs.len(), 1);
        assert_eq!(built.inputs[0].source, (2, 2));
        // 常量 1 的夹具由常开拉杆驱动，常量 0 是悬空红石线；两者都不在输入源格上。
        assert_eq!(
            built.grid.get(BlockPos::new(1, 1, 4)),
            Some(&PhysicalBlock::Lever { powered: true })
        );
        assert!(matches!(
            built.grid.get(BlockPos::new(2, 1, 4)),
            Some(PhysicalBlock::Dust { .. })
        ));
        assert!(matches!(
            built.grid.get(BlockPos::new(5, 1, 4)),
            Some(PhysicalBlock::Dust { .. })
        ));
    }

    #[test]
    #[ignore = "slow in debug builds; run with --release --ignored"]
    fn async_toggle_with_standard_cells_builds_with_constants() {
        // 标准单元 `rs_dff` 的复位网络会引入门输入常量（旧实现下与 clk 输入
        // 短接）。该设计修复前任何布局都失败，修复后正常尝试即可布通。
        // The `rs_dff` reset network introduces gate-input constants; before the
        // fixture fix this design failed every layout because it shorted clk.
        let design = design_of(
            "module async_toggle_cells (input clk, input rst_n, output q) {
                wire d;
                wire rst;
                wire nq;
                cell rs_not u_rst(.a(rst_n), .y(rst));
                cell rs_not u_inv(.a(nq), .y(d));
                cell rs_dff u_dff(.d(d), .clk(clk), .rst(rst), .q(nq));
                assign q = nq;
            }",
        );
        let net = lower_to_nand(&design).expect("lower");
        assert!(
            net.gates
                .iter()
                .any(|g| matches!(g.a, Signal::Const(_)) || matches!(g.b, Signal::Const(_))),
            "the reset network should exercise constant gate inputs"
        );
        let built = build(&design).expect("build async toggle");
        assert_eq!(built.grid.verify(), Vec::new());
        assert_eq!(built.inputs.len(), 2);
        assert_eq!(built.outputs.len(), 1);
    }

    #[test]
    #[ignore = "slow negotiated sequential fallback; run with --release --ignored"]
    fn async_counter_two_bits_converges_through_negotiated_fallback() {
        // 2 位异步复位计数器在正常独占布局/拆线重布全部失败后，应由协商式布线
        // 兜底收敛并通过结构复核。
        // The 2-bit async-reset counter fails normal exclusive routing and must
        // converge through the negotiated fallback when built.
        let src = include_str!("../../../../examples/counter2_async.rf");
        let design = design_of(src);
        let net = lower_to_nand(&design).expect("lower");
        assert!(net.sequential, "counter2_async must be sequential");
        let built =
            build_net_report_with_strategy(&net, OutputStyle::Columns, LayoutStrategy::Auto)
                .expect("negotiated fallback should route counter2_async");
        assert_eq!(built.grid.verify(), Vec::new());
        assert_eq!(built.inputs.len(), 2);
        assert_eq!(built.outputs.len(), 2);
        assert!(built.nand_cells > 28, "two DFFs plus incrementer");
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
    fn adder4_netlist_matches_binary_addition() {
        let design = design_of(
            "module m(input [3:0] a, input [3:0] b, output [3:0] y) { assign y = a + b; }",
        );
        let net = lower_to_nand(&design).expect("lower");
        for a in 0..16u32 {
            for b in 0..16u32 {
                let inputs: Vec<bool> = net
                    .inputs
                    .iter()
                    .map(|p| {
                        let value = match p.name.as_str() {
                            "a" => a,
                            "b" => b,
                            other => panic!("unexpected input {other}"),
                        };
                        (value >> p.bit) & 1 == 1
                    })
                    .collect();
                let got = net.eval(&inputs);
                let mut sum = 0u32;
                for out in &net.outputs {
                    let index = net
                        .outputs
                        .iter()
                        .position(|o| o.name == out.name && o.bit == out.bit)
                        .unwrap();
                    if got[index] {
                        sum |= 1 << out.bit;
                    }
                }
                assert_eq!(sum, (a + b) & 0xF, "a={a} b={b}");
            }
        }
    }

    #[test]
    fn output_feeds_enter_the_lamp_through_a_repeater() {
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
                // 灯前必须是中继器：带 `up` 换层的红石线不会点亮正东的灯
                // （1.20.4 实测），中继器则稳定驱动灯。
                Some(PhysicalBlock::Repeater { facing, .. }) => assert_eq!(
                    *facing,
                    crate::physical::Dir4::West,
                    "feed repeater must take its input from the west: {out:?}"
                ),
                other => panic!("expected repeater west of {out:?}, got {other:?}"),
            }
            let goal = BlockPos::new(out.lamp.0 - 2, 1, out.lamp.1);
            assert!(
                matches!(built.grid.get(goal), Some(PhysicalBlock::Dust { .. })),
                "expected routing goal (dust) west of the feed repeater for {out:?}"
            );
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
                Some(PhysicalBlock::Repeater { facing, .. }) => assert_eq!(
                    *facing,
                    crate::physical::Dir4::West,
                    "segment {i} feed repeater must take input from the west"
                ),
                other => panic!("expected repeater west of segment {i}, got {other:?}"),
            }
            let goal = BlockPos::new(out.lamp.0 - 2, 1, out.lamp.1);
            assert!(
                matches!(built.grid.get(goal), Some(PhysicalBlock::Dust { .. })),
                "segment {i} needs a dust routing goal west of its feed repeater"
            );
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
    fn large_combinational_design_prefers_layered_layout() {
        let design = design_of(
            "module m(input [31:0] a, input [31:0] b, output [31:0] y) { assign y = a + b; }",
        );
        let net = lower_to_nand(&design).expect("lower");
        assert!(net.gates.len() > LARGE_COMBINATIONAL_GATES);

        let auto = configs_for(&net, LayoutStrategy::Auto);
        assert!(!auto[0].linear, "大组合设计的 auto 应先试分层布局");
        assert!(
            auto.iter()
                .all(|cfg| estimated_width(&net, cfg) <= MAX_AUTO_WIDTH),
            "过宽的配置应该被过滤"
        );
        assert!(
            auto.iter().all(|cfg| !(cfg.linear && cfg.per_row == 0)),
            "线性单行布局应被宽度过滤掉"
        );
        for mode in [false, true] {
            let group: Vec<_> = auto.iter().filter(|cfg| cfg.linear == mode).collect();
            assert!(
                group
                    .windows(2)
                    .all(|pair| estimated_area(&net, pair[0]) <= estimated_area(&net, pair[1])),
                "同一策略内应按估算板面从小到大尝试"
            );
        }

        // 显式策略不做宽度过滤：用户要求分层时，宽行距配置不能被悄悄删掉。
        let layered = configs_for(&net, LayoutStrategy::Layered);
        assert!(layered.iter().all(|cfg| !cfg.linear));
        assert!(
            layered
                .iter()
                .any(|cfg| cfg.pitch_x == 24 && estimated_width(&net, cfg) > 512),
            "显式 layered 应保留宽行距配置"
        );
        let linear = configs_for(&net, LayoutStrategy::Linear);
        assert!(linear.iter().any(|cfg| cfg.per_row == 0));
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
    fn physical_verify_failure_is_reported_clearly() {
        let error = BuildError::PhysicalVerifyFailed {
            first: "CoupledDust { pos: (1, 1, 2), source: (1, 1, 3) }".into(),
            count: 2,
        };
        assert_eq!(error.kind(), "physical_verify_failed");
        let text = error.to_string();
        assert!(text.contains("2 项"), "{text}");
        assert!(text.contains("强充能"), "{text}");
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
