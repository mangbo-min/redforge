//! 语义检查与网表生成。
//!
//! 覆盖 MVP 范围：
//! * 组合逻辑：assign、always @(*)、if/else、case、拼接、位选
//! * 时序逻辑：always @(posedge clk [or negedge rst]) → D 触发器
//! * 位宽推断、常量折叠、基本的多驱动与未定义检查
//! * 赋值右侧组合函数内联、标准单元（`cell`）实例化与 `@redstone(...)` 属性
//! * 编译期 `for` 展开在进入本阶段前由 `unroll` 完成
//!
//! Covers combinational functions, standard-cell instances and module
//! `@redstone(...)` attributes; compile-time `for` loops are unrolled first.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::ast::*;
use crate::diag::{DiagBag, Span};
use crate::ir::{Direction, Driver, Gate, Netlist, Op, PortInfo, Reset, Value};
use crate::options::parse_redstone_options;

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
        // 编译期 for 展开必须先于模块实例内联：展开后的语句/实例才能被统一加前缀。
        // Compile-time `for` unrolling must run before module inlining so that
        // generated statements and instances get the parent's instance prefix.
        let unrolled = crate::unroll::unroll_modules(modules, self.bag);
        let top_module = unrolled
            .iter()
            .find(|m| m.name == module.name)
            .unwrap_or(&unrolled[0]);
        let flat = crate::flatten::flatten(&unrolled, top_module, self.bag);
        Ctx::new(self.bag).run(&flat)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignalKind {
    Input,
    Output,
    Wire,
}

/// Unpacked array metadata. Element `slot` occupies bits
/// `slot * elem_width .. (slot + 1) * elem_width` in the flattened storage
/// value, and its user-visible index is `lo + slot`.
#[derive(Debug, Clone, Copy)]
struct ArrayInfo {
    lo: u32,
    hi: u32,
    elem_width: usize,
}

impl ArrayInfo {
    fn len(self) -> usize {
        (self.hi - self.lo + 1) as usize
    }

    fn index_at(self, slot: usize) -> u32 {
        self.lo + slot as u32
    }

    fn total_width(self) -> usize {
        self.elem_width * self.len()
    }
}

