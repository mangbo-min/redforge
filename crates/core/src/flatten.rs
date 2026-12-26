//! 模块实例化：把子模块展开进父模块。
//!
//! DSL 的 `cell` 既用于标准单元，也用于模块实例。这里在语义分析前把
//! 「模块实例」内联成父模块的语句：
//!
//! * 子模块的每个端口生成一根实例私有 wire，宽度取子模块端口宽度；
//! * 输入端口在开头 `assign inst__port = 父表达式`；
//! * 输出端口在结尾 `assign 父左值 = inst__port`；
//! * 子模块内部信号统一加 `实例名__` 前缀，避免与父模块重名；
//! * 递归展开子模块里的模块实例，并用调用栈检测循环。
//!
//! 这样后续的位宽推断、DFF 识别、NAND 降级和物理后端都不需要知道模块层次。

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{DiagBag, Span};

/// 把 `top` 及其依赖的模块实例展开成一个扁平的模块。
pub fn flatten(modules: &[Module], top: &Module, bag: &mut DiagBag) -> Module {
    let mut stack = Vec::new();
    flatten_module(modules, top, &mut stack, bag)
}

fn find_module<'a>(modules: &'a [Module], name: &str) -> Option<&'a Module> {
    modules.iter().find(|m| m.name == name)
}

fn flatten_module(
    modules: &[Module],
    module: &Module,
    stack: &mut Vec<String>,
    bag: &mut DiagBag,
) -> Module {
    stack.push(module.name.clone());
    let mut items = Vec::new();
    let mut functions = module.functions.clone();
    for item in &module.items {
        if let Item::Cell {
            ty,
            name,
            conns,
            span,
            ..
        } = item
        {
            if let Some(child) = find_module(modules, ty) {
                if stack.iter().any(|name| name == ty) {
                    bag.error(
                        "E4101",
                        *span,
                        format!("模块实例化循环：{} → {}", stack.join(" → "), ty),
                    );
                    continue;
                }
                let flat = flatten_module(modules, child, stack, bag);
                let (child_items, child_fns) = inline_instance(&flat, name, conns, *span, bag);
                items.extend(child_items);
                functions.extend(child_fns);
                continue;
            }
        }
        items.push(item.clone());
    }
    stack.pop();

    Module {
        name: module.name.clone(),
        attrs: module.attrs.clone(),
        ports: module.ports.clone(),
        functions,
        items,
        span: module.span,
    }
}

fn inline_instance(
    child: &Module,
    instance: &str,
    conns: &[(String, Expr)],
    span: Span,
    bag: &mut DiagBag,
) -> (Vec<Item>, Vec<Function>) {
    let prefix = format!("{instance}__");
    let conn_map: HashMap<&str, &Expr> = conns
        .iter()
        .map(|(name, expr)| (name.as_str(), expr))
        .collect();

    // 检查连接里有没有子模块不存在的端口。
    for (name, _) in conns {
        if !child.ports.iter().any(|port| &port.name == name) {
            bag.error(
                "E4104",
                span,
                format!("模块 `{}` 没有端口 `{}`", child.name, name),
            );
        }
    }

    let mut subst: HashMap<String, Expr> = HashMap::new();
    let mut wires = Vec::new();
    let mut inputs = Vec::new();
    let mut outputs = Vec::new();

    for port in &child.ports {
        let wire_name = format!("{prefix}{}", port.name);
        let width = port.bit_width() as u32;
        let wire_expr = Expr::ident(wire_name.clone(), span);
        subst.insert(port.name.clone(), wire_expr.clone());
        wires.push(Item::Wire {
            width: Some((width - 1, 0)),
            array: None,
            name: wire_name,
            init: None,
            span,
        });

        match port.dir {
            Dir::Input => {
                let rhs = match conn_map.get(port.name.as_str()) {
                    Some(expr) => (*expr).clone(),
                    None => {
                        bag.error(
                            "E4103",
                            span,
                            format!(
                                "模块 `{}` 实例 `{}` 的输入端口 `{}` 未连接",
                                child.name, instance, port.name
                            ),
                        );
                        Expr {
                            kind: ExprKind::Int { width: 1, value: 0 },
                            span,
                        }
                    }
                };
                inputs.push(Item::Assign {
                    lhs: wire_expr,
                    rhs,
                    span,
                });
            }
            Dir::Output => {
                if let Some(expr) = conn_map.get(port.name.as_str()) {
                    outputs.push(Item::Assign {
                        lhs: (*expr).clone(),
                        rhs: wire_expr,
                        span,
                    });
                } else {
                    bag.error(
                        "E4103",
                        span,
                        format!(
                            "模块 `{}` 实例 `{}` 的输出端口 `{}` 未连接",
                            child.name, instance, port.name
                        ),
                    );
                }
            }
        }
    }

    let mut rewriter = Rewriter {
        subst,
        prefix: prefix.clone(),
        span,
        bag,
        locals: HashSet::new(),
    };

    let mut items = wires;
    items.extend(inputs);
    for item in &child.items {
        items.extend(rewriter.item(item));
    }
    items.extend(outputs);

    // 函数是模块作用域的：实例化后函数名与函数体内引用到的模块信号都要带前缀，
    // 形参、函数名返回值、局部变量保持原名（它们在调用点有独立的局部环境）。
    let mut functions = Vec::new();
    for f in &child.functions {
        let mut locals: HashSet<String> = HashSet::new();
        // 函数名本身是返回值变量，实例化后要随函数名一起加前缀。
        for p in &f.inputs {
            locals.insert(p.name.clone());
        }
        collect_decl_names_block(&f.body, &mut locals);
        let fn_rewriter = Rewriter {
            subst: HashMap::new(),
            prefix: prefix.clone(),
            span,
            bag: &mut *rewriter.bag,
            locals,
        };
        functions.push(Function {
            name: format!("{}{}", prefix, f.name),
            ret_width: f.ret_width,
            inputs: f.inputs.clone(),
            body: fn_rewriter.block(&f.body),
            span: f.span,
        });
    }
    (items, functions)
}

