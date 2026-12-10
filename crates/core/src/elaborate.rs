//! 语义检查与网表生成。
//!
//! 覆盖 MVP 范围：
//! * 组合逻辑：assign、always @(*)、if/else、case、拼接、位选
//! * 时序逻辑：always @(posedge clk [or negedge rst]) → D 触发器
//! * 位宽推断、常量折叠、基本的多驱动与未定义检查
//!
//! 标准单元实例化（cell）与函数调用留给 M2。

use std::collections::{BTreeSet, HashMap};

use crate::ast::*;
use crate::diag::{DiagBag, Span};
use crate::ir::{Direction, Driver, Gate, Netlist, Op, PortInfo, Reset, Value};

pub struct Elaborator<'a> {
    bag: &'a mut DiagBag,
}

impl<'a> Elaborator<'a> {
    pub fn new(bag: &'a mut DiagBag) -> Self {
        Elaborator { bag }
    }

    pub fn elaborate(&mut self, modules: &[Module], top: Option<&str>) -> Netlist {
        if modules.is_empty() {
            self.bag.push(crate::diag::Diag::global_error(
                "E4000",
                "没有可综合的 module",
            ));
            return Netlist::default();
        }
        let module = match top {
            Some(name) => match modules.iter().find(|m| m.name == name) {
                Some(m) => m,
                None => {
                    self.bag.push(crate::diag::Diag::global_error(
                        "E4001",
                        format!("找不到顶层模块 `{}`", name),
                    ));
                    return Netlist::default();
                }
            },
            None => &modules[0],
        };
        let flat = crate::flatten::flatten(modules, module, self.bag);
        Ctx::new(self.bag).run(&flat)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignalKind {
    Input,
    Output,
    Wire,
}

struct Ctx<'a> {
    bag: &'a mut DiagBag,
    values: Vec<Value>,
    gates: Vec<Gate>,
    env: HashMap<String, usize>,
    widths: HashMap<String, usize>,
    kinds: HashMap<String, SignalKind>,
    top: String,
}

impl<'a> Ctx<'a> {
    fn new(bag: &'a mut DiagBag) -> Self {
        Ctx {
            bag,
            values: Vec::new(),
            gates: Vec::new(),
            env: HashMap::new(),
            widths: HashMap::new(),
            kinds: HashMap::new(),
            top: String::new(),
        }
    }

    fn run(mut self, module: &Module) -> Netlist {
        self.top = module.name.clone();

        // 一、声明所有端口
        for port in &module.ports {
            let width = port.bit_width();
            let kind = match port.dir {
                Dir::Input => SignalKind::Input,
                Dir::Output => SignalKind::Output,
            };
            self.declare(&port.name, width, kind, port.span);
            if kind == SignalKind::Input {
                let v = self.new_value(width, Driver::Input, Some(port.name.clone()));
                self.env.insert(port.name.clone(), v);
            }
        }

        // 二、声明所有 wire / reg（允许先用后声明）
        for item in &module.items {
            if let Item::Wire {
                width, name, span, ..
            } = item
            {
                let w = range_width(*width);
                self.declare(name, w, SignalKind::Wire, *span);
            }
        }

        // 三、处理语句
        for item in &module.items {
            match item {
                Item::Wire {
                    name, init, span, ..
                } => {
                    if let Some(rhs) = init {
                        let mut env = self.env.clone();
                        let v = self.lower(rhs, &env);
                        self.bind_lvalue(&Expr::ident(name.clone(), *span), v, *span, &mut env);
                        self.env = env;
                    }
                }
                Item::Assign { lhs, rhs, span } => {
                    let mut env = self.env.clone();
                    let v = self.lower(rhs, &env);
                    self.bind_lvalue(lhs, v, *span, &mut env);
                    self.env = env;
                }
                Item::Always { sens, body, span } => match sens {
                    Sens::Comb => {
                        let mut env = self.env.clone();
                        self.exec_block(body, &mut env);
                        self.env = env;
                    }
                    Sens::Edges(edges) => {
                        self.exec_clocked(edges, body, *span);
                    }
                },
                Item::Cell { ty, name, span, .. } => {
                    self.bag.error(
                        "E4100",
                        *span,
                        format!(
                            "标准单元 `{}` 实例 `{}` 尚未接入单元库（计划 M2）",
                            ty, name
                        ),
                    );
                }
            }
        }

        // 四、收集输出
        let mut ports = Vec::new();
        for port in &module.ports {
            let width = port.bit_width();
            if port.dir == Dir::Input {
                let v = self.env.get(&port.name).copied().unwrap_or(0);
                ports.push(PortInfo {
                    name: port.name.clone(),
                    dir: Direction::Input,
                    width,
                    value: v,
                });
            } else {
                let raw = match self.env.get(&port.name).copied() {
                    Some(v) => v,
                    None => {
                        self.bag.error(
                            "E3005",
                            port.span,
                            format!("输出 `{}` 没有被驱动", port.name),
                        );
                        self.new_const(width, 0)
                    }
                };
                let v = self.fit_width(raw, width, port.span);
                ports.push(PortInfo {
                    name: port.name.clone(),
                    dir: Direction::Output,
                    width,
                    value: v,
                });
            }
        }

        Netlist {
            name: module.name.clone(),
            ports,
            values: self.values,
            gates: self.gates,
        }
    }

