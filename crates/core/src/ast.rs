//! 抽象语法树。

use crate::diag::Span;

#[derive(Debug, Clone)]
pub struct Module {
    pub name: String,
    pub attrs: Vec<Attr>,
    pub ports: Vec<Port>,
    /// Module-scoped combinational functions (`function ... { ... }`).
    pub functions: Vec<Function>,
    pub items: Vec<Item>,
    pub span: Span,
}

/// 组合函数声明。语法：
/// `function [hi:lo] name(input [hi:lo] a, ...) { reg ...; ... name = expr; }`
///
/// 函数只做组合逻辑内联展开，不支持递归、时序语句或模块级函数。
/// Combinational function declaration; inlined at every call site.
#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    /// 返回值的位宽范围；缺省为 1 位。
    pub ret_width: Option<(u32, u32)>,
    pub inputs: Vec<Port>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct Attr {
    pub name: String,
    pub args: Vec<(String, Expr)>,
    pub span: Span,
}

impl Attr {
    pub fn arg_num(&self, key: &str) -> Option<u128> {
        self.args
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, e)| match &e.kind {
                ExprKind::Int { value, .. } => Some(*value),
                _ => None,
            })
    }

    pub fn arg_str(&self, key: &str) -> Option<&str> {
        self.args
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, e)| match &e.kind {
                ExprKind::Str(s) => Some(s.as_str()),
                _ => None,
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Input,
    Output,
}

#[derive(Debug, Clone)]
pub struct Port {
    pub dir: Dir,
    pub width: Option<(u32, u32)>,
    pub name: String,
    pub span: Span,
}

impl Port {
    pub fn bit_width(&self) -> usize {
        match self.width {
            Some((hi, lo)) => (hi as i64 - lo as i64 + 1).max(1) as usize,
            None => 1,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Item {
    Wire {
        width: Option<(u32, u32)>,
        /// Optional unpacked array bounds (for example `reg [7:0] mem [0:15];`).
        array: Option<(u32, u32)>,
        name: String,
        init: Option<Expr>,
        span: Span,
    },
    Assign {
        lhs: Expr,
        rhs: Expr,
        span: Span,
    },
    Always {
        sens: Sens,
        body: Block,
        span: Span,
    },
    Cell {
        ty: String,
        name: String,
        params: Vec<(String, Expr)>,
        conns: Vec<(String, Expr)>,
        span: Span,
    },
    /// Compile-time loop variable declaration (`integer i;` / `genvar i;`).
    /// Consumed by the unroll pass; never becomes a hardware signal.
    LoopVar {
        names: Vec<String>,
        span: Span,
    },
    /// Module-level generate-style loop: repeats `assets` for constant bounds.
    /// `for (i = 0; i < N; i = i + 1) { assign ...; cell ...; }`
    For {
        init: (String, Expr),
        cond: Expr,
        step: (String, Expr),
        body: Vec<Item>,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub enum Sens {
    Comb,
    Edges(Vec<(Edge, String)>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    Posedge,
    Negedge,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Assign {
        lhs: Expr,
        rhs: Expr,
        nonblocking: bool,
        span: Span,
    },
    If {
        cond: Expr,
        then: Block,
        els: Option<Block>,
        span: Span,
    },
    Case {
        scrut: Expr,
        arms: Vec<CaseArm>,
        span: Span,
    },
    Block(Block),
    Empty,
    /// Compile-time `for` loop inside a procedural block or function body.
    For {
        init: (String, Expr),
        cond: Expr,
        step: (String, Expr),
        body: Block,
        span: Span,
    },
    /// Local variable declaration; only legal at the top level of a function body.
    Decl {
        width: Option<(u32, u32)>,
        name: String,
        span: Span,
    },
}

#[derive(Debug, Clone)]
pub struct CaseArm {
    pub label: Option<Expr>,
    pub body: Block,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Ident(String),
    Int {
        width: u32,
        value: u128,
    },
    Str(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Concat(Vec<Expr>),
    Index(Box<Expr>, Box<Expr>),
    /// `base[hi:lo]`; bounds are constant expressions evaluated during elaboration.
    Slice(Box<Expr>, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    LogNot,
    BitNot,
    Neg,
    Plus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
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
}

impl BinOp {
    /// 结果位宽（按方案书 6.4 节）。
    pub fn result_width(self, a: usize, b: usize) -> usize {
        match self {
            BinOp::Add => a.max(b) + 1,
            BinOp::Sub => a.max(b),
            BinOp::Mul => a + b,
            BinOp::Div | BinOp::Mod => a.max(b),
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor => a.max(b),
            BinOp::Shl | BinOp::Shr => a,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => 1,
            BinOp::LogAnd | BinOp::LogOr => 1,
        }
    }
}

impl Expr {
    pub fn ident(name: impl Into<String>, span: Span) -> Expr {
        Expr {
            kind: ExprKind::Ident(name.into()),
            span,
        }
    }

    pub fn as_ident(&self) -> Option<&str> {
        match &self.kind {
            ExprKind::Ident(n) => Some(n.as_str()),
            _ => None,
        }
    }
}