/// 收集函数体内声明的局部变量名（用于判断哪些标识符不加实例前缀）。
/// Collect names declared inside a function body (left unprefixed when inlining).
fn collect_decl_names_block(block: &Block, out: &mut HashSet<String>) {
    for stmt in &block.stmts {
        collect_decl_names_stmt(stmt, out);
    }
}

fn collect_decl_names_stmt(stmt: &Stmt, out: &mut HashSet<String>) {
    match stmt {
        Stmt::Decl { name, .. } => {
            out.insert(name.clone());
        }
        Stmt::If { then, els, .. } => {
            collect_decl_names_block(then, out);
            if let Some(e) = els {
                collect_decl_names_block(e, out);
            }
        }
        Stmt::Case { arms, .. } => {
            for arm in arms {
                collect_decl_names_block(&arm.body, out);
            }
        }
        Stmt::Block(b) => collect_decl_names_block(b, out),
        Stmt::For { body, .. } => collect_decl_names_block(body, out),
        Stmt::Assign { .. } | Stmt::Empty => {}
    }
}

struct Rewriter<'a> {
    subst: HashMap<String, Expr>,
    prefix: String,
    span: Span,
    bag: &'a mut DiagBag,
    /// Function-local identifiers that must not be prefixed.
    locals: HashSet<String>,
}