    // ---------- 声明与构造 ----------
    fn declare(&mut self, name: &str, width: usize, kind: SignalKind, span: Span) {
        if self.widths.contains_key(name) {
            self.bag
                .error("E3001", span, format!("重复定义 `{}`", name));
            return;
        }
        self.widths.insert(name.to_string(), width);
        self.kinds.insert(name.to_string(), kind);
        if kind != SignalKind::Output {
            let v = self.new_value(width, Driver::Const(0), Some(name.to_string()));
            self.env.insert(name.to_string(), v);
        }
    }

    fn new_value(&mut self, width: usize, driver: Driver, name: Option<String>) -> usize {
        let id = self.values.len();
        self.values.push(Value {
            width: width.max(1),
            driver,
            name,
        });
        id
    }

    fn new_const(&mut self, width: usize, value: u128) -> usize {
        self.new_value(width, Driver::Const(value & mask(width)), None)
    }

    fn new_gate(
        &mut self,
        op: Op,
        args: Vec<usize>,
        width: usize,
        name: impl Into<String>,
    ) -> usize {
        let gi = self.gates.len();
        self.gates.push(Gate {
            op,
            args,
            width: width.max(1),
            name: name.into(),
            reset: None,
        });
        self.new_value(width, Driver::Gate(gi), None)
    }

