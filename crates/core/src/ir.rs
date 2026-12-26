//! 网表中间表示（IR）。
//!
//! 采用"值节点 + 门"的 SSA 形式：每个 `Value` 表示一条定宽信号，
//! 由输入端口、常量或某个 `Gate` 驱动。位宽在构造时确定。

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    And,
    Or,
    Xor,
    Not,
    Buf,
    Nand,
    Nor,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    LogAnd,
    LogOr,
    LogNot,
    Mux,
    Concat,
    Slice(u32, u32),
    Dff,
}

impl Op {
    pub fn name(self) -> &'static str {
        match self {
            Op::And => "and",
            Op::Or => "or",
            Op::Xor => "xor",
            Op::Not => "not",
            Op::Buf => "buf",
            Op::Nand => "nand",
            Op::Nor => "nor",
            Op::Add => "add",
            Op::Sub => "sub",
            Op::Mul => "mul",
            Op::Div => "div",
            Op::Mod => "mod",
            Op::Shl => "shl",
            Op::Shr => "shr",
            Op::Eq => "eq",
            Op::Ne => "ne",
            Op::Lt => "lt",
            Op::Le => "le",
            Op::Gt => "gt",
            Op::Ge => "ge",
            Op::LogAnd => "logand",
            Op::LogOr => "logor",
            Op::LogNot => "lognot",
            Op::Mux => "mux",
            Op::Concat => "concat",
            Op::Slice(..) => "slice",
            Op::Dff => "dff",
        }
    }

    /// 单元延迟估算（单位：redstone tick）。
    pub fn delay(self) -> u32 {
        match self {
            Op::Concat | Op::Slice(..) => 0,
            Op::Not
            | Op::Buf
            | Op::Nand
            | Op::Nor
            | Op::And
            | Op::Or
            | Op::Xor
            | Op::Mux
            | Op::LogNot => 1,
            Op::Add
            | Op::Sub
            | Op::Shl
            | Op::Shr
            | Op::Eq
            | Op::Ne
            | Op::Lt
            | Op::Le
            | Op::Gt
            | Op::Ge
            | Op::LogAnd
            | Op::LogOr => 2,
            Op::Mul => 4,
            Op::Div | Op::Mod => 8,
            Op::Dff => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Input,
    Output,
}

#[derive(Debug, Clone)]
pub enum Driver {
    Input,
    Const(u128),
    Gate(usize),
}

#[derive(Debug, Clone)]
pub struct Value {
    pub width: usize,
    pub driver: Driver,
    /// 可选的调试名（通常是源信号名）。
    pub name: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Reset {
    pub signal: usize,
    pub active_low: bool,
    pub value: usize,
}

#[derive(Debug, Clone)]
pub struct Gate {
    pub op: Op,
    pub args: Vec<usize>,
    pub width: usize,
    pub name: String,
    pub reset: Option<Reset>,
    /// 显式实例化的标准单元 ID（`cell rs_nand2 u(...)`）；`None` 表示由映射器自动选择。
    /// Explicit standard-cell ID requested by source code; `None` lets the mapper pick.
    pub cell: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PortInfo {
    pub name: String,
    pub dir: Direction,
    pub width: usize,
    pub value: usize,
}

/// `@redstone(...)` 模块属性解析后的行为选项。
///
/// `None` 表示源码没有指定，由调用方按默认规则处理（例如自动选择输出夹具/布局）。
/// Resolved module attributes; `None` means "not specified, use automatic defaults".
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RedstoneOptions {
    /// 标准单元风格：`compact` / `readable`（传给 `Library::pick_style`）。
    pub style: Option<String>,
    /// 输出夹具：`columns` / `seven_seg`。
    pub output: Option<crate::physical::build::OutputStyle>,
    /// 默认物理布局策略：`auto` / `layered` / `linear`。
    pub layout: Option<crate::physical::build::LayoutStrategy>,
}

#[derive(Debug, Clone, Default)]
pub struct Netlist {
    pub name: String,
    pub ports: Vec<PortInfo>,
    pub values: Vec<Value>,
    pub gates: Vec<Gate>,
    pub options: RedstoneOptions,
}

impl Netlist {
    pub fn is_empty(&self) -> bool {
        self.name.is_empty()
    }

    pub fn gate_count(&self) -> usize {
        self.gates.len()
    }

    pub fn input_count(&self) -> usize {
        self.ports
            .iter()
            .filter(|p| p.dir == Direction::Input)
            .count()
    }

    pub fn output_count(&self) -> usize {
        self.ports
            .iter()
            .filter(|p| p.dir == Direction::Output)
            .count()
    }

    /// 组合逻辑深度，单位 tick。寄存器作为时序边界，输出深度记为 0。
    pub fn depth(&self) -> u32 {
        let mut memo: Vec<Option<u32>> = vec![None; self.values.len()];
        let mut visiting: Vec<bool> = vec![false; self.values.len()];
        for (i, v) in self.values.iter().enumerate() {
            self.value_depth(i, v, &mut memo, &mut visiting);
        }
        self.values
            .iter()
            .enumerate()
            .filter_map(|(i, v)| self.value_depth(i, v, &mut memo, &mut visiting))
            .max()
            .unwrap_or(0)
    }

    fn value_depth(
        &self,
        id: usize,
        v: &Value,
        memo: &mut Vec<Option<u32>>,
        visiting: &mut Vec<bool>,
    ) -> Option<u32> {
        if let Some(d) = memo.get(id).copied().flatten() {
            return Some(d);
        }
        if *visiting.get(id)? {
            // 组合环：避免无限递归，按 0 处理（语义检查应另行报错）。
            return Some(0);
        }
        visiting[id] = true;
        let d = match &v.driver {
            Driver::Input | Driver::Const(_) => 0,
            Driver::Gate(gi) => {
                let g = self.gates.get(*gi)?;
                if g.op == Op::Dff {
                    // 寄存器输出是新的时序起点。
                    visiting[id] = false;
                    memo[id] = Some(0);
                    return Some(0);
                }
                let mut m = 0;
                for a in &g.args {
                    let av = self.values.get(*a)?;
                    m = m.max(self.value_depth(*a, av, memo, visiting)?);
                }
                m + g.op.delay()
            }
        };
        visiting[id] = false;
        if id < memo.len() {
            memo[id] = Some(d);
        }
        Some(d)
    }

    pub fn op_histogram(&self) -> BTreeMap<&'static str, usize> {
        let mut m = BTreeMap::new();
        for g in &self.gates {
            *m.entry(g.op.name()).or_insert(0) += 1;
        }
        m
    }

    pub fn dff_count(&self) -> usize {
        self.gates.iter().filter(|g| g.op == Op::Dff).count()
    }

    pub fn const_value(&self, id: usize) -> Option<u128> {
        match self.values.get(id)?.driver {
            Driver::Const(v) => Some(v),
            _ => None,
        }
    }

    pub fn width_of(&self, id: usize) -> usize {
        self.values.get(id).map(|v| v.width).unwrap_or(1)
    }
}