impl Rewriter<'_> {
    fn name(&self, name: &str) -> Expr {
        if self.locals.contains(name) {
            return Expr::ident(name, self.span);
        }
        match self.subst.get(name) {
            Some(expr) => expr.clone(),
            None => Expr::ident(format!("{}{}", self.prefix, name), self.span),
        }
    }

    fn expr(&self, expr: &Expr) -> Expr {
        let kind = match &expr.kind {
            ExprKind::Ident(name) => return self.name(name),
            ExprKind::Int { width, value } => ExprKind::Int {
                width: *width,
                value: *value,
            },
            ExprKind::Str(value) => ExprKind::Str(value.clone()),
            ExprKind::Unary(op, inner) => ExprKind::Unary(*op, Box::new(self.expr(inner))),
            ExprKind::Binary(op, left, right) => {
                ExprKind::Binary(*op, Box::new(self.expr(left)), Box::new(self.expr(right)))
            }
            ExprKind::Ternary(cond, yes, no) => ExprKind::Ternary(
                Box::new(self.expr(cond)),
                Box::new(self.expr(yes)),
                Box::new(self.expr(no)),
            ),
            ExprKind::Concat(parts) => {
                ExprKind::Concat(parts.iter().map(|part| self.expr(part)).collect())
            }
            ExprKind::Index(base, index) => {
                ExprKind::Index(Box::new(self.expr(base)), Box::new(self.expr(index)))
            }
            ExprKind::Slice(base, hi, lo) => ExprKind::Slice(
                Box::new(self.expr(base)),
                Box::new(self.expr(hi)),
                Box::new(self.expr(lo)),
            ),
            ExprKind::Call(name, args) => ExprKind::Call(
                // Functions are module-scoped; a child module's functions get the prefix.
                format!("{}{}", self.prefix, name),
                args.iter().map(|arg| self.expr(arg)).collect(),
            ),
        };
        Expr {
            kind,
            span: expr.span,
        }
    }

    fn block(&self, block: &Block) -> Block {
        Block {
            stmts: block.stmts.iter().map(|stmt| self.stmt(stmt)).collect(),
            span: block.span,
        }
    }

    fn stmt(&self, stmt: &Stmt) -> Stmt {
        match stmt {
            Stmt::Assign {
                lhs,
                rhs,
                nonblocking,
                span,
            } => Stmt::Assign {
                lhs: self.expr(lhs),
                rhs: self.expr(rhs),
                nonblocking: *nonblocking,
                span: *span,
            },
            Stmt::If {
                cond,
                then,
                els,
                span,
            } => Stmt::If {
                cond: self.expr(cond),
                then: self.block(then),
                els: els.as_ref().map(|block| self.block(block)),
                span: *span,
            },
            Stmt::Case { scrut, arms, span } => Stmt::Case {
                scrut: self.expr(scrut),
                arms: arms
                    .iter()
                    .map(|arm| CaseArm {
                        label: arm.label.as_ref().map(|label| self.expr(label)),
                        body: self.block(&arm.body),
                    })
                    .collect(),
                span: *span,
            },
            Stmt::Block(block) => Stmt::Block(self.block(block)),
            Stmt::Empty => Stmt::Empty,
            Stmt::For {
                init,
                cond,
                step,
                body,
                span,
            } => Stmt::For {
                init: (init.0.clone(), self.expr(&init.1)),
                cond: self.expr(cond),
                step: (step.0.clone(), self.expr(&step.1)),
                body: self.block(body),
                span: *span,
            },
            Stmt::Decl { width, name, span } => Stmt::Decl {
                width: *width,
                name: name.clone(),
                span: *span,
            },
        }
    }

    fn edge_name(&mut self, name: &str, span: Span) -> String {
        match self.subst.get(name) {
            Some(Expr {
                kind: ExprKind::Ident(real),
                ..
            }) => real.clone(),
            Some(_) => {
                self.bag.error(
                    "E4105",
                    span,
                    format!("敏感列表信号 `{}` 只能连接到标识符", name),
                );
                format!("{}{}", self.prefix, name)
            }
            None => format!("{}{}", self.prefix, name),
        }
    }

    fn item(&mut self, item: &Item) -> Vec<Item> {
        match item {
            Item::Wire {
                width,
                array,
                name,
                init,
                span,
            } => vec![Item::Wire {
                width: *width,
                array: *array,
                name: format!("{}{}", self.prefix, name),
                init: init.as_ref().map(|expr| self.expr(expr)),
                span: *span,
            }],
            Item::Assign { lhs, rhs, span } => vec![Item::Assign {
                lhs: self.expr(lhs),
                rhs: self.expr(rhs),
                span: *span,
            }],
            Item::Always { sens, body, span } => {
                let sens = match sens {
                    Sens::Comb => Sens::Comb,
                    Sens::Edges(edges) => Sens::Edges(
                        edges
                            .iter()
                            .map(|(edge, name)| (*edge, self.edge_name(name, *span)))
                            .collect(),
                    ),
                };
                vec![Item::Always {
                    sens,
                    body: self.block(body),
                    span: *span,
                }]
            }
            Item::Cell {
                ty,
                name,
                params,
                conns,
                span,
            } => vec![Item::Cell {
                ty: ty.clone(),
                name: format!("{}{}", self.prefix, name),
                params: params
                    .iter()
                    .map(|(key, value)| (key.clone(), self.expr(value)))
                    .collect(),
                conns: conns
                    .iter()
                    .map(|(key, value)| (key.clone(), self.expr(value)))
                    .collect(),
                span: *span,
            }],
            Item::LoopVar { names, span } => vec![Item::LoopVar {
                names: names.clone(),
                span: *span,
            }],
            Item::For {
                init,
                cond,
                step,
                body,
                span,
            } => vec![Item::For {
                init: (init.0.clone(), self.expr(&init.1)),
                cond: self.expr(cond),
                step: (step.0.clone(), self.expr(&step.1)),
                body: body.iter().flat_map(|i| self.item(i)).collect(),
                span: *span,
            }],
        }
    }
}

