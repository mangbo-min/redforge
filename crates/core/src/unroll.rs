//! 编译期 `for` 循环展开。
//!
//! 展开发生在模块实例内联之前，覆盖三类位置：
//! * 模块级 generate 式循环（重复 `assign` / `cell` / `wire` / `always`）；
//! * `always` 过程块内的 `for`；
//! * 组合函数体内的 `for`。
//!
//! 循环边界、条件与步进必须是编译期常量表达式（可用 `integer` 声明的循环变量、
//! 整数字面量、算术与比较运算）。循环变量在一次 `for` 结束后不保留为硬件信号；
//! 模块级循环体内声明的 wire 与 `cell` 实例名会按迭代值加后缀，避免重名。
//! 单次 `for` 的展开次数上限为 [`MAX_UNROLL_ITERATIONS`]。
//!
//! Compile-time `for` unrolling for module-level generate loops, procedural
//! blocks and combinational function bodies. Bounds must be constant expressions.

use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::diag::{DiagBag, Span};

/// 单个 `for` 允许的最大展开次数。
/// Maximum number of iterations a single `for` loop may unroll to.
pub const MAX_UNROLL_ITERATIONS: usize = 4096;

/// `integer` 循环变量替换后的字面量位宽（与 Verilog `integer` 一致为 32 位）。
/// Bit width of the literal substituted for a loop variable (Verilog `integer` = 32).
const LOOP_LITERAL_WIDTH: u32 = 32;

/// 循环变量取值表。Key 是变量名，value 是当前迭代值。
type IntEnv = HashMap<String, u128>;
/// 模块级循环体内声明名的重命名表。
type Rename = HashMap<String, String>;

/// 展开所有模块（含其中的函数）里的编译期 `for` 循环。
/// Unroll compile-time `for` loops in every module and function.
pub fn unroll_modules(modules: &[Module], bag: &mut DiagBag) -> Vec<Module> {
    modules
        .iter()
        .map(|module| unroll_module(module, bag))
        .collect()
}

fn unroll_module(module: &Module, bag: &mut DiagBag) -> Module {
    let mut reserved: HashSet<String> = module.ports.iter().map(|p| p.name.clone()).collect();
    for item in &module.items {
        if let Item::Wire { name, .. } = item {
            reserved.insert(name.clone());
        }
    }

    let empty_ints = IntEnv::new();
    let empty_rename = Rename::new();
    let items = unroll_items(&module.items, &empty_ints, &empty_rename, &reserved, bag);

    let functions = module
        .functions
        .iter()
        .map(|f| {
            let mut fn_reserved = reserved.clone();
            fn_reserved.insert(f.name.clone());
            for p in &f.inputs {
                fn_reserved.insert(p.name.clone());
            }
            for s in &f.body.stmts {
                if let Stmt::Decl { name, .. } = s {
                    fn_reserved.insert(name.clone());
                }
            }
            let body = transform_block(&f.body, &empty_ints, &empty_rename, &fn_reserved, bag);
            Function {
                name: f.name.clone(),
                ret_width: f.ret_width,
                inputs: f.inputs.clone(),
                body,
                span: f.span,
            }
        })
        .collect();

    Module {
        name: module.name.clone(),
        attrs: module.attrs.clone(),
        ports: module.ports.clone(),
        functions,
        items,
        span: module.span,
    }
}