    // ---------- 表达式 ----------
    fn lower(&mut self, e: &Expr, env: &HashMap<String, usize>) -> usize {
        match &e.kind {
            ExprKind::Ident(name) => match env.get(name).copied() {
                Some(v) => v,
                None => {
                    self.bag
                        .error("E3005", e.span, format!("未定义的信号 `{}`", name));
                    self.new_const(1, 0)
                }
            },
            ExprKind::Int { width, value } => self.new_const(*width as usize, *value),
            ExprKind::Str(_) => {
                self.bag
                    .error("E3007", e.span, "字符串不能出现在可综合表达式中");
                self.new_const(1, 0)
            }
            ExprKind::Unary(op, a) => {
                let av = self.lower(a, env);
                self.lower_unary(*op, av, e.span)
            }
            ExprKind::Binary(op, a, b) => {
                let av = self.lower(a, env);
                let bv = self.lower(b, env);
                self.lower_binary(*op, av, bv, e.span)
            }
            ExprKind::Ternary(c, a, b) => {
                let cv = self.lower(c, env);
                if let Some(cval) = self.const_of(cv) {
                    return if cval != 0 {
                        self.lower(a, env)
                    } else {
                        self.lower(b, env)
                    };
                }
                let av = self.lower(a, env);
                let bv = self.lower(b, env);
                let w = self.width_of(av).max(self.width_of(bv));
                let cb = self.as_bool(cv);
                self.new_gate(Op::Mux, vec![cb, av, bv], w, "mux")
            }
            ExprKind::Concat(parts) => {
                if parts.is_empty() {
                    self.bag.error("E3003", e.span, "空拼接 `{}`");
                    return self.new_const(1, 0);
                }
                let mut ids = Vec::new();
                let mut total = 0usize;
                for part in parts {
                    let v = self.lower(part, env);
                    total += self.width_of(v);
                    ids.push(v);
                }
                let all_const: Option<u128> = {
                    let mut acc = 0u128;
                    let mut ok = true;
                    for &v in &ids {
                        let w = self.width_of(v);
                        match self.const_of(v) {
                            Some(c) => acc = (acc << w) | (c & mask(w)),
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        Some(acc)
                    } else {
                        None
                    }
                };
                if let Some(c) = all_const {
                    return self.new_const(total, c);
                }
                self.new_gate(Op::Concat, ids, total, "concat")
            }
            ExprKind::Index(base, idx) => {
                let bv = self.lower(base, env);
                let iv = self.lower(idx, env);
                let i = match self.const_of(iv) {
                    Some(v) => v as u32,
                    None => {
                        self.bag.error("E3012", idx.span, "位索引必须是常量");
                        0
                    }
                };
                let bw = self.width_of(bv);
                if i as usize >= bw {
                    self.bag.warning(
                        "W3002",
                        e.span,
                        format!("位索引 {} 超出声明的位宽 {}", i, bw),
                    );
                    return self.new_const(1, 0);
                }
                if let Some(c) = self.const_of(bv) {
                    return self.new_const(1, (c >> i) & 1);
                }
                self.new_gate(Op::Slice(i, i), vec![bv], 1, format!("bit{}", i))
            }
            ExprKind::Slice(base, hi, lo) => {
                let bv = self.lower(base, env);
                let bw = self.width_of(bv);
                let (mut hi, mut lo) = (*hi, *lo);
                if hi < lo {
                    self.bag
                        .warning("W3003", e.span, "位选高低位颠倒，已自动交换");
                    std::mem::swap(&mut hi, &mut lo);
                }
                if hi as usize >= bw {
                    self.bag.warning(
                        "W3002",
                        e.span,
                        format!("位选 [{}:{}] 超出声明位宽 {}", hi, lo, bw),
                    );
                    return self.new_const((hi - lo + 1) as usize, 0);
                }
                let w = (hi - lo + 1) as usize;
                if let Some(c) = self.const_of(bv) {
                    return self.new_const(w, (c >> lo) & mask(w));
                }
                self.new_gate(
                    Op::Slice(hi, lo),
                    vec![bv],
                    w,
                    format!("slice_{}_{}", hi, lo),
                )
            }
            ExprKind::Call(name, _) => {
                self.bag.error(
                    "E3010",
                    e.span,
                    format!("未知函数 `{}`（MVP 暂不支持函数调用）", name),
                );
                self.new_const(1, 0)
            }
        }
    }

    fn lower_unary(&mut self, op: UnOp, av: usize, _span: Span) -> usize {
        let w = self.width_of(av);
        match op {
            UnOp::Plus => av,
            UnOp::LogNot => {
                if let Some(c) = self.const_of(av) {
                    return self.new_const(1, if c == 0 { 1 } else { 0 });
                }
                self.new_gate(Op::LogNot, vec![av], 1, "lognot")
            }
            UnOp::BitNot => {
                if let Some(c) = self.const_of(av) {
                    return self.new_const(w, !c & mask(w));
                }
                self.new_gate(Op::Not, vec![av], w, "not")
            }
            UnOp::Neg => {
                if let Some(c) = self.const_of(av) {
                    return self.new_const(w, 0u128.wrapping_sub(c) & mask(w));
                }
                let zero = self.new_const(w, 0);
                self.new_gate(Op::Sub, vec![zero, av], w, "neg")
            }
        }
    }

    fn lower_binary(&mut self, op: BinOp, av: usize, bv: usize, span: Span) -> usize {
        let wa = self.width_of(av);
        let wb = self.width_of(bv);
        let w = op.result_width(wa, wb);
        let ca = self.const_of(av);
        let cb = self.const_of(bv);
        if let (Some(a), Some(b)) = (ca, cb) {
            let val = match op {
                BinOp::Add => a.wrapping_add(b),
                BinOp::Sub => a.wrapping_sub(b),
                BinOp::Mul => a.wrapping_mul(b),
                BinOp::Div => match a.checked_div(b) {
                    Some(v) => v,
                    None => {
                        self.bag.warning("W3001", span, "除数为 0，结果按 0 处理");
                        0
                    }
                },
                BinOp::Mod => match a.checked_rem(b) {
                    Some(v) => v,
                    None => {
                        self.bag.warning("W3001", span, "除数为 0，结果按 0 处理");
                        0
                    }
                },
                BinOp::BitAnd => a & b,
                BinOp::BitOr => a | b,
                BinOp::BitXor => a ^ b,
                BinOp::Shl => a << (b.min(127) as u32),
                BinOp::Shr => a >> (b.min(127) as u32),
                BinOp::Eq => (a == b) as u128,
                BinOp::Ne => (a != b) as u128,
                BinOp::Lt => (a < b) as u128,
                BinOp::Le => (a <= b) as u128,
                BinOp::Gt => (a > b) as u128,
                BinOp::Ge => (a >= b) as u128,
                BinOp::LogAnd => (a != 0 && b != 0) as u128,
                BinOp::LogOr => (a != 0 || b != 0) as u128,
            };
            return self.new_const(w, val);
        }

        let (op, args, w) = match op {
            BinOp::LogAnd => {
                let ab = self.as_bool(av);
                let bb = self.as_bool(bv);
                (Op::LogAnd, vec![ab, bb], 1)
            }
            BinOp::LogOr => {
                let ab = self.as_bool(av);
                let bb = self.as_bool(bv);
                (Op::LogOr, vec![ab, bb], 1)
            }
            _ => {
                let ir_op = match op {
                    BinOp::Add => Op::Add,
                    BinOp::Sub => Op::Sub,
                    BinOp::Mul => Op::Mul,
                    BinOp::Div => Op::Div,
                    BinOp::Mod => Op::Mod,
                    BinOp::BitAnd => Op::And,
                    BinOp::BitOr => Op::Or,
                    BinOp::BitXor => Op::Xor,
                    BinOp::Shl => Op::Shl,
                    BinOp::Shr => Op::Shr,
                    BinOp::Eq => Op::Eq,
                    BinOp::Ne => Op::Ne,
                    BinOp::Lt => Op::Lt,
                    BinOp::Le => Op::Le,
                    BinOp::Gt => Op::Gt,
                    BinOp::Ge => Op::Ge,
                    BinOp::LogAnd | BinOp::LogOr => unreachable!(),
                };
                (ir_op, vec![av, bv], w)
            }
        };
        self.new_gate(op, args, w, op.name())
    }

    fn as_bool(&mut self, v: usize) -> usize {
        if self.width_of(v) == 1 {
            return v;
        }
        let w = self.width_of(v);
        let zero = self.new_const(w, 0);
        self.new_gate(Op::Ne, vec![v, zero], 1, "tobool")
    }

    fn eq_gate(&mut self, a: usize, b: usize, span: Span) -> usize {
        let w = self.width_of(a).max(self.width_of(b));
        let a = self.fit_width(a, w, span);
        let b = self.fit_width(b, w, span);
        if let (Some(x), Some(y)) = (self.const_of(a), self.const_of(b)) {
            return self.new_const(1, (x == y) as u128);
        }
        self.new_gate(Op::Eq, vec![a, b], 1, "eq")
    }

    // ---------- 赋值 ----------
    fn bind_lvalue(&mut self, lhs: &Expr, v: usize, span: Span, env: &mut HashMap<String, usize>) {
        match &lhs.kind {
            ExprKind::Ident(name) => {
                if self.kinds.get(name) == Some(&SignalKind::Input) {
                    self.bag
                        .error("E3008", span, format!("不能对输入端口 `{}` 赋值", name));
                    return;
                }
                let width = match self.widths.get(name).copied() {
                    Some(w) => w,
                    None => {
                        self.bag
                            .error("E3005", lhs.span, format!("未定义的信号 `{}`", name));
                        return;
                    }
                };
                let fitted = self.fit_width(v, width, lhs.span);
                if let Some(val) = self.values.get_mut(fitted) {
                    if val.name.is_none() {
                        val.name = Some(name.clone());
                    }
                }
                env.insert(name.clone(), fitted);
            }
            ExprKind::Index(base, idx) => {
                let name = match base.as_ident() {
                    Some(n) => n.to_string(),
                    None => {
                        self.bag.error("E3009", span, "位选左值只能作用于信号名");
                        return;
                    }
                };
                let i = match &idx.kind {
                    ExprKind::Int { value, .. } => *value as u32,
                    _ => {
                        self.bag.error("E3012", idx.span, "位索引必须是常量");
                        return;
                    }
                };
                let width = self.width_of_name(&name, span);
                if i as usize >= width {
                    self.bag.warning(
                        "W3002",
                        lhs.span,
                        format!("位索引 {} 超出声明的位宽 {}", i, width),
                    );
                    return;
                }
                let old = env
                    .get(&name)
                    .copied()
                    .unwrap_or_else(|| self.new_const(width, 0));
                let merged = self.replace_bits(old, i, i, v, width);
                env.insert(name, merged);
            }
            ExprKind::Slice(base, hi, lo) => {
                let name = match base.as_ident() {
                    Some(n) => n.to_string(),
                    None => {
                        self.bag.error("E3009", span, "位选左值只能作用于信号名");
                        return;
                    }
                };
                let (mut hi, mut lo) = (*hi, *lo);
                if hi < lo {
                    std::mem::swap(&mut hi, &mut lo);
                }
                let width = self.width_of_name(&name, span);
                if hi as usize >= width {
                    self.bag
                        .warning("W3002", lhs.span, format!("位选超出声明的位宽 {}", width));
                    return;
                }
                let old = env
                    .get(&name)
                    .copied()
                    .unwrap_or_else(|| self.new_const(width, 0));
                let merged = self.replace_bits(old, hi, lo, v, width);
                env.insert(name, merged);
            }
            ExprKind::Concat(parts) => {
                let total: usize = parts.iter().map(|p| self.expr_width(p)).sum();
                let mut rem = total;
                for part in parts {
                    let pw = self.expr_width(part);
                    rem -= pw;
                    let slice = self.new_gate(
                        Op::Slice((rem + pw - 1) as u32, rem as u32),
                        vec![v],
                        pw,
                        "split",
                    );
                    self.bind_lvalue(part, slice, span, env);
                }
            }
            _ => {
                self.bag.error("E3009", span, "非法的赋值目标");
            }
        }
    }

    fn width_of_name(&mut self, name: &str, span: Span) -> usize {
        match self.widths.get(name).copied() {
            Some(w) => w,
            None => {
                self.bag
                    .error("E3005", span, format!("未定义的信号 `{}`", name));
                1
            }
        }
    }

    fn replace_bits(&mut self, old: usize, hi: u32, lo: u32, new: usize, total: usize) -> usize {
        let mut parts: Vec<usize> = Vec::new();
        if (hi as usize) + 1 < total {
            parts.push(self.new_gate(
                Op::Slice(hi + 1, (total - 1) as u32),
                vec![old],
                total - (hi as usize) - 1,
                "hi",
            ));
        }
        parts.push(new);
        if lo > 0 {
            parts.push(self.new_gate(Op::Slice(lo - 1, 0), vec![old], lo as usize, "lo"));
        }
        if parts.len() == 1 {
            return parts[0];
        }
        self.new_gate(Op::Concat, parts, total, "rebuild")
    }

    fn fit_width(&mut self, v: usize, target: usize, span: Span) -> usize {
        let w = self.width_of(v);
        if w == target {
            return v;
        }
        if w < target {
            let zero = self.new_const(target - w, 0);
            return self.new_gate(Op::Concat, vec![zero, v], target, "zext");
        }
        // 加法/减法的最高位只是进位余量，截掉它不算信息丢失。
        let carry_only = w == target + 1
            && matches!(
                self.values.get(v).map(|x| &x.driver),
                Some(Driver::Gate(gi)) if matches!(self.gates[*gi].op, Op::Add | Op::Sub)
            );
        if !carry_only {
            self.bag.warning(
                "W3101",
                span,
                format!("赋值位宽 {} 超过目标位宽 {}，高位被截断", w, target),
            );
        }
        self.new_gate(Op::Slice((target - 1) as u32, 0), vec![v], target, "trunc")
    }

    // ---------- 语句 ----------
    fn exec_block(&mut self, block: &Block, env: &mut HashMap<String, usize>) {
        for stmt in &block.stmts {
            self.exec_stmt(stmt, env);
        }
    }

    fn exec_stmt(&mut self, stmt: &Stmt, env: &mut HashMap<String, usize>) {
        match stmt {
            Stmt::Assign { lhs, rhs, span, .. } => {
                let v = self.lower(rhs, env);
                self.bind_lvalue(lhs, v, *span, env);
            }
            Stmt::Block(b) => self.exec_block(b, env),
            Stmt::Empty => {}
            Stmt::If {
                cond,
                then,
                els,
                span,
            } => {
                let cv = self.lower(cond, env);
                let cb = self.as_bool(cv);
                let base = env.clone();
                let mut then_env = base.clone();
                self.exec_block(then, &mut then_env);
                let mut else_env = base.clone();
                if let Some(e) = els {
                    self.exec_block(e, &mut else_env);
                }
                *env = self.merge_mux(cb, &then_env, &else_env, *span);
            }
            Stmt::Case { scrut, arms, span } => {
                let sv = self.lower(scrut, env);
                let base = env.clone();
                let mut acc = base.clone();
                for arm in arms.iter().rev() {
                    let mut arm_env = base.clone();
                    self.exec_block(&arm.body, &mut arm_env);
                    match &arm.label {
                        None => acc = arm_env,
                        Some(label) => {
                            let lv = self.lower(label, env);
                            let eq = self.eq_gate(sv, lv, *span);
                            acc = self.merge_mux(eq, &arm_env, &acc, *span);
                        }
                    }
                }
                *env = acc;
            }
        }
    }

    fn merge_mux(
        &mut self,
        cond: usize,
        a: &HashMap<String, usize>,
        b: &HashMap<String, usize>,
        _span: Span,
    ) -> HashMap<String, usize> {
        let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
        let mut out = HashMap::new();
        for k in keys {
            let va = a.get(k).copied();
            let vb = b.get(k).copied();
            let id = match (va, vb) {
                (Some(x), Some(y)) if x == y => x,
                (Some(x), Some(y)) => {
                    let w = self.width_of(x).max(self.width_of(y));
                    self.new_gate(Op::Mux, vec![cond, x, y], w, format!("mux_{}", k))
                }
                (Some(x), None) => x,
                (None, Some(y)) => y,
                (None, None) => continue,
            };
            out.insert(k.clone(), id);
        }
        out
    }

    // ---------- 时序 ----------
    fn exec_clocked(&mut self, edges: &[(Edge, String)], body: &Block, span: Span) {
        let mut clk: Option<usize> = None;
        let mut rst_name: Option<(String, bool)> = None;
        for (edge, name) in edges {
            match edge {
                Edge::Posedge => {
                    if clk.is_none() {
                        clk = self.env.get(name).copied();
                    }
                }
                Edge::Negedge => {
                    rst_name = Some((name.clone(), true));
                }
            }
        }
        let clk = match clk {
            Some(c) => c,
            None => {
                self.bag
                    .error("E4002", span, "时序 always 缺少 posedge 时钟");
                return;
            }
        };

        let mut targets: Vec<String> = Vec::new();
        collect_assigned_block(body, &mut targets);
        targets.retain(|n| self.widths.contains_key(n));

        // 先为每个目标建立 DFF 占位值，使 `state <= state` 这类自引用读到寄存器输出。
        let mut placeholders: Vec<(String, usize, usize)> = Vec::new(); // (name, width, gate_idx)
        for name in &targets {
            let width = self.widths[name];
            let gi = self.gates.len();
            self.gates.push(Gate {
                op: Op::Dff,
                args: Vec::new(),
                width,
                name: format!("{}_dff", name),
                reset: None,
            });
            let vid = self.new_value(width, Driver::Gate(gi), Some(format!("{}_q", name)));
            self.env.insert(name.clone(), vid);
            placeholders.push((name.clone(), width, gi));
        }

        let base = self.env.clone();
        let mut work = base.clone();
        let mut rst_env: Option<HashMap<String, usize>> = None;
        let mut rst_sig: Option<(usize, bool)> = None;

        // 复位模式：always @(posedge clk or negedge rst_n) if (!rst_n) {...} else {...}
        if let Some((rst, active_low)) = rst_name {
            if let Some(Stmt::If {
                cond,
                then,
                els: Some(els),
                ..
            }) = body.stmts.first()
            {
                if cond_targets_reset(cond, &rst) {
                    if let Some(rv) = self.env.get(&rst).copied() {
                        let mut re = base.clone();
                        self.exec_block(then, &mut re);
                        rst_env = Some(re);
                        rst_sig = Some((rv, active_low));
                        work = base.clone();
                        self.exec_block(els, &mut work);
                    }
                }
            }
        }

        if rst_env.is_none() {
            work = base.clone();
            self.exec_block(body, &mut work);
        }

        for (name, width, gi) in placeholders {
            let d = work
                .get(&name)
                .copied()
                .unwrap_or_else(|| self.new_const(width, 0));
            let d = self.fit_width(d, width, span);
            let reset = match (&rst_sig, &rst_env) {
                (Some((sig, low)), Some(re)) => re.get(&name).map(|rv| Reset {
                    signal: *sig,
                    active_low: *low,
                    value: *rv,
                }),
                _ => None,
            };
            self.gates[gi].args = vec![d, clk];
            self.gates[gi].reset = reset;
        }
    }

    // ---------- 小工具 ----------
    fn width_of(&self, id: usize) -> usize {
        self.values.get(id).map(|v| v.width).unwrap_or(1)
    }

    fn const_of(&self, id: usize) -> Option<u128> {
        match self.values.get(id)?.driver {
            Driver::Const(v) => Some(v),
            _ => None,
        }
    }

    fn expr_width(&self, e: &Expr) -> usize {
        match &e.kind {
            ExprKind::Ident(n) => self.widths.get(n).copied().unwrap_or(1),
            ExprKind::Int { width, .. } => (*width).max(1) as usize,
            ExprKind::Index(..) => 1,
            ExprKind::Slice(_, hi, lo) => (*hi as usize).saturating_sub(*lo as usize) + 1,
            ExprKind::Concat(parts) => parts.iter().map(|p| self.expr_width(p)).sum(),
            _ => 1,
        }
    }
}

fn collect_assigned_block(block: &Block, out: &mut Vec<String>) {
    for s in &block.stmts {
        collect_assigned_stmt(s, out);
    }
}

fn collect_lvalue_names(lhs: &Expr, out: &mut Vec<String>) {
    match &lhs.kind {
        ExprKind::Ident(n) => {
            if !out.iter().any(|x| x == n) {
                out.push(n.clone());
            }
        }
        ExprKind::Index(base, _) | ExprKind::Slice(base, _, _) => collect_lvalue_names(base, out),
        ExprKind::Concat(parts) => {
            for p in parts {
                collect_lvalue_names(p, out);
            }
        }
        _ => {}
    }
}

fn collect_assigned_stmt(stmt: &Stmt, out: &mut Vec<String>) {
    match stmt {
        Stmt::Assign { lhs, .. } => {
            collect_lvalue_names(lhs, out);
        }
        Stmt::If { then, els, .. } => {
            collect_assigned_block(then, out);
            if let Some(e) = els {
                collect_assigned_block(e, out);
            }
        }
        Stmt::Case { arms, .. } => {
            for a in arms {
                collect_assigned_block(&a.body, out);
            }
        }
        Stmt::Block(b) => collect_assigned_block(b, out),
        Stmt::Empty => {}
    }
}

fn cond_targets_reset(cond: &Expr, rst: &str) -> bool {
    match &cond.kind {
        ExprKind::Ident(n) => n == rst,
        ExprKind::Unary(UnOp::LogNot, inner) => {
            matches!(&inner.kind, ExprKind::Ident(n) if n.as_str() == rst)
        }
        _ => false,
    }
}

fn range_width(r: Option<(u32, u32)>) -> usize {
    match r {
        Some((hi, lo)) => {
            let w = hi as i64 - lo as i64 + 1;
            if w <= 0 {
                1
            } else {
                w as usize
            }
        }
        None => 1,
    }
}

fn mask(width: usize) -> u128 {
    if width >= 128 {
        u128::MAX
    } else {
        (1u128 << width) - 1
    }
}