struct Ctx<'a> {
    bag: &'a mut DiagBag,
    values: Vec<Value>,
    gates: Vec<Gate>,
    env: HashMap<String, usize>,
    widths: HashMap<String, usize>,
    kinds: HashMap<String, SignalKind>,
    arrays: HashMap<String, ArrayInfo>,
    functions: HashMap<String, Function>,
    /// 函数调用期间的局部变量宽度表（与 `widths` 分开，避免污染模块命名空间）。
    /// Width table for inlined function locals, kept separate from module signals.
    local_widths: HashMap<String, usize>,
    /// 当前是否正在内联函数体（用于拒绝时序/非阻塞语句）。
    /// Whether we are currently lowering an inlined function body.
    in_function: bool,
    /// 函数调用栈，用于检测递归。
    /// Function call stack for recursion detection.
    call_stack: Vec<String>,
    /// 已实例化的标准单元实例名，用于检测重名。
    /// Instantiated standard-cell instance names for duplicate detection.
    instances: HashSet<String>,
    lib: crate::cells::Library,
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
            arrays: HashMap::new(),
            functions: HashMap::new(),
            local_widths: HashMap::new(),
            in_function: false,
            call_stack: Vec::new(),
            instances: HashSet::new(),
            lib: crate::cells::Library::embedded(),
            top: String::new(),
        }
    }

    fn run(mut self, module: &Module) -> Netlist {
        self.top = module.name.clone();
        for f in &module.functions {
            self.functions.insert(f.name.clone(), f.clone());
        }
        let options = parse_redstone_options(&module.attrs, self.bag);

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
                width,
                array,
                name,
                span,
                ..
            } = item
            {
                let w = range_width(*width);
                match array {
                    Some((a, b)) => self.declare_array(name, w, (*a, *b), *span),
                    None => self.declare(name, w, SignalKind::Wire, *span),
                }
            }
        }

        // 三、处理语句
        for item in &module.items {
            match item {
                Item::Wire {
                    array,
                    name,
                    init,
                    span,
                    ..
                } => {
                    if let Some(rhs) = init {
                        if array.is_some() {
                            self.bag.error(
                                "E3013",
                                *span,
                                format!("数组 `{}` 不支持整体初始化，请按元素赋值", name),
                            );
                            continue;
                        }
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
                Item::Cell {
                    ty,
                    name,
                    conns,
                    span,
                    ..
                } => {
                    self.lower_cell(ty, name, conns, *span);
                }
                Item::LoopVar { .. } | Item::For { .. } => {
                    // 循环声明与模块级 for 已由 unroll 消费；若仍出现说明是未展开的残留。
                    self.bag.error(
                        "E2016",
                        item_span(item),
                        "for 循环未能展开（可能嵌套在非法位置或不是常量边界）",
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
            options,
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

    /// 声明 unpacked 数组。数组在 IR 里压平成一条 `len * elem_width` 位的值，
    /// 读写下标由 elaborate 降级为 Slice / Eq / Mux / Concat，不新增 IR Op。
    fn declare_array(&mut self, name: &str, elem_width: usize, bounds: (u32, u32), span: Span) {
        if self.widths.contains_key(name) {
            self.bag
                .error("E3001", span, format!("重复声明 `{}`", name));
            return;
        }
        let lo = bounds.0.min(bounds.1);
        let hi = bounds.0.max(bounds.1);
        let len = hi as u64 - lo as u64 + 1;
        let total = len.saturating_mul(elem_width as u64);
        if total > 128 {
            self.bag.error(
                "E3013",
                span,
                format!(
                    "数组 `{}` 总位宽 {} 超过 128 位上限（元素 {} 位 × {} 项）",
                    name, total, elem_width, len
                ),
            );
            return;
        }
        let info = ArrayInfo { lo, hi, elem_width };
        let total = info.total_width();
        self.arrays.insert(name.to_string(), info);
        // `widths`/`kinds` 描述元素，整体存储宽度由 arrays + env 里的值表示。
        self.widths.insert(name.to_string(), elem_width);
        self.kinds.insert(name.to_string(), SignalKind::Wire);
        let v = self.new_value(total, Driver::Const(0), Some(name.to_string()));
        self.env.insert(name.to_string(), v);
    }

    fn array_at(&self, name: &str) -> Option<ArrayInfo> {
        self.arrays.get(name).copied()
    }

    fn storage_width(&self, name: &str) -> usize {
        match self.array_at(name) {
            Some(info) => info.total_width(),
            None => self.widths.get(name).copied().unwrap_or(1),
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
            cell: None,
        });
        self.new_value(width, Driver::Gate(gi), None)
    }

    /// 新建一个显式指定标准单元 ID 的门（`cell rs_nand2 u(...)`）。
    /// Create a gate bound to an explicit standard-cell ID.
    fn new_gate_cell(
        &mut self,
        op: Op,
        args: Vec<usize>,
        width: usize,
        name: impl Into<String>,
        cell: Option<String>,
        reset: Option<Reset>,
    ) -> usize {
        let gi = self.gates.len();
        self.gates.push(Gate {
            op,
            args,
            width: width.max(1),
            name: name.into(),
            reset,
            cell,
        });
        self.new_value(width, Driver::Gate(gi), None)
    }

    // ---------- 表达式 ----------
    fn lower(&mut self, e: &Expr, env: &HashMap<String, usize>) -> usize {
        match &e.kind {
            ExprKind::Ident(name) => {
                if let Some(info) = self.array_at(name) {
                    self.bag
                        .error("E3013", e.span, format!("数组 `{}` 必须通过下标访问", name));
                    return self.new_const(info.elem_width, 0);
                }
                match env.get(name).copied() {
                    Some(v) => v,
                    None => {
                        self.bag
                            .error("E3005", e.span, format!("未定义的信号 `{}`", name));
                        self.new_const(1, 0)
                    }
                }
            }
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
                if let Some(name) = base.as_ident() {
                    if let Some(info) = self.array_at(name) {
                        return self.lower_array_read(name, info, idx, env);
                    }
                }
                let bv = self.lower(base, env);
                let iv = self.lower(idx, env);
                let bw = self.width_of(bv);
                if let Some(i) = self.const_of(iv) {
                    let i = i as u32;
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
                    return self.new_gate(Op::Slice(i, i), vec![bv], 1, format!("bit{}", i));
                }
                // 动态位索引：逐位比较下标并用 Mux 选择；越界时返回 0。
                let key_w = self
                    .width_of(iv)
                    .max(1)
                    .max(bits_needed(bw.saturating_sub(1)));
                let bc = self.const_of(bv);
                let mut acc = self.new_const(1, 0);
                for bit in (0..bw).rev() {
                    let slice = match bc {
                        Some(c) => self.new_const(1, (c >> bit) & 1),
                        None => self.new_gate(
                            Op::Slice(bit as u32, bit as u32),
                            vec![bv],
                            1,
                            format!("bit{}", bit),
                        ),
                    };
                    let key = self.new_const(key_w, bit as u128);
                    let cond = self.eq_gate(iv, key, e.span);
                    acc = self.new_gate(Op::Mux, vec![cond, slice, acc], 1, "bitmux");
                }
                acc
            }
            ExprKind::Slice(base, hi, lo) => {
                let bv = self.lower(base, env);
                let bw = self.width_of(bv);
                let hv = self.lower(hi, env);
                let lv = self.lower(lo, env);
                let (Some(h), Some(l)) = (self.const_of(hv), self.const_of(lv)) else {
                    self.bag.error(
                        "E3002",
                        e.span,
                        "位选边界必须是常量表达式（循环变量会在展开阶段替换为常量）",
                    );
                    return self.new_const(1, 0);
                };
                let (mut hi, mut lo) = (h as u32, l as u32);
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
            ExprKind::Call(name, args) => self.lower_call(name, args, e.span, env),
        }
    }

    /// 内联组合函数调用：参数在调用方环境里求值，函数体在隔离的局部环境执行，
    /// 以函数名作为返回值变量。
    /// Inline a combinational function call with an isolated local environment.
    fn lower_call(
        &mut self,
        name: &str,
        args: &[Expr],
        span: Span,
        env: &HashMap<String, usize>,
    ) -> usize {
        let func = match self.functions.get(name).cloned() {
            Some(f) => f,
            None => {
                self.bag
                    .error("E3010", span, format!("未知函数 `{}`", name));
                return self.new_const(1, 0);
            }
        };
        if self.call_stack.iter().any(|n| n == name) {
            self.bag
                .error("E3011", span, format!("函数 `{}` 不支持递归调用", name));
            return self.new_const(range_width(func.ret_width), 0);
        }
        if args.len() != func.inputs.len() {
            self.bag.error(
                "E3012",
                span,
                format!(
                    "函数 `{}` 需要 {} 个参数，实际传入 {} 个",
                    name,
                    func.inputs.len(),
                    args.len()
                ),
            );
            return self.new_const(range_width(func.ret_width), 0);
        }
        // 参数在调用方环境求值，之后切换到函数私有环境。
        let mut arg_vals = Vec::with_capacity(args.len());
        for (param, arg) in func.inputs.iter().zip(args.iter()) {
            let v = self.lower(arg, env);
            let fitted = self.fit_width(v, param.bit_width(), arg.span);
            arg_vals.push(fitted);
        }

        let ret_w = range_width(func.ret_width);
        let mut local_env: HashMap<String, usize> = HashMap::new();
        let mut local_widths: HashMap<String, usize> = HashMap::new();
        local_widths.insert(func.name.clone(), ret_w);
        let ret_val = self.new_value(ret_w, Driver::Const(0), Some(format!("{}__ret", func.name)));
        local_env.insert(func.name.clone(), ret_val);
        for (param, val) in func.inputs.iter().zip(arg_vals) {
            if local_widths
                .insert(param.name.clone(), param.bit_width())
                .is_some()
            {
                self.bag.error(
                    "E3013",
                    param.span,
                    format!("函数 `{}` 的参数 `{}` 重复", name, param.name),
                );
            }
            local_env.insert(param.name.clone(), val);
        }

        // 收集函数体内的全部局部声明（函数作用域），分配独立值。
        let mut decls = Vec::new();
        collect_decls_block(&func.body, &mut decls);
        for (dname, dwidth, dspan) in decls {
            if local_widths.contains_key(&dname) {
                self.bag.error(
                    "E3013",
                    dspan,
                    format!("函数 `{}` 的局部变量 `{}` 与参数或返回值重名", name, dname),
                );
                continue;
            }
            let w = range_width(dwidth);
            local_widths.insert(dname.clone(), w);
            let v = self.new_value(
                w,
                Driver::Const(0),
                Some(format!("{}__{}", func.name, dname)),
            );
            local_env.insert(dname, v);
        }

        let saved_widths = std::mem::replace(&mut self.local_widths, local_widths);
        let saved_in_fn = std::mem::replace(&mut self.in_function, true);
        self.call_stack.push(name.to_string());
        self.exec_block(&func.body, &mut local_env);
        self.call_stack.pop();
        self.in_function = saved_in_fn;
        self.local_widths = saved_widths;

        let out = local_env
            .get(&func.name)
            .copied()
            .unwrap_or_else(|| self.new_const(ret_w, 0));
        self.fit_width(out, ret_w, span)
    }

    /// 实例化标准单元（`cell rs_nand2 u(.a(x), .b(y), .y(z));`）。
    /// 连接按单元库端口名校验，输出回写到调用方环境。
    /// Instantiate a standard cell from the embedded library.
    fn lower_cell(&mut self, ty: &str, name: &str, conns: &[(String, Expr)], span: Span) {
        let def = match self.lib.cells.iter().find(|c| c.id == ty).cloned() {
            Some(d) => d,
            None => {
                self.bag.error(
                    "E4100",
                    span,
                    format!("未知的模块或标准单元 `{}`（实例 `{}`）", ty, name),
                );
                return;
            }
        };
        if !self.instances.insert(name.to_string()) || self.widths.contains_key(name) {
            self.bag
                .error("E3001", span, format!("重复定义 `{}`", name));
            return;
        }
        let mut output_expr: Option<&Expr> = None;
        let mut seen_inputs: HashSet<String> = HashSet::new();
        let out_name = def.outputs[0].as_str();
        for (port, expr) in conns {
            if port == out_name {
                if output_expr.is_some() {
                    self.bag.error(
                        "E3022",
                        span,
                        format!("单元 `{}` 的输出端口 `{}` 重复连接", ty, port),
                    );
                }
                output_expr = Some(expr);
                continue;
            }
            if !def.inputs.iter().any(|p| p == port) {
                self.bag
                    .error("E3022", span, format!("单元 `{}` 没有端口 `{}`", ty, port));
            } else if !seen_inputs.insert(port.clone()) {
                self.bag.error(
                    "E3022",
                    span,
                    format!("单元 `{}` 的输入端口 `{}` 重复连接", ty, port),
                );
            }
        }
        let Some(out_expr) = output_expr else {
            self.bag.error(
                "E3021",
                span,
                format!("单元 `{}` 实例 `{}` 缺少输出连接 `.{}`", ty, name, out_name),
            );
            return;
        };
        let mut lowered: HashMap<&str, usize> = HashMap::new();
        let mut arg_vals: Vec<usize> = Vec::new();
        for pin in &def.inputs {
            let Some(expr) = conns.iter().find(|(p, _)| p == pin).map(|(_, e)| e) else {
                // rs_dff 的 rst 是可选异步复位端口，未连接即无复位。
                if def.kind == crate::cells::CellKind::Dff && pin == "rst" {
                    continue;
                }
                self.bag.error(
                    "E3021",
                    span,
                    format!("单元 `{}` 实例 `{}` 的输入端口 `{}` 未连接", ty, name, pin),
                );
                arg_vals.push(self.new_const(1, 0));
                continue;
            };
            let v = self.lower(expr, &self.env.clone());
            if self.width_of(v) != 1 {
                self.bag.error(
                    "E3023",
                    expr.span,
                    format!(
                        "标准单元 `{}` 的端口 `{}` 只接受 1 位信号（实际 {} 位）",
                        ty,
                        pin,
                        self.width_of(v)
                    ),
                );
            }
            lowered.insert(pin.as_str(), v);
            arg_vals.push(v);
        }

        let gname = format!("{}_{}", ty, name);
        let op = match def.kind {
            crate::cells::CellKind::Not => Op::Not,
            crate::cells::CellKind::Buf => Op::Buf,
            crate::cells::CellKind::And2 => Op::And,
            crate::cells::CellKind::Or2 => Op::Or,
            crate::cells::CellKind::Xor2 => Op::Xor,
            crate::cells::CellKind::Nand2 => Op::Nand,
            crate::cells::CellKind::Nor2 => Op::Nor,
            crate::cells::CellKind::Mux2 => Op::Mux,
            crate::cells::CellKind::Dff => Op::Dff,
        };
        let cell = Some(ty.to_string());
        let out_val = if def.kind == crate::cells::CellKind::Dff {
            let d = match lowered.get("d") {
                Some(v) => *v,
                None => arg_vals.first().copied().unwrap_or(0),
            };
            let clk = match lowered.get("clk") {
                Some(v) => *v,
                None => self.new_const(1, 0),
            };
            let reset = lowered.get("rst").map(|rst| Reset {
                signal: *rst,
                active_low: false,
                value: self.new_const(1, 0),
            });
            self.new_gate_cell(Op::Dff, vec![d, clk], 1, gname, cell, reset)
        } else {
            self.new_gate_cell(op, arg_vals, 1, gname, cell, None)
        };

        let mut env = self.env.clone();
        self.bind_lvalue(out_expr, out_val, span, &mut env);
        self.env = env;
    }

    /// 数组元素读取。槽位 `slot` 对应声明下标 `lo + slot`。
    /// 常量下标直接切位；动态下标降级成 Eq + Mux 选择链，越界返回 0。
    fn lower_array_read(
        &mut self,
        name: &str,
        info: ArrayInfo,
        idx: &Expr,
        env: &HashMap<String, usize>,
    ) -> usize {
        let w = info.elem_width;
        let bv = match env.get(name).copied() {
            Some(v) => v,
            None => {
                self.bag
                    .error("E3005", idx.span, format!("未定义的信号 `{}`", name));
                return self.new_const(w, 0);
            }
        };
        let iv = self.lower(idx, env);
        let bc = self.const_of(bv);
        if let Some(c) = self.const_of(iv) {
            if c < info.lo as u128 || c > info.hi as u128 {
                self.bag.warning(
                    "W3002",
                    idx.span,
                    format!(
                        "数组 `{}` 下标 {} 超出范围 [{}:{}]",
                        name, c, info.hi, info.lo
                    ),
                );
                return self.new_const(w, 0);
            }
            let slot = (c - info.lo as u128) as usize;
            let lo = (slot * w) as u32;
            let hi = ((slot + 1) * w - 1) as u32;
            if let Some(cv) = bc {
                return self.new_const(w, (cv >> lo) & mask(w));
            }
            return self.new_gate(
                Op::Slice(hi, lo),
                vec![bv],
                w,
                format!("{}_r{}", name, slot),
            );
        }
        let key_w = self.width_of(iv).max(1).max(bits_needed(info.hi as usize));
        let mut acc = self.new_const(w, 0);
        for slot in (0..info.len()).rev() {
            let lo = (slot * w) as u32;
            let hi = ((slot + 1) * w - 1) as u32;
            let el = match bc {
                Some(cv) => self.new_const(w, (cv >> lo) & mask(w)),
                None => self.new_gate(
                    Op::Slice(hi, lo),
                    vec![bv],
                    w,
                    format!("{}_r{}", name, slot),
                ),
            };
            let key = self.new_const(key_w, info.index_at(slot) as u128);
            let cond = self.eq_gate(iv, key, idx.span);
            acc = self.new_gate(Op::Mux, vec![cond, el, acc], w, format!("{}_rd", name));
        }
        acc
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

    /// 对位选常量边界求值：字面量、常量信号与由它们构成的算术/位运算表达式。
    /// Evaluate a constant slice bound expression.
    fn eval_bound(&self, e: &Expr, env: &HashMap<String, usize>) -> Option<u32> {
        match &e.kind {
            ExprKind::Int { value, .. } => Some(*value as u32),
            ExprKind::Ident(name) => {
                let id = *env.get(name)?;
                self.const_of(id).map(|v| v as u32)
            }
            ExprKind::Unary(op, inner) => {
                let v = self.eval_bound(inner, env)?;
                match op {
                    UnOp::Plus => Some(v),
                    UnOp::Neg => Some(0u32.wrapping_sub(v)),
                    UnOp::BitNot => Some(!v),
                    UnOp::LogNot => Some(u32::from(v == 0)),
                }
            }
            ExprKind::Binary(op, a, b) => {
                let x = self.eval_bound(a, env)? as u128;
                let y = self.eval_bound(b, env)? as u128;
                let r = match op {
                    BinOp::Add => x.checked_add(y)?,
                    BinOp::Sub => x.checked_sub(y)?,
                    BinOp::Mul => x.checked_mul(y)?,
                    BinOp::Div | BinOp::Mod if y == 0 => return None,
                    BinOp::Div => x / y,
                    BinOp::Mod => x % y,
                    BinOp::BitAnd => x & y,
                    BinOp::BitOr => x | y,
                    BinOp::BitXor => x ^ y,
                    BinOp::Shl => x.checked_shl(u32::try_from(y).ok()?)?,
                    BinOp::Shr => x.checked_shr(u32::try_from(y).ok()?)?,
                    BinOp::Eq => u128::from(x == y),
                    BinOp::Ne => u128::from(x != y),
                    BinOp::Lt => u128::from(x < y),
                    BinOp::Le => u128::from(x <= y),
                    BinOp::Gt => u128::from(x > y),
                    BinOp::Ge => u128::from(x >= y),
                    BinOp::LogAnd => u128::from(x != 0 && y != 0),
                    BinOp::LogOr => u128::from(x != 0 || y != 0),
                };
                Some(r as u32)
            }
            _ => None,
        }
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
                if self.array_at(name).is_some() {
                    self.bag
                        .error("E3013", span, format!("数组 `{}` 必须按元素下标赋值", name));
                    return;
                }
                if self.kinds.get(name) == Some(&SignalKind::Input) {
                    self.bag
                        .error("E3008", span, format!("不能对输入端口 `{}` 赋值", name));
                    return;
                }
                let width = match self
                    .widths
                    .get(name)
                    .or_else(|| self.local_widths.get(name))
                    .copied()
                {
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
                if let Some(name) = base.as_ident() {
                    let name = name.to_string();
                    if let Some(info) = self.array_at(&name) {
                        self.bind_array_lvalue(&name, info, idx, v, lhs.span, env);
                    } else {
                        let width = self.width_of_name(&name, lhs.span);
                        let old = env
                            .get(&name)
                            .copied()
                            .unwrap_or_else(|| self.new_const(width, 0));
                        let merged = self.write_bit_value(old, width, idx, v, lhs.span, env);
                        env.insert(name, merged);
                    }
                    return;
                }
                // 数组元素内部的位写：`mem[addr][bit] = value`。
                if let Some((name, info, arr_idx)) = self.array_element_index(base) {
                    let old_el = self.lower_array_read(&name, info, arr_idx, env);
                    let new_el =
                        self.write_bit_value(old_el, info.elem_width, idx, v, lhs.span, env);
                    self.bind_array_lvalue(&name, info, arr_idx, new_el, lhs.span, env);
                    return;
                }
                self.bag.error("E3009", span, "位选左值只能作用于信号名");
            }
            ExprKind::Slice(base, hi, lo) => {
                let (Some(hi), Some(lo)) = (self.eval_bound(hi, env), self.eval_bound(lo, env))
                else {
                    self.bag.error(
                        "E3002",
                        span,
                        "位选左值边界必须是常量表达式（循环变量会在展开阶段替换为常量）",
                    );
                    return;
                };
                if let Some(name) = base.as_ident() {
                    let name = name.to_string();
                    let width = self.width_of_name(&name, lhs.span);
                    let old = env
                        .get(&name)
                        .copied()
                        .unwrap_or_else(|| self.new_const(width, 0));
                    if let Some(merged) = self.write_slice_value(old, width, hi, lo, v, lhs.span) {
                        env.insert(name, merged);
                    }
                    return;
                }
                // 数组元素内部的位段写：`mem[addr][hi:lo] = value`。
                if let Some((name, info, arr_idx)) = self.array_element_index(base) {
                    let old_el = self.lower_array_read(&name, info, arr_idx, env);
                    let Some(new_el) =
                        self.write_slice_value(old_el, info.elem_width, hi, lo, v, lhs.span)
                    else {
                        return;
                    };
                    self.bind_array_lvalue(&name, info, arr_idx, new_el, lhs.span, env);
                    return;
                }
                self.bag.error("E3009", span, "位选左值只能作用于信号名");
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

    /// 数组元素写入：常量下标直接替换对应槽位；动态下标为每个槽位生成
    /// `Eq(addr, slot) ? new : old` 再拼接，越界地址自然保持原值（no-op）。
    fn bind_array_lvalue(
        &mut self,
        name: &str,
        info: ArrayInfo,
        idx: &Expr,
        v: usize,
        span: Span,
        env: &mut HashMap<String, usize>,
    ) {
        let total = info.total_width();
        let old = env
            .get(name)
            .copied()
            .unwrap_or_else(|| self.new_const(total, 0));
        let iv = self.lower(idx, env);
        let val = self.fit_width(v, info.elem_width, span);
        if let Some(c) = self.const_of(iv) {
            if c < info.lo as u128 || c > info.hi as u128 {
                self.bag.warning(
                    "W3002",
                    span,
                    format!(
                        "数组 `{}` 下标 {} 超出范围 [{}:{}]",
                        name, c, info.hi, info.lo
                    ),
                );
                return;
            }
            let slot = (c - info.lo as u128) as usize;
            let w = info.elem_width;
            let lo = (slot * w) as u32;
            let hi = ((slot + 1) * w - 1) as u32;
            let merged = self.replace_bits(old, hi, lo, val, total);
            env.insert(name.to_string(), merged);
            return;
        }
        let key_w = self.width_of(iv).max(1).max(bits_needed(info.hi as usize));
        let mut parts: Vec<usize> = Vec::with_capacity(info.len());
        for slot in (0..info.len()).rev() {
            let w = info.elem_width;
            let lo = (slot * w) as u32;
            let hi = ((slot + 1) * w - 1) as u32;
            let old_el = self.new_gate(
                Op::Slice(hi, lo),
                vec![old],
                w,
                format!("{}_old{}", name, slot),
            );
            let key = self.new_const(key_w, info.index_at(slot) as u128);
            let cond = self.eq_gate(iv, key, span);
            let new_el = self.new_gate(Op::Mux, vec![cond, val, old_el], w, format!("{}_wr", name));
            parts.push(new_el);
        }
        let merged = self.new_gate(Op::Concat, parts, total, format!("{}_next", name));
        env.insert(name.to_string(), merged);
    }

    /// 若 `base` 本身是数组元素访问（`mem[idx]`），返回数组名、元数据与下标表达式。
    fn array_element_index<'b>(&self, base: &'b Expr) -> Option<(String, ArrayInfo, &'b Expr)> {
        let ExprKind::Index(outer, arr_idx) = &base.kind else {
            return None;
        };
        let name = outer.as_ident()?;
        let info = self.array_at(name)?;
        Some((name.to_string(), info, arr_idx))
    }

    /// 打包向量单个位写入的纯值版本：返回更新后的向量值。
    /// 动态下标展开为逐位 `Mux` 选择；越界常量下标告警并保持原值。
    fn write_bit_value(
        &mut self,
        old: usize,
        width: usize,
        idx: &Expr,
        v: usize,
        span: Span,
        env: &HashMap<String, usize>,
    ) -> usize {
        let iv = self.lower(idx, env);
        let val = self.fit_width(v, 1, span);
        if let Some(c) = self.const_of(iv) {
            let i = c as u32;
            if i as usize >= width {
                self.bag.warning(
                    "W3002",
                    span,
                    format!("位索引 {} 超出声明的位宽 {}", i, width),
                );
                return old;
            }
            return self.replace_bits(old, i, i, val, width);
        }
        let key_w = self
            .width_of(iv)
            .max(1)
            .max(bits_needed(width.saturating_sub(1)));
        let mut parts: Vec<usize> = Vec::with_capacity(width);
        for bit in (0..width).rev() {
            let old_bit = self.new_gate(
                Op::Slice(bit as u32, bit as u32),
                vec![old],
                1,
                format!("bit{}", bit),
            );
            let key = self.new_const(key_w, bit as u128);
            let cond = self.eq_gate(iv, key, span);
            let new_bit = self.new_gate(Op::Mux, vec![cond, val, old_bit], 1, "bitwr");
            parts.push(new_bit);
        }
        self.new_gate(Op::Concat, parts, width, "bitnext")
    }

    /// 打包向量位段写入的纯值版本；越界时告警并返回 `None`。
    fn write_slice_value(
        &mut self,
        old: usize,
        width: usize,
        hi: u32,
        lo: u32,
        v: usize,
        span: Span,
    ) -> Option<usize> {
        let (hi, lo) = if hi < lo { (lo, hi) } else { (hi, lo) };
        if hi as usize >= width {
            self.bag
                .warning("W3002", span, format!("位选超出声明的位宽 {}", width));
            return None;
        }
        Some(self.replace_bits(old, hi, lo, v, width))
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
                Op::Slice((total - 1) as u32, hi + 1),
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
                if self.in_function
                    && matches!(
                        stmt,
                        Stmt::Assign {
                            nonblocking: true,
                            ..
                        }
                    )
                {
                    self.bag.error(
                        "E3014",
                        *span,
                        "函数只允许组合逻辑，不能使用非阻塞赋值 `<=`",
                    );
                    return;
                }
                let v = self.lower(rhs, env);
                self.bind_lvalue(lhs, v, *span, env);
            }
            Stmt::Block(b) => self.exec_block(b, env),
            Stmt::Empty => {}
            Stmt::For { span, .. } => {
                self.bag.error(
                    "E2016",
                    *span,
                    "for 循环未能展开（只能在常量边界的循环中使用）",
                );
            }
            Stmt::Decl { span, .. } => {
                if !self.in_function {
                    self.bag.error(
                        "E3006",
                        *span,
                        "局部声明只允许出现在 function 体内，always 块请直接使用模块级 wire/reg",
                    );
                }
            }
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
            // 数组目标必须为整块存储建 DFF（元素宽度 × 元素数），
            // 块内的动态写再通过 Mux 更新对应元素。
            let width = self.storage_width(name);
            let gi = self.gates.len();
            self.gates.push(Gate {
                op: Op::Dff,
                args: Vec::new(),
                width,
                name: format!("{}_dff", name),
                reset: None,
                cell: None,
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
            ExprKind::Ident(n) => match self.array_at(n) {
                Some(info) => info.elem_width,
                None => self.widths.get(n).copied().unwrap_or(1),
            },
            ExprKind::Int { width, .. } => (*width).max(1) as usize,
            ExprKind::Index(..) => 1,
            ExprKind::Slice(_, hi, lo) => {
                let h = literal_u32(hi).unwrap_or(0);
                let l = literal_u32(lo).unwrap_or(0);
                h.saturating_sub(l) as usize + 1
            }
            ExprKind::Concat(parts) => parts.iter().map(|p| self.expr_width(p)).sum(),
            _ => 1,
        }
    }
}

fn literal_u32(e: &Expr) -> Option<u32> {
    match &e.kind {
        ExprKind::Int { value, .. } => Some(*value as u32),
        ExprKind::Unary(UnOp::Plus, inner) => literal_u32(inner),
        ExprKind::Unary(UnOp::Neg, inner) => literal_u32(inner).map(|v| 0u32.wrapping_sub(v)),
        ExprKind::Binary(op, a, b) => {
            let x = literal_u32(a)? as u128;
            let y = literal_u32(b)? as u128;
            let v = match op {
                BinOp::Add => x.checked_add(y)?,
                BinOp::Sub => x.checked_sub(y)?,
                BinOp::Mul => x.checked_mul(y)?,
                _ => return None,
            };
            Some(v as u32)
        }
        _ => None,
    }
}

/// 函数体内收集到的局部声明：`(名称, 位宽范围, 定义位置)`。
/// Local declaration collected from a function body: `(name, width range, span)`.
type LocalDecl = (String, Option<(u32, u32)>, Span);

fn collect_decls_block(block: &Block, out: &mut Vec<LocalDecl>) {
    for s in &block.stmts {
        collect_decls_stmt(s, out);
    }
}

fn collect_decls_stmt(stmt: &Stmt, out: &mut Vec<LocalDecl>) {
    match stmt {
        Stmt::Decl { width, name, span } => out.push((name.clone(), *width, *span)),
        Stmt::If { then, els, .. } => {
            collect_decls_block(then, out);
            if let Some(e) = els {
                collect_decls_block(e, out);
            }
        }
        Stmt::Case { arms, .. } => {
            for a in arms {
                collect_decls_block(&a.body, out);
            }
        }
        Stmt::Block(b) => collect_decls_block(b, out),
        Stmt::For { body, .. } => collect_decls_block(body, out),
        Stmt::Assign { .. } | Stmt::Empty => {}
    }
}

fn item_span(item: &Item) -> Span {
    match item {
        Item::Wire { span, .. }
        | Item::Assign { span, .. }
        | Item::Always { span, .. }
        | Item::Cell { span, .. }
        | Item::LoopVar { span, .. }
        | Item::For { span, .. } => *span,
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
        Stmt::For { body, .. } => collect_assigned_block(body, out),
        Stmt::Decl { .. } | Stmt::Empty => {}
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

fn bits_needed(max_value: usize) -> usize {
    let v = max_value.min(u32::MAX as usize) as u32;
    (32 - v.leading_zeros()).max(1) as usize
}

fn mask(width: usize) -> u128 {
    if width >= 128 {
        u128::MAX
    } else {
        (1u128 << width) - 1
    }
}
