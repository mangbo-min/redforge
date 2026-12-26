//! 位级展开（bit-blasting）。
//!
//! 把字级网表展开为 1 位门：让技术映射只需面对少量标准单元类型。
//! 加法器展开为行波进位，比较器复用借位链，乘法为移位相加（宽度受限）。

use std::collections::HashMap;

use crate::diag::{DiagBag, Span};
use crate::ir::{Direction, Driver, Netlist, Op};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitOp {
    And,
    Or,
    Xor,
    Not,
    Buf,
    Nand,
    Nor,
    Mux,
    Dff,
}

impl BitOp {
    pub fn as_str(self) -> &'static str {
        match self {
            BitOp::And => "and",
            BitOp::Or => "or",
            BitOp::Xor => "xor",
            BitOp::Not => "not",
            BitOp::Buf => "buf",
            BitOp::Nand => "nand",
            BitOp::Nor => "nor",
            BitOp::Mux => "mux",
            BitOp::Dff => "dff",
        }
    }

    pub fn delay(self) -> u32 {
        match self {
            BitOp::Not
            | BitOp::And
            | BitOp::Or
            | BitOp::Buf
            | BitOp::Nand
            | BitOp::Nor
            | BitOp::Mux => 1,
            BitOp::Xor => 2,
            BitOp::Dff => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitDriver {
    Input,
    Const(bool),
    Gate(usize),
}

#[derive(Debug, Clone)]
pub struct BitVal {
    pub driver: BitDriver,
}

#[derive(Debug, Clone)]
pub struct BitReset {
    pub signal: usize,
    pub active_low: bool,
    pub value: usize,
}

#[derive(Debug, Clone)]
pub struct BitGate {
    pub op: BitOp,
    pub args: Vec<usize>,
    pub name: String,
    pub reset: Option<BitReset>,
    /// 显式标准单元 ID；`None` 表示由映射器自动选择。
    /// Explicit standard-cell ID; `None` lets the mapper choose.
    pub cell: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BitPort {
    pub name: String,
    /// LSB 在前。
    pub bits: Vec<usize>,
}

impl BitPort {
    pub fn width(&self) -> usize {
        self.bits.len()
    }
}

#[derive(Debug, Clone, Default)]
pub struct BitDesign {
    pub name: String,
    pub inputs: Vec<BitPort>,
    pub outputs: Vec<BitPort>,
    pub bits: Vec<BitVal>,
    pub gates: Vec<BitGate>,
}

impl BitDesign {
    pub fn gate_count(&self) -> usize {
        self.gates.len()
    }

    pub fn dff_count(&self) -> usize {
        self.gates.iter().filter(|g| g.op == BitOp::Dff).count()
    }

    pub fn op_histogram(&self) -> std::collections::BTreeMap<&'static str, usize> {
        let mut m = std::collections::BTreeMap::new();
        for g in &self.gates {
            *m.entry(g.op.as_str()).or_insert(0) += 1;
        }
        m
    }

    /// 位级组合深度，寄存器输出记为 0。
    pub fn depth(&self) -> u32 {
        let mut memo: Vec<Option<u32>> = vec![None; self.bits.len()];
        let mut visiting = vec![false; self.bits.len()];
        for i in 0..self.bits.len() {
            self.bit_depth(i, &mut memo, &mut visiting);
        }
        memo.into_iter().flatten().max().unwrap_or(0)
    }

    fn bit_depth(&self, id: usize, memo: &mut Vec<Option<u32>>, visiting: &mut Vec<bool>) -> u32 {
        if let Some(d) = memo[id] {
            return d;
        }
        if visiting[id] {
            return 0;
        }
        visiting[id] = true;
        let d = match self.bits[id].driver {
            BitDriver::Input | BitDriver::Const(_) => 0,
            BitDriver::Gate(gi) => {
                let g = &self.gates[gi];
                if g.op == BitOp::Dff {
                    0
                } else {
                    g.args
                        .iter()
                        .map(|a| self.bit_depth(*a, memo, visiting))
                        .max()
                        .unwrap_or(0)
                        + g.op.delay()
                }
            }
        };
        visiting[id] = false;
        memo[id] = Some(d);
        d
    }

    pub fn is_const(&self, id: usize) -> Option<bool> {
        match self.bits.get(id)?.driver {
            BitDriver::Const(v) => Some(v),
            _ => None,
        }
    }
}

/// 把字级网表展开为位级设计。
pub fn blast(net: &Netlist, bag: &mut DiagBag) -> BitDesign {
    let mut b = Blaster {
        net,
        bag,
        design: BitDesign {
            name: net.name.clone(),
            ..Default::default()
        },
        memo: HashMap::new(),
    };

    // 输入端口：预建位值
    for port in net.ports.iter().filter(|p| p.dir == Direction::Input) {
        let mut bits = Vec::with_capacity(port.width);
        for _ in 0..port.width {
            let id = b.design.bits.len();
            b.design.bits.push(BitVal {
                driver: BitDriver::Input,
            });
            bits.push(id);
        }
        b.memo.insert(port.value, bits.clone());
        b.design.inputs.push(BitPort {
            name: port.name.clone(),
            bits,
        });
    }

    // 输出端口：按需展开
    for port in net.ports.iter().filter(|p| p.dir == Direction::Output) {
        let bits = b.blast_word(port.value, port.width);
        let bits = b.fit(bits, port.width);
        b.design.outputs.push(BitPort {
            name: port.name.clone(),
            bits,
        });
    }

    b.design
}

struct Blaster<'a> {
    net: &'a Netlist,
    bag: &'a mut DiagBag,
    design: BitDesign,
    memo: HashMap<usize, Vec<usize>>,
}

impl<'a> Blaster<'a> {
    fn new_bit(&mut self, driver: BitDriver) -> usize {
        let id = self.design.bits.len();
        self.design.bits.push(BitVal { driver });
        id
    }

    fn const_bit(&mut self, v: bool) -> usize {
        self.new_bit(BitDriver::Const(v))
    }

    fn fit(&mut self, mut bits: Vec<usize>, width: usize) -> Vec<usize> {
        while bits.len() < width {
            let z = self.const_bit(false);
            bits.push(z);
        }
        bits.truncate(width);
        bits
    }

    fn bit_const(&self, id: usize) -> Option<bool> {
        self.design.is_const(id)
    }

    // ---------- 带常量折叠的位运算 ----------
    fn bnot(&mut self, a: usize) -> usize {
        if let Some(v) = self.bit_const(a) {
            return self.const_bit(!v);
        }
        let gi = self.design.gates.len();
        self.design.gates.push(BitGate {
            op: BitOp::Not,
            args: vec![a],
            name: format!("not{}", gi),
            reset: None,
            cell: None,
        });
        self.new_bit(BitDriver::Gate(gi))
    }

    fn band(&mut self, a: usize, b: usize) -> usize {
        if let (Some(x), Some(y)) = (self.bit_const(a), self.bit_const(b)) {
            return self.const_bit(x && y);
        }
        if let Some(x) = self.bit_const(a) {
            return if x { b } else { self.const_bit(false) };
        }
        if let Some(y) = self.bit_const(b) {
            return if y { a } else { self.const_bit(false) };
        }
        if a == b {
            return a;
        }
        let gi = self.design.gates.len();
        self.design.gates.push(BitGate {
            op: BitOp::And,
            args: vec![a, b],
            name: format!("and{}", gi),
            reset: None,
            cell: None,
        });
        self.new_bit(BitDriver::Gate(gi))
    }

    fn bor(&mut self, a: usize, b: usize) -> usize {
        if let (Some(x), Some(y)) = (self.bit_const(a), self.bit_const(b)) {
            return self.const_bit(x || y);
        }
        if let Some(x) = self.bit_const(a) {
            return if x { self.const_bit(true) } else { b };
        }
        if let Some(y) = self.bit_const(b) {
            return if y { self.const_bit(true) } else { a };
        }
        if a == b {
            return a;
        }
        let gi = self.design.gates.len();
        self.design.gates.push(BitGate {
            op: BitOp::Or,
            args: vec![a, b],
            name: format!("or{}", gi),
            reset: None,
            cell: None,
        });
        self.new_bit(BitDriver::Gate(gi))
    }

    fn bxor(&mut self, a: usize, b: usize) -> usize {
        if let (Some(x), Some(y)) = (self.bit_const(a), self.bit_const(b)) {
            return self.const_bit(x != y);
        }
        if let Some(x) = self.bit_const(a) {
            return if x { self.bnot(b) } else { b };
        }
        if let Some(y) = self.bit_const(b) {
            return if y { self.bnot(a) } else { a };
        }
        if a == b {
            return self.const_bit(false);
        }
        let gi = self.design.gates.len();
        self.design.gates.push(BitGate {
            op: BitOp::Xor,
            args: vec![a, b],
            name: format!("xor{}", gi),
            reset: None,
            cell: None,
        });
        self.new_bit(BitDriver::Gate(gi))
    }

    /// 与非门：常量折叠后写成 `BitOp::Nand`。
    /// NAND with constant folding.
    fn bnand(&mut self, a: usize, b: usize) -> usize {
        if let (Some(x), Some(y)) = (self.bit_const(a), self.bit_const(b)) {
            return self.const_bit(!(x && y));
        }
        if let Some(x) = self.bit_const(a) {
            return if x {
                self.bnot(b)
            } else {
                self.const_bit(true)
            };
        }
        if let Some(y) = self.bit_const(b) {
            return if y {
                self.bnot(a)
            } else {
                self.const_bit(true)
            };
        }
        if a == b {
            return self.bnot(a);
        }
        let gi = self.design.gates.len();
        self.design.gates.push(BitGate {
            op: BitOp::Nand,
            args: vec![a, b],
            name: format!("nand{}", gi),
            reset: None,
            cell: None,
        });
        self.new_bit(BitDriver::Gate(gi))
    }

    /// 或非门：常量折叠后写成 `BitOp::Nor`。
    /// NOR with constant folding.
    fn bnor(&mut self, a: usize, b: usize) -> usize {
        if let (Some(x), Some(y)) = (self.bit_const(a), self.bit_const(b)) {
            return self.const_bit(!(x || y));
        }
        if let Some(x) = self.bit_const(a) {
            return if x {
                self.const_bit(false)
            } else {
                self.bnot(b)
            };
        }
        if let Some(y) = self.bit_const(b) {
            return if y {
                self.const_bit(false)
            } else {
                self.bnot(a)
            };
        }
        if a == b {
            return self.bnot(a);
        }
        let gi = self.design.gates.len();
        self.design.gates.push(BitGate {
            op: BitOp::Nor,
            args: vec![a, b],
            name: format!("nor{}", gi),
            reset: None,
            cell: None,
        });
        self.new_bit(BitDriver::Gate(gi))
    }

    fn bmux(&mut self, sel: usize, a: usize, b: usize) -> usize {
        if let Some(s) = self.bit_const(sel) {
            return if s { a } else { b };
        }
        if a == b {
            return a;
        }
        let gi = self.design.gates.len();
        self.design.gates.push(BitGate {
            op: BitOp::Mux,
            args: vec![sel, a, b],
            name: format!("mux{}", gi),
            reset: None,
            cell: None,
        });
        self.new_bit(BitDriver::Gate(gi))
    }

    // ---------- 展开 ----------
    fn blast_word(&mut self, id: usize, width_hint: usize) -> Vec<usize> {
        if let Some(bits) = self.memo.get(&id) {
            return bits.clone();
        }
        let width = self.net.width_of(id).max(1);
        let driver = match self.net.values.get(id) {
            Some(v) => v.driver.clone(),
            None => {
                self.bag.error(
                    "E5000",
                    Span::synthetic(),
                    format!("位级展开遇到非法值 #{}", id),
                );
                return vec![self.const_bit(false); width_hint.max(1)];
            }
        };

        match driver {
            Driver::Input => {
                let bits: Vec<usize> = (0..width).map(|_| self.new_bit(BitDriver::Input)).collect();
                self.memo.insert(id, bits.clone());
                bits
            }
            Driver::Const(v) => {
                let bits = (0..width)
                    .map(|i| self.const_bit((v >> i) & 1 == 1))
                    .collect::<Vec<_>>();
                self.memo.insert(id, bits.clone());
                bits
            }
            Driver::Gate(gi) => self.blast_gate(id, gi, width),
        }
    }

    fn blast_gate(&mut self, id: usize, gi: usize, width: usize) -> Vec<usize> {
        let (op, args, gate_width, reset, cell) = {
            let g = &self.net.gates[gi];
            (
                g.op,
                g.args.clone(),
                g.width,
                g.reset.clone(),
                g.cell.clone(),
            )
        };

        if op == Op::Dff {
            return self.blast_dff(id, gi, width, &args, reset, cell.as_deref());
        }

        let arg_bits: Vec<Vec<usize>> = args.iter().map(|a| self.blast_word(*a, 1)).collect();
        let const_args: Vec<Option<u128>> = args.iter().map(|a| self.net.const_value(*a)).collect();
        let out = self.apply(
            op,
            &arg_bits,
            &const_args,
            gate_width.max(width),
            gi,
            cell.as_deref(),
        );
        self.memo.insert(id, out.clone());
        out
    }

    fn blast_dff(
        &mut self,
        id: usize,
        gi: usize,
        width: usize,
        args: &[usize],
        reset: Option<crate::ir::Reset>,
        cell: Option<&str>,
    ) -> Vec<usize> {
        // 先占位，保证 `q <= q` 这类自引用能正确回到寄存器输出。
        let mut out_bits = Vec::with_capacity(width);
        let mut gate_ids = Vec::with_capacity(width);
        for _ in 0..width {
            let gidx = self.design.gates.len();
            self.design.gates.push(BitGate {
                op: BitOp::Dff,
                args: Vec::new(),
                name: format!("dff_{}", gi),
                reset: None,
                cell: cell.map(str::to_string),
            });
            gate_ids.push(gidx);
            out_bits.push(self.new_bit(BitDriver::Gate(gidx)));
        }
        self.memo.insert(id, out_bits.clone());

        let d = args
            .first()
            .map(|a| self.blast_word(*a, width))
            .unwrap_or_default();
        let d = self.fit(d, width);
        let clk = args
            .get(1)
            .map(|a| self.blast_word(*a, 1))
            .unwrap_or_default();
        let clk_bit = clk
            .first()
            .copied()
            .unwrap_or_else(|| self.const_bit(false));

        let reset_info = reset.map(|r| {
            let sig = self.blast_word(r.signal, 1);
            let val = self.blast_word(r.value, width);
            (sig.first().copied(), self.fit(val, width), r.active_low)
        });

        for (i, gidx) in gate_ids.iter().enumerate() {
            self.design.gates[*gidx].args = vec![d[i], clk_bit];
            if let Some((Some(sig), ref vals, low)) = reset_info {
                self.design.gates[*gidx].reset = Some(BitReset {
                    signal: sig,
                    active_low: low,
                    value: vals[i],
                });
            }
        }
        out_bits
    }

    fn apply(
        &mut self,
        op: Op,
        args: &[Vec<usize>],
        const_args: &[Option<u128>],
        width: usize,
        gi: usize,
        cell: Option<&str>,
    ) -> Vec<usize> {
        // 显式标准单元实例：不做常量折叠，直接生成对应的位级门并保留单元 ID，
        // 映射阶段据此选择指定单元而不是按类型重新 pick。
        if let Some(cid) = cell {
            if let Some(bit_op) = direct_bit_op(op) {
                let arg1 = args.first().and_then(|a| a.first()).copied();
                let arg2 = args.get(1).and_then(|a| a.first()).copied();
                let arg3 = args.get(2).and_then(|a| a.first()).copied();
                let bit_args: Vec<usize> = match op {
                    Op::Not | Op::Buf => vec![arg1.unwrap_or_else(|| self.const_bit(false))],
                    Op::And | Op::Or | Op::Xor | Op::Nand | Op::Nor => {
                        let a = arg1.unwrap_or_else(|| self.const_bit(false));
                        let b = arg2.unwrap_or_else(|| self.const_bit(false));
                        vec![a, b]
                    }
                    Op::Mux => vec![
                        arg1.unwrap_or_else(|| self.const_bit(false)),
                        arg2.unwrap_or_else(|| self.const_bit(false)),
                        arg3.unwrap_or_else(|| self.const_bit(false)),
                    ],
                    _ => Vec::new(),
                };
                if bit_args.len() == bit_op_arity(bit_op) {
                    let bgi = self.design.gates.len();
                    self.design.gates.push(BitGate {
                        op: bit_op,
                        args: bit_args,
                        name: format!("{}_{}", cid, gi),
                        reset: None,
                        cell: Some(cid.to_string()),
                    });
                    return vec![self.new_bit(BitDriver::Gate(bgi))];
                }
            }
        }
        match op {
            Op::Not => {
                let a = &args[0];
                let out: Vec<usize> = a.iter().map(|x| self.bnot(*x)).collect();
                self.fit(out, width)
            }
            Op::Buf => self.fit(args[0].clone(), width),
            Op::And | Op::Or | Op::Xor | Op::Nand | Op::Nor => {
                let a = self.fit(args[0].clone(), width);
                let b = self.fit(args[1].clone(), width);
                (0..width)
                    .map(|i| match op {
                        Op::And => self.band(a[i], b[i]),
                        Op::Or => self.bor(a[i], b[i]),
                        Op::Xor => self.bxor(a[i], b[i]),
                        Op::Nand => self.bnand(a[i], b[i]),
                        Op::Nor => self.bnor(a[i], b[i]),
                        _ => unreachable!(),
                    })
                    .collect()
            }
            Op::Add => {
                let a = self.fit(args[0].clone(), width);
                let b = self.fit(args[1].clone(), width);
                self.add_bits(&a, &b, None, width)
            }
            Op::Sub => {
                let a = self.fit(args[0].clone(), width);
                let b = self.fit(args[1].clone(), width);
                self.sub_bits(&a, &b, width)
            }
            Op::Mul => {
                if width > 16 || args[0].len() > 16 || args[1].len() > 16 {
                    self.bag.error(
                        "E5003",
                        Span::synthetic(),
                        format!("乘法器位宽 {} 超过 MVP 上限 16", width),
                    );
                    return vec![self.const_bit(false); width];
                }
                let a = self.fit(args[0].clone(), width);
                let b = self.fit(args[1].clone(), width);
                self.mul_bits(&a, &b, width)
            }
            Op::Div | Op::Mod => {
                self.bag.error(
                    "E5001",
                    Span::synthetic(),
                    format!(
                        "{} 暂未纳入 MVP 单元库",
                        if op == Op::Div { "除法" } else { "取模" }
                    ),
                );
                vec![self.const_bit(false); width]
            }
            Op::Shl | Op::Shr => {
                let amount = match const_args.get(1).copied().flatten() {
                    Some(v) => v as usize,
                    None => {
                        self.bag
                            .error("E5002", Span::synthetic(), "移位量必须是常量");
                        return vec![self.const_bit(false); width];
                    }
                };
                let a = self.fit(args[0].clone(), width);
                (0..width)
                    .map(|i| {
                        let src = if op == Op::Shl {
                            i.checked_sub(amount)
                        } else {
                            i.checked_add(amount).filter(|s| *s < a.len())
                        };
                        src.map(|s| a[s]).unwrap_or_else(|| self.const_bit(false))
                    })
                    .collect()
            }
            Op::Eq | Op::Ne => {
                // 比较结果只有 1 位，但操作数必须按原始位宽对齐。
                let w = args[0].len().max(args[1].len()).max(1);
                let a = self.fit(args[0].clone(), w);
                let b = self.fit(args[1].clone(), w);
                let eq = self.eq_bits(&a, &b);
                if op == Op::Eq {
                    vec![eq]
                } else {
                    vec![self.bnot(eq)]
                }
            }
            Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let w = args[0].len().max(args[1].len()).max(1);
                let a = self.fit(args[0].clone(), w);
                let b = self.fit(args[1].clone(), w);
                let borrow_ab = self.borrow_bits(&a, &b, w);
                let borrow_ba = self.borrow_bits(&b, &a, w);
                let bit = match op {
                    Op::Lt => borrow_ab,
                    Op::Gt => borrow_ba,
                    Op::Le => self.bnot(borrow_ba),
                    _ => self.bnot(borrow_ab),
                };
                vec![bit]
            }
            Op::LogNot => {
                let a = self.reduce_or(&args[0]);
                vec![self.bnot(a)]
            }
            Op::LogAnd | Op::LogOr => {
                let a = self.reduce_or(&args[0]);
                let b = self.reduce_or(&args[1]);
                vec![if op == Op::LogAnd {
                    self.band(a, b)
                } else {
                    self.bor(a, b)
                }]
            }
            Op::Mux => {
                let sel = args[0]
                    .first()
                    .copied()
                    .unwrap_or_else(|| self.const_bit(false));
                let a = self.fit(args[1].clone(), width);
                let b = self.fit(args[2].clone(), width);
                (0..width).map(|i| self.bmux(sel, a[i], b[i])).collect()
            }
            Op::Concat => {
                // 字级 Concat 的高位在前；位级 LSB 在前，因此倒序拼接。
                let mut out = Vec::new();
                for part in args.iter().rev() {
                    out.extend(part.iter().copied());
                }
                self.fit(out, width)
            }
            Op::Slice(hi, lo) => {
                let base = &args[0];
                let mut out = Vec::new();
                for i in lo..=hi {
                    out.push(
                        base.get(i as usize)
                            .copied()
                            .unwrap_or_else(|| self.const_bit(false)),
                    );
                }
                out
            }
            Op::Dff => {
                // 已在 blast_dff 中处理。
                let _ = gi;
                vec![self.const_bit(false); width]
            }
        }
    }

    fn add_bits(
        &mut self,
        a: &[usize],
        b: &[usize],
        cin: Option<usize>,
        width: usize,
    ) -> Vec<usize> {
        let mut out = Vec::with_capacity(width);
        let mut carry = match cin {
            Some(c) => c,
            None => self.const_bit(false),
        };
        for i in 0..width {
            let ai = a.get(i).copied().unwrap_or_else(|| self.const_bit(false));
            let bi = b.get(i).copied().unwrap_or_else(|| self.const_bit(false));
            let t = self.bxor(ai, bi);
            let s = self.bxor(t, carry);
            let c1 = self.band(ai, bi);
            let c2 = self.band(carry, t);
            carry = self.bor(c1, c2);
            out.push(s);
        }
        out
    }

    fn sub_bits(&mut self, a: &[usize], b: &[usize], width: usize) -> Vec<usize> {
        let mut binv = Vec::with_capacity(width);
        for i in 0..width {
            let bi = match b.get(i).copied() {
                Some(x) => x,
                None => self.const_bit(false),
            };
            binv.push(self.bnot(bi));
        }
        let one = self.const_bit(true);
        self.add_bits(a, &binv, Some(one), width)
    }

    fn borrow_bits(&mut self, a: &[usize], b: &[usize], width: usize) -> usize {
        let mut borrow = self.const_bit(false);
        for i in 0..width {
            let ai = a.get(i).copied().unwrap_or_else(|| self.const_bit(false));
            let bi = b.get(i).copied().unwrap_or_else(|| self.const_bit(false));
            let x = self.bxor(ai, bi);
            let not_x = self.bnot(x);
            let not_a = self.bnot(ai);
            let t1 = self.band(not_a, bi);
            let t2 = self.band(not_x, borrow);
            borrow = self.bor(t1, t2);
        }
        borrow
    }

    fn eq_bits(&mut self, a: &[usize], b: &[usize]) -> usize {
        let w = a.len().max(b.len());
        let mut acc = self.const_bit(true);
        for i in 0..w {
            let ai = a.get(i).copied().unwrap_or_else(|| self.const_bit(false));
            let bi = b.get(i).copied().unwrap_or_else(|| self.const_bit(false));
            let x = self.bxor(ai, bi);
            let nx = self.bnot(x);
            acc = self.band(acc, nx);
        }
        acc
    }

    fn reduce_or(&mut self, bits: &[usize]) -> usize {
        if bits.is_empty() {
            return self.const_bit(false);
        }
        let mut acc = bits[0];
        for b in &bits[1..] {
            acc = self.bor(acc, *b);
        }
        acc
    }

    fn mul_bits(&mut self, a: &[usize], b: &[usize], width: usize) -> Vec<usize> {
        let zero = self.const_bit(false);
        let mut acc = vec![zero; width];
        for j in 0..b.len() {
            if j >= width {
                break;
            }
            let bj = b[j];
            let mut partial = vec![zero; width];
            for i in 0..a.len() {
                if i + j >= width {
                    break;
                }
                partial[i + j] = self.band(a[i], bj);
            }
            acc = self.add_bits(&acc, &partial, None, width);
        }
        acc
    }
}

/// 把可直接对应标准单元的逻辑运算映射成单个位级门。
/// Map a word-level op that corresponds to a single standard cell.
fn direct_bit_op(op: Op) -> Option<BitOp> {
    match op {
        Op::Not => Some(BitOp::Not),
        Op::Buf => Some(BitOp::Buf),
        Op::And => Some(BitOp::And),
        Op::Or => Some(BitOp::Or),
        Op::Xor => Some(BitOp::Xor),
        Op::Nand => Some(BitOp::Nand),
        Op::Nor => Some(BitOp::Nor),
        Op::Mux => Some(BitOp::Mux),
        _ => None,
    }
}

fn bit_op_arity(op: BitOp) -> usize {
    match op {
        BitOp::Not | BitOp::Buf => 1,
        BitOp::And | BitOp::Or | BitOp::Xor | BitOp::Nand | BitOp::Nor => 2,
        BitOp::Mux => 3,
        BitOp::Dff => 2,
    }
}