fn unroll_items(
    items: &[Item],
    ints: &IntEnv,
    rename: &Rename,
    reserved: &HashSet<String>,
    bag: &mut DiagBag,
) -> Vec<Item> {
    let mut out = Vec::new();
    for item in items {
        match item {
            Item::LoopVar { .. } => {}
            Item::For {
                init,
                cond,
                step,
                body,
                span,
            } => expand_item_for(
                init, cond, step, body, *span, ints, rename, reserved, bag, &mut out,
            ),
            Item::Wire {
                width,
                array,
                name,
                init,
                span,
            } => out.push(Item::Wire {
                width: *width,
                array: *array,
                name: rename_name(rename, name),
                init: init.as_ref().map(|e| subst_expr(e, ints, rename)),
                span: *span,
            }),
            Item::Assign { lhs, rhs, span } => out.push(Item::Assign {
                lhs: subst_expr(lhs, ints, rename),
                rhs: subst_expr(rhs, ints, rename),
                span: *span,
            }),
            Item::Always { sens, body, span } => out.push(Item::Always {
                sens: match sens {
                    Sens::Comb => Sens::Comb,
                    Sens::Edges(edges) => Sens::Edges(
                        edges
                            .iter()
                            .map(|(edge, name)| (*edge, rename_name(rename, name)))
                            .collect(),
                    ),
                },
                body: strip_decls_block(&transform_block(body, ints, rename, reserved, bag)),
                span: *span,
            }),
            Item::Cell {
                ty,
                name,
                params,
                conns,
                span,
            } => out.push(Item::Cell {
                ty: ty.clone(),
                name: rename_name(rename, name),
                params: params
                    .iter()
                    .map(|(k, v)| (k.clone(), subst_expr(v, ints, rename)))
                    .collect(),
                conns: conns
                    .iter()
                    .map(|(k, v)| (k.clone(), subst_expr(v, ints, rename)))
                    .collect(),
                span: *span,
            }),
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn expand_item_for(
    init: &(String, Expr),
    cond: &Expr,
    step: &(String, Expr),
    body: &[Item],
    span: Span,
    outer_ints: &IntEnv,
    outer_rename: &Rename,
    reserved: &HashSet<String>,
    bag: &mut DiagBag,
    out: &mut Vec<Item>,
) {
    let var = &init.0;
    if step.0 != *var {
        bag.error(
            "E2011",
            span,
            format!(
                "for 循环的步进必须更新同一个循环变量（初始化 `{}`，步进 `{}`）",
                var, step.0
            ),
        );
        return;
    }
    if reserved.contains(var) {
        bag.error(
            "E2012",
            span,
            format!("循环变量 `{}` 与已声明的信号/端口/函数重名", var),
        );
        return;
    }
    let start = match eval_const(&init.1, outer_ints) {
        Ok(v) => v,
        Err(msg) => {
            bag.error(
                "E2014",
                init.1.span,
                format!("for 循环初值不是常量：{}", msg),
            );
            return;
        }
    };
    let mut value = start;
    let mut count = 0usize;
    loop {
        let mut env = outer_ints.clone();
        env.insert(var.clone(), value);
        let go = match eval_const(cond, &env) {
            Ok(v) => v != 0,
            Err(msg) => {
                bag.error("E2014", cond.span, format!("for 循环条件不是常量：{}", msg));
                return;
            }
        };
        if !go {
            break;
        }
        if count >= MAX_UNROLL_ITERATIONS {
            bag.error(
                "E2013",
                span,
                format!(
                    "for 循环展开超过 {} 次上限（可能不会终止）",
                    MAX_UNROLL_ITERATIONS
                ),
            );
            return;
        }
        // 本层循环体内声明的 wire / cell 实例名按迭代值加后缀，避免重名。
        let mut rename = outer_rename.clone();
        for item in body {
            match item {
                Item::Wire { name, .. } => {
                    let base = outer_rename
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| name.clone());
                    rename.insert(name.clone(), format!("{}__{}_{}", base, var, value));
                }
                Item::Cell { name, .. } => {
                    let base = outer_rename
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| name.clone());
                    rename.insert(name.clone(), format!("{}__{}_{}", base, var, value));
                }
                _ => {}
            }
        }
        let expanded = unroll_items(body, &env, &rename, reserved, bag);
        out.extend(expanded);

        let next = match eval_const(&step.1, &env) {
            Ok(v) => v,
            Err(msg) => {
                bag.error(
                    "E2014",
                    step.1.span,
                    format!("for 循环步进不是常量：{}", msg),
                );
                return;
            }
        };
        if next == value {
            bag.error(
                "E2015",
                step.1.span,
                format!("for 循环步进没有改变循环变量 `{}`（恒为 {}）", var, value),
            );
            return;
        }
        value = next;
        count += 1;
    }
}

/// 展开过程块 / 函数体里的 `for` 并替换循环变量与重命名。
fn transform_block(
    block: &Block,
    ints: &IntEnv,
    rename: &Rename,
    reserved: &HashSet<String>,
    bag: &mut DiagBag,
) -> Block {
    let mut stmts = Vec::new();
    transform_stmts(&block.stmts, ints, rename, reserved, bag, &mut stmts);
    Block {
        stmts,
        span: block.span,
    }
}

fn transform_stmts(
    input: &[Stmt],
    ints: &IntEnv,
    rename: &Rename,
    reserved: &HashSet<String>,
    bag: &mut DiagBag,
    out: &mut Vec<Stmt>,
) {
    for stmt in input {
        match stmt {
            Stmt::Assign {
                lhs,
                rhs,
                nonblocking,
                span,
            } => out.push(Stmt::Assign {
                lhs: subst_expr(lhs, ints, rename),
                rhs: subst_expr(rhs, ints, rename),
                nonblocking: *nonblocking,
                span: *span,
            }),
            Stmt::If {
                cond,
                then,
                els,
                span,
            } => out.push(Stmt::If {
                cond: subst_expr(cond, ints, rename),
                then: transform_block(then, ints, rename, reserved, bag),
                els: els
                    .as_ref()
                    .map(|b| transform_block(b, ints, rename, reserved, bag)),
                span: *span,
            }),
            Stmt::Case { scrut, arms, span } => out.push(Stmt::Case {
                scrut: subst_expr(scrut, ints, rename),
                arms: arms
                    .iter()
                    .map(|arm| CaseArm {
                        label: arm.label.as_ref().map(|l| subst_expr(l, ints, rename)),
                        body: transform_block(&arm.body, ints, rename, reserved, bag),
                    })
                    .collect(),
                span: *span,
            }),
            Stmt::Block(b) => {
                out.push(Stmt::Block(transform_block(b, ints, rename, reserved, bag)))
            }
            Stmt::Empty => out.push(Stmt::Empty),
            Stmt::Decl { width, name, span } => out.push(Stmt::Decl {
                width: *width,
                name: name.clone(),
                span: *span,
            }),
            Stmt::For {
                init,
                cond,
                step,
                body,
                span,
            } => expand_stmt_for(
                init, cond, step, body, *span, ints, rename, reserved, bag, out,
            ),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn expand_stmt_for(
    init: &(String, Expr),
    cond: &Expr,
    step: &(String, Expr),
    body: &Block,
    span: Span,
    outer_ints: &IntEnv,
    rename: &Rename,
    reserved: &HashSet<String>,
    bag: &mut DiagBag,
    out: &mut Vec<Stmt>,
) {
    let var = &init.0;
    if step.0 != *var {
        bag.error(
            "E2011",
            span,
            format!(
                "for 循环的步进必须更新同一个循环变量（初始化 `{}`，步进 `{}`）",
                var, step.0
            ),
        );
        return;
    }
    if reserved.contains(var) {
        bag.error(
            "E2012",
            span,
            format!("循环变量 `{}` 与已声明的信号/端口/函数重名", var),
        );
        return;
    }
    let start = match eval_const(&init.1, outer_ints) {
        Ok(v) => v,
        Err(msg) => {
            bag.error(
                "E2014",
                init.1.span,
                format!("for 循环初值不是常量：{}", msg),
            );
            return;
        }
    };
    let mut value = start;
    let mut count = 0usize;
    loop {
        let mut env = outer_ints.clone();
        env.insert(var.clone(), value);
        let go = match eval_const(cond, &env) {
            Ok(v) => v != 0,
            Err(msg) => {
                bag.error("E2014", cond.span, format!("for 循环条件不是常量：{}", msg));
                return;
            }
        };
        if !go {
            break;
        }
        if count >= MAX_UNROLL_ITERATIONS {
            bag.error(
                "E2013",
                span,
                format!(
                    "for 循环展开超过 {} 次上限（可能不会终止）",
                    MAX_UNROLL_ITERATIONS
                ),
            );
            return;
        }
        transform_stmts(&body.stmts, &env, rename, reserved, bag, out);
        let next = match eval_const(&step.1, &env) {
            Ok(v) => v,
            Err(msg) => {
                bag.error(
                    "E2014",
                    step.1.span,
                    format!("for 循环步进不是常量：{}", msg),
                );
                return;
            }
        };
        if next == value {
            bag.error(
                "E2015",
                step.1.span,
                format!("for 循环步进没有改变循环变量 `{}`（恒为 {}）", var, value),
            );
            return;
        }
        value = next;
        count += 1;
    }
}

/// 去掉 always 过程块里未使用的 `integer i;` 等局部声明：循环变量已全部替换为常量。
/// Strip leftover loop-variable declarations from procedural always blocks.
fn strip_decls_block(block: &Block) -> Block {
    Block {
        stmts: block.stmts.iter().filter_map(strip_decls_stmt).collect(),
        span: block.span,
    }
}

fn strip_decls_stmt(stmt: &Stmt) -> Option<Stmt> {
    match stmt {
        Stmt::Decl { .. } => None,
        Stmt::Block(b) => Some(Stmt::Block(strip_decls_block(b))),
        Stmt::If {
            cond,
            then,
            els,
            span,
        } => Some(Stmt::If {
            cond: cond.clone(),
            then: strip_decls_block(then),
            els: els.as_ref().map(strip_decls_block),
            span: *span,
        }),
        Stmt::Case { scrut, arms, span } => Some(Stmt::Case {
            scrut: scrut.clone(),
            arms: arms
                .iter()
                .map(|a| CaseArm {
                    label: a.label.clone(),
                    body: strip_decls_block(&a.body),
                })
                .collect(),
            span: *span,
        }),
        other => Some(other.clone()),
    }
}

fn rename_name(rename: &Rename, name: &str) -> String {
    rename
        .get(name)
        .cloned()
        .unwrap_or_else(|| name.to_string())
}

/// 同时完成循环变量替换与声明名重命名；循环变量优先（它是值，不是名字）。
fn subst_expr(expr: &Expr, ints: &IntEnv, rename: &Rename) -> Expr {
    let kind = match &expr.kind {
        ExprKind::Ident(name) => match ints.get(name) {
            Some(v) => {
                return Expr {
                    kind: ExprKind::Int {
                        width: LOOP_LITERAL_WIDTH,
                        value: *v,
                    },
                    span: expr.span,
                };
            }
            None => ExprKind::Ident(rename_name(rename, name)),
        },
        ExprKind::Int { width, value } => ExprKind::Int {
            width: *width,
            value: *value,
        },
        ExprKind::Str(s) => ExprKind::Str(s.clone()),
        ExprKind::Unary(op, inner) => {
            ExprKind::Unary(*op, Box::new(subst_expr(inner, ints, rename)))
        }
        ExprKind::Binary(op, a, b) => ExprKind::Binary(
            *op,
            Box::new(subst_expr(a, ints, rename)),
            Box::new(subst_expr(b, ints, rename)),
        ),
        ExprKind::Ternary(c, a, b) => ExprKind::Ternary(
            Box::new(subst_expr(c, ints, rename)),
            Box::new(subst_expr(a, ints, rename)),
            Box::new(subst_expr(b, ints, rename)),
        ),
        ExprKind::Concat(parts) => {
            ExprKind::Concat(parts.iter().map(|p| subst_expr(p, ints, rename)).collect())
        }
        ExprKind::Index(base, idx) => ExprKind::Index(
            Box::new(subst_expr(base, ints, rename)),
            Box::new(subst_expr(idx, ints, rename)),
        ),
        ExprKind::Slice(base, hi, lo) => ExprKind::Slice(
            Box::new(subst_expr(base, ints, rename)),
            Box::new(subst_expr(hi, ints, rename)),
            Box::new(subst_expr(lo, ints, rename)),
        ),
        ExprKind::Call(name, args) => ExprKind::Call(
            name.clone(),
            args.iter().map(|a| subst_expr(a, ints, rename)).collect(),
        ),
    };
    Expr {
        kind,
        span: expr.span,
    }
}

/// 编译期常量求值：只接受字面量与循环变量参与的表达式。
/// Constant evaluator used for loop bounds, conditions and step expressions.
pub fn eval_const(expr: &Expr, ints: &IntEnv) -> Result<u128, String> {
    match &expr.kind {
        ExprKind::Int { value, .. } => Ok(*value),
        ExprKind::Ident(name) => ints
            .get(name)
            .copied()
            .ok_or_else(|| format!("`{}` 不是编译期常量", name)),
        ExprKind::Unary(op, inner) => {
            let v = eval_const(inner, ints)?;
            Ok(match op {
                UnOp::Plus => v,
                UnOp::Neg => 0u128.checked_sub(v).ok_or_else(|| "取负溢出".to_string())?,
                UnOp::BitNot => !v,
                UnOp::LogNot => u128::from(v == 0),
            })
        }
        ExprKind::Binary(op, a, b) => {
            let x = eval_const(a, ints)?;
            let y = eval_const(b, ints)?;
            let arith = |res: Option<u128>| res.ok_or_else(|| "常量算术溢出".to_string());
            Ok(match op {
                BinOp::Add => arith(x.checked_add(y))?,
                BinOp::Sub => arith(x.checked_sub(y))?,
                BinOp::Mul => arith(x.checked_mul(y))?,
                BinOp::Div => {
                    if y == 0 {
                        return Err("除数为 0".to_string());
                    }
                    x / y
                }
                BinOp::Mod => {
                    if y == 0 {
                        return Err("除数为 0".to_string());
                    }
                    x % y
                }
                BinOp::BitAnd => x & y,
                BinOp::BitOr => x | y,
                BinOp::BitXor => x ^ y,
                BinOp::Shl => {
                    let s = u32::try_from(y).map_err(|_| "移位量过大".to_string())?;
                    if s >= 128 {
                        return Err("移位量过大（上限 127）".to_string());
                    }
                    x << s
                }
                BinOp::Shr => {
                    let s = u32::try_from(y).map_err(|_| "移位量过大".to_string())?;
                    if s >= 128 {
                        return Err("移位量过大（上限 127）".to_string());
                    }
                    x >> s
                }
                BinOp::Eq => u128::from(x == y),
                BinOp::Ne => u128::from(x != y),
                BinOp::Lt => u128::from(x < y),
                BinOp::Le => u128::from(x <= y),
                BinOp::Gt => u128::from(x > y),
                BinOp::Ge => u128::from(x >= y),
                BinOp::LogAnd => u128::from(x != 0 && y != 0),
                BinOp::LogOr => u128::from(x != 0 || y != 0),
            })
        }
        ExprKind::Ternary(c, a, b) => {
            if eval_const(c, ints)? != 0 {
                eval_const(a, ints)
            } else {
                eval_const(b, ints)
            }
        }
        _ => Err("该表达式不能用于循环边界".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(src: &str) -> Result<u128, String> {
        let mut bag = DiagBag::default();
        let src = format!("module m(input i, output x) {{ {} }}", src);
        debug_assert!(!src.is_empty());
        let toks = crate::lexer::lex(&src, &mut bag);
        let modules = crate::parser::parse(toks, &mut bag);
        assert!(!modules.is_empty(), "{:?}", bag.items);
        let expr = match &modules[0].items[0] {
            Item::Wire { init: Some(e), .. } => e.clone(),
            _ => panic!("expected wire init"),
        };
        let mut ints = IntEnv::new();
        ints.insert("i".to_string(), 3);
        eval_const(&expr, &ints)
    }

    #[test]
    fn evaluates_basic_arithmetic() {
        assert_eq!(eval("wire x = i * 2 + 1;"), Ok(7));
        assert_eq!(eval("wire x = i < 4;"), Ok(1));
        assert_eq!(eval("wire x = (i << 2) | 1;"), Ok(13));
    }

    #[test]
    fn rejects_unknown_identifier() {
        assert!(eval("wire x = i + n;").is_err());
    }

    #[test]
    fn rejects_division_by_zero() {
        assert!(eval("wire x = i / 0;").is_err());
    }
}