/// 收集模块实例引用的子模块名，供 Studio / CLI 展示依赖。
pub fn module_dependencies(modules: &[Module]) -> HashMap<String, Vec<String>> {
    let names: HashSet<&str> = modules.iter().map(|m| m.name.as_str()).collect();
    let mut deps = HashMap::new();
    for module in modules {
        let mut list = Vec::new();
        for item in &module.items {
            if let Item::Cell { ty, .. } = item {
                if names.contains(ty.as_str()) && !list.contains(ty) {
                    list.push(ty.clone());
                }
            }
        }
        deps.insert(module.name.clone(), list);
    }
    deps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile_source;

    fn compile(src: &str, top: &str) -> (crate::ir::Netlist, DiagBag) {
        let (modules, net, bag) = compile_source(src, Some(top));
        assert_eq!(modules.len(), 2);
        (net, bag)
    }

    #[test]
    fn inlines_a_child_module_and_preserves_widths() {
        let src = r#"
            module child(input [1:0] a, output [1:0] y) {
                assign y = a ^ 2'b01;
            }
            module top(input [1:0] p, output [1:0] q) {
                cell child u(.a(p), .y(q));
            }
        "#;
        let (net, bag) = compile(src, "top");
        assert!(!bag.has_errors(), "{:?}", bag.items);
        assert_eq!(net.name, "top");
        assert_eq!(net.input_count(), 1);
        assert_eq!(net.output_count(), 1);
        assert!(net.gate_count() > 0);
    }

    #[test]
    fn two_instances_do_not_collide() {
        let src = r#"
            module inv(input a, output y) { assign y = ~a; }
            module top(input a, input b, output x, output y) {
                cell inv u1(.a(a), .y(x));
                cell inv u2(.a(b), .y(y));
            }
        "#;
        let (net, bag) = compile(src, "top");
        assert!(!bag.has_errors(), "{:?}", bag.items);
        assert_eq!(net.input_count(), 2);
        assert_eq!(net.output_count(), 2);
    }

    #[test]
    fn reports_a_cycle_instead_of_recursing_forever() {
        let src = r#"
            module a(input x, output y) { cell b u(.p(x), .q(y)); }
            module b(input p, output q) { cell a u(.x(p), .y(q)); }
        "#;
        let (_, _, bag) = compile_source(src, Some("a"));
        assert!(bag.has_errors());
        assert!(
            bag.items.iter().any(|d| d.code == "E4101"),
            "{:?}",
            bag.items
        );
    }

    #[test]
    fn reports_unconnected_ports() {
        let src = r#"
            module child(input a, output y) { assign y = a; }
            module top(input p, output q) { cell child u(.y(q)); }
        "#;
        let (_, _, bag) = compile_source(src, Some("top"));
        assert!(bag.has_errors());
        assert!(
            bag.items.iter().any(|d| d.code == "E4103"),
            "{:?}",
            bag.items
        );
    }

    #[test]
    fn reports_unknown_ports() {
        let src = r#"
            module child(input a, output y) { assign y = a; }
            module top(input p, output q) { cell child u(.a(p), .y(q), .nope(p)); }
        "#;
        let (_, _, bag) = compile_source(src, Some("top"));
        assert!(bag.has_errors());
        assert!(
            bag.items.iter().any(|d| d.code == "E4104"),
            "{:?}",
            bag.items
        );
    }

    #[test]
    fn dependency_map_lists_module_instances() {
        let src = r#"
            module leaf(input a, output y) { assign y = a; }
            module mid(input a, output y) { cell leaf u(.a(a), .y(y)); }
            module top(input a, output y) { cell mid u(.a(a), .y(y)); }
        "#;
        let (modules, _, _) = compile_source(src, Some("top"));
        let deps = module_dependencies(&modules);
        assert_eq!(deps.get("top").unwrap(), &vec!["mid".to_string()]);
        assert_eq!(deps.get("mid").unwrap(), &vec!["leaf".to_string()]);
    }
}
