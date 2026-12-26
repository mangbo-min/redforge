//! 递归下降语法分析。

use crate::ast::*;
use crate::diag::{DiagBag, Span};
use crate::lexer::{Kw, TokKind, Token};

pub fn parse(tokens: Vec<Token>, bag: &mut DiagBag) -> Vec<Module> {
    Parser {
        toks: tokens,
        pos: 0,
        bag,
    }
    .parse_modules()
}

struct Parser<'a> {
    toks: Vec<Token>,
    pos: usize,
    bag: &'a mut DiagBag,
}

/// `for` 头：`(循环变量, 初值)`、条件、`(步进变量, 步进式)`。
/// Parsed `for` header: init, condition and step.
type ForHeader = ((String, Expr), Expr, (String, Expr));

impl<'a> Parser<'a> {
    // ---------- 基础访问 ----------
    fn cur(&self) -> &Token {
        let i = self.pos.min(self.toks.len().saturating_sub(1));
        &self.toks[i]
    }

    fn span(&self) -> Span {
        self.cur().span
    }

    fn at_eof(&self) -> bool {
        matches!(self.cur().kind, TokKind::Eof)
    }

    fn at_kw(&self, k: Kw) -> bool {
        matches!(self.cur().kind, TokKind::Kw(x) if x == k)
    }

    fn at_punct(&self, p: &str) -> bool {
        matches!(&self.cur().kind, TokKind::Punct(x) if *x == p)
    }

    fn bump(&mut self) -> Token {
        let t = self.cur().clone();
        if !matches!(t.kind, TokKind::Eof) {
            self.pos += 1;
        }
        t
    }

    fn eat_kw(&mut self, k: Kw) -> bool {
        if self.at_kw(k) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn eat_punct(&mut self, p: &str) -> bool {
        if self.at_punct(p) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_punct(&mut self, p: &str) -> bool {
        if self.eat_punct(p) {
            true
        } else {
            let span = self.span();
            let got = self.cur().kind.describe();
            self.bag
                .error("E2002", span, format!("期望 `{}`，实际为 {}", p, got));
            false
        }
    }

    fn expect_kw(&mut self, k: Kw) -> bool {
        if self.eat_kw(k) {
            true
        } else {
            let span = self.span();
            let got = self.cur().kind.describe();
            self.bag.error(
                "E2002",
                span,
                format!("期望 `{}`，实际为 {}", k.as_str(), got),
            );
            false
        }
    }

    fn expect_ident(&mut self) -> Option<String> {
        match self.cur().kind.clone() {
            TokKind::Ident(s) => {
                self.bump();
                Some(s)
            }
            _ => {
                let span = self.span();
                let got = self.cur().kind.describe();
                self.bag
                    .error("E2002", span, format!("期望标识符，实际为 {}", got));
                None
            }
        }
    }

    fn expect_u32(&mut self) -> Option<u32> {
        match self.cur().kind.clone() {
            TokKind::Int { value, .. } => {
                self.bump();
                Some(value as u32)
            }
            _ => {
                let span = self.span();
                self.bag.error("E2004", span, "此处需要常量整数");
                None
            }
        }
    }

    fn error_here(&mut self, code: &'static str, msg: impl Into<String>) {
        let span = self.span();
        self.bag.error(code, span, msg);
    }

    // ---------- 顶层 ----------
    fn parse_modules(&mut self) -> Vec<Module> {
        let mut out = Vec::new();
        while !self.at_eof() {
            if self.at_punct("@") || self.at_kw(Kw::Module) {
                if let Some(m) = self.parse_module() {
                    out.push(m);
                }
            } else {
                self.error_here("E2001", "期望 `module` 定义");
                // 跳到下一个 module 或 @
                while !self.at_eof() && !self.at_kw(Kw::Module) && !self.at_punct("@") {
                    self.bump();
                }
            }
        }
        out
    }

    fn parse_module(&mut self) -> Option<Module> {
        let span = self.span();
        let attrs = self.parse_attrs();
        if !self.expect_kw(Kw::Module) {
            return None;
        }
        let name = self.expect_ident()?;
        self.expect_punct("(");
        let mut ports = Vec::new();
        if !self.at_punct(")") {
            loop {
                if let Some(p) = self.parse_port() {
                    ports.push(p);
                }
                if !self.eat_punct(",") {
                    break;
                }
            }
        }
        self.expect_punct(")");
        self.expect_punct("{");

        let mut items = Vec::new();
        let mut functions = Vec::new();
        while !self.at_punct("}") && !self.at_eof() {
            match self.cur().kind.clone() {
                TokKind::Kw(Kw::Wire) | TokKind::Kw(Kw::Reg) => {
                    if let Some(item) = self.parse_decl() {
                        items.push(item);
                    }
                }
                TokKind::Kw(Kw::Assign) => {
                    if let Some(item) = self.parse_assign_item() {
                        items.push(item);
                    }
                }
                TokKind::Kw(Kw::Always) => {
                    if let Some(item) = self.parse_always() {
                        items.push(item);
                    }
                }
                TokKind::Kw(Kw::Cell) => {
                    if let Some(item) = self.parse_cell() {
                        items.push(item);
                    }
                }
                TokKind::Kw(Kw::Function) => {
                    if let Some(f) = self.parse_function() {
                        if functions.iter().any(|x: &Function| x.name == f.name) {
                            self.bag
                                .error("E3001", f.span, format!("重复定义函数 `{}`", f.name));
                        } else {
                            functions.push(f);
                        }
                    }
                }
                TokKind::Kw(Kw::Integer) | TokKind::Kw(Kw::Genvar) => {
                    if let Some(item) = self.parse_loopvar_decl() {
                        items.push(item);
                    }
                }
                TokKind::Kw(Kw::For) => {
                    if let Some(item) = self.parse_module_for() {
                        items.push(item);
                    }
                }
                _ => {
                    self.error_here("E2001", "模块内期望声明或语句");
                    self.sync_item();
                }
            }
        }
        self.expect_punct("}");
        Some(Module {
            name,
            attrs,
            ports,
            functions,
            items,
            span,
        })
    }

    /// `function [hi:lo] name(input [hi:lo] a, ...) { ... }`
    fn parse_function(&mut self) -> Option<Function> {
        let span = self.span();
        self.bump(); // function
        let ret_width = self.parse_optional_range();
        let name = self.expect_ident()?;
        self.expect_punct("(");
        let mut inputs = Vec::new();
        if !self.at_punct(")") {
            loop {
                if let Some(p) = self.parse_port() {
                    if p.dir != Dir::Input {
                        self.bag.error(
                            "E2009",
                            p.span,
                            "函数参数只能是 input（函数没有 output 端口）",
                        );
                    }
                    inputs.push(p);
                }
                if !self.eat_punct(",") {
                    break;
                }
            }
        }
        self.expect_punct(")");
        let body = self.parse_block();
        Some(Function {
            name,
            ret_width,
            inputs,
            body,
            span,
        })
    }

    /// `integer i, j;` / `genvar i;` — compile-time loop variables.
    fn parse_loopvar_decl(&mut self) -> Option<Item> {
        let span = self.span();
        self.bump(); // integer / genvar
        let mut names = Vec::new();
        loop {
            let name = self.expect_ident()?;
            names.push(name);
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(";");
        Some(Item::LoopVar { names, span })
    }

    /// Parse the shared `for (i = init; cond; i = step)` header (without `for`).
    fn parse_for_header(&mut self) -> Option<ForHeader> {
        self.expect_punct("(");
        // 允许 SystemVerilog 风格的 `for (integer i = 0; ...)`。
        if self.at_kw(Kw::Integer) || self.at_kw(Kw::Genvar) {
            self.bump();
        }
        let var = self.expect_ident()?;
        self.expect_punct("=");
        let init = self.parse_expr();
        self.expect_punct(";");
        let cond = self.parse_expr();
        self.expect_punct(";");
        let step_var = self.expect_ident()?;
        self.expect_punct("=");
        let step = self.parse_expr();
        self.expect_punct(")");
        Some(((var, init), cond, (step_var, step)))
    }

    /// `for (...) { assign ...; cell ...; }` at module level (generate-style).
    fn parse_module_for(&mut self) -> Option<Item> {
        let span = self.span();
        self.bump(); // for
        let (init, cond, step) = self.parse_for_header()?;
        self.expect_punct("{");
        let mut body = Vec::new();
        while !self.at_punct("}") && !self.at_eof() {
            match self.cur().kind.clone() {
                TokKind::Kw(Kw::Wire) | TokKind::Kw(Kw::Reg) => {
                    if let Some(item) = self.parse_decl() {
                        body.push(item);
                    }
                }
                TokKind::Kw(Kw::Assign) => {
                    if let Some(item) = self.parse_assign_item() {
                        body.push(item);
                    }
                }
                TokKind::Kw(Kw::Always) => {
                    if let Some(item) = self.parse_always() {
                        body.push(item);
                    }
                }
                TokKind::Kw(Kw::Cell) => {
                    if let Some(item) = self.parse_cell() {
                        body.push(item);
                    }
                }
                TokKind::Kw(Kw::Integer) | TokKind::Kw(Kw::Genvar) => {
                    if let Some(item) = self.parse_loopvar_decl() {
                        body.push(item);
                    }
                }
                TokKind::Kw(Kw::For) => {
                    if let Some(item) = self.parse_module_for() {
                        body.push(item);
                    }
                }
                _ => {
                    self.error_here("E2001", "for 循环体内期望声明或语句");
                    self.sync_item();
                }
            }
        }
        self.expect_punct("}");
        Some(Item::For {
            init,
            cond,
            step,
            body,
            span,
        })
    }

    fn parse_attrs(&mut self) -> Vec<Attr> {
        let mut attrs = Vec::new();
        while self.at_punct("@") {
            let span = self.span();
            self.bump();
            let name = match self.expect_ident() {
                Some(n) => n,
                None => continue,
            };
            let mut args = Vec::new();
            if self.eat_punct("(") {
                while !self.at_punct(")") && !self.at_eof() {
                    let key = match self.expect_attr_key() {
                        Some(k) => k,
                        None => break,
                    };
                    if self.eat_punct("=") {
                        let val = self.parse_expr();
                        args.push((key, val));
                    }
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                self.expect_punct(")");
            }
            attrs.push(Attr { name, args, span });
        }
        attrs
    }

    /// 属性键允许与关键字同名（例如 `@redstone(output="seven_seg")`）。
    /// Attribute keys may be keyword spellings such as `output`.
    fn expect_attr_key(&mut self) -> Option<String> {
        match self.cur().kind.clone() {
            TokKind::Ident(s) => {
                self.bump();
                Some(s)
            }
            TokKind::Kw(k) => {
                self.bump();
                Some(k.as_str().to_string())
            }
            _ => {
                self.error_here("E2002", "期望属性键");
                None
            }
        }
    }

    fn parse_port(&mut self) -> Option<Port> {
        let span = self.span();
        let dir = if self.eat_kw(Kw::Input) {
            Dir::Input
        } else if self.eat_kw(Kw::Output) {
            Dir::Output
        } else {
            self.error_here("E2001", "端口必须以 input 或 output 开头");
            return None;
        };
        let width = self.parse_optional_range();
        let name = self.expect_ident()?;
        Some(Port {
            dir,
            width,
            name,
            span,
        })
    }

    fn parse_optional_range(&mut self) -> Option<(u32, u32)> {
        if !self.eat_punct("[") {
            return None;
        }
        let hi = self.expect_u32()?;
        self.expect_punct(":");
        let lo = self.expect_u32()?;
        self.expect_punct("]");
        Some((hi, lo))
    }

    fn parse_decl(&mut self) -> Option<Item> {
        let span = self.span();
        self.bump(); // wire / reg
        let width = self.parse_optional_range();
        let name = self.expect_ident()?;
        // Optional unpacked array dimension after the name: `reg [7:0] mem [0:15];`
        let array = self.parse_optional_range();
        let init = if self.eat_punct("=") {
            Some(self.parse_expr())
        } else {
            None
        };
        self.expect_punct(";");
        Some(Item::Wire {
            width,
            array,
            name,
            init,
            span,
        })
    }

    fn parse_assign_item(&mut self) -> Option<Item> {
        let span = self.span();
        self.bump(); // assign
        let lhs = self.parse_expr();
        self.expect_punct("=");
        let rhs = self.parse_expr();
        self.expect_punct(";");
        Some(Item::Assign { lhs, rhs, span })
    }

    fn parse_always(&mut self) -> Option<Item> {
        let span = self.span();
        self.bump(); // always
        self.expect_punct("@");
        self.expect_punct("(");
        let sens = if self.eat_punct("*") {
            Sens::Comb
        } else {
            let mut edges = Vec::new();
            loop {
                let edge = if self.eat_kw(Kw::Posedge) {
                    Edge::Posedge
                } else if self.eat_kw(Kw::Negedge) {
                    Edge::Negedge
                } else {
                    self.error_here("E2001", "期望 posedge 或 negedge");
                    break;
                };
                let name = match self.expect_ident() {
                    Some(n) => n,
                    None => break,
                };
                edges.push((edge, name));
                if self.at_kw(Kw::Or) {
                    self.bump();
                } else {
                    break;
                }
            }
            Sens::Edges(edges)
        };
        self.expect_punct(")");
        let body = self.parse_block();
        Some(Item::Always { sens, body, span })
    }

    fn parse_cell(&mut self) -> Option<Item> {
        let span = self.span();
        self.bump(); // cell
        let ty = self.expect_ident()?;
        let mut params = Vec::new();
        if self.eat_punct("#") {
            self.expect_punct("(");
            while !self.at_punct(")") && !self.at_eof() {
                let key = match self.expect_ident() {
                    Some(k) => k,
                    None => break,
                };
                self.expect_punct("=");
                let val = self.parse_expr();
                params.push((key, val));
                if !self.eat_punct(",") {
                    break;
                }
            }
            self.expect_punct(")");
        }
        let name = self.expect_ident()?;
        let mut conns = Vec::new();
        self.expect_punct("(");
        while !self.at_punct(")") && !self.at_eof() {
            if !self.eat_punct(".") {
                self.error_here("E2001", "端口连接期望 `.端口名(表达式)`");
                break;
            }
            let key = match self.expect_ident() {
                Some(k) => k,
                None => break,
            };
            self.expect_punct("(");
            let val = self.parse_expr();
            self.expect_punct(")");
            conns.push((key, val));
            if !self.eat_punct(",") {
                break;
            }
        }
        self.expect_punct(")");
        self.expect_punct(";");
        Some(Item::Cell {
            ty,
            name,
            params,
            conns,
            span,
        })
    }

    fn sync_item(&mut self) {
        while !self.at_eof() && !self.at_punct(";") && !self.at_punct("}") {
            self.bump();
        }
        self.eat_punct(";");
    }

    // ---------- 语句 ----------
    fn parse_block(&mut self) -> Block {
        let span = self.span();
        self.expect_punct("{");
        let mut stmts = Vec::new();
        while !self.at_punct("}") && !self.at_eof() {
            if self.eat_punct(";") {
                continue;
            }
            stmts.push(self.parse_stmt());
            if self.pos > self.toks.len() {
                break;
            }
        }
        self.expect_punct("}");
        Block { stmts, span }
    }

    fn parse_stmt(&mut self) -> Stmt {
        if self.at_punct("{") {
            return Stmt::Block(self.parse_block());
        }
        if self.at_kw(Kw::If) {
            return self.parse_if();
        }
        if self.at_kw(Kw::Case) {
            return self.parse_case();
        }
        if self.at_kw(Kw::For) {
            return self.parse_for_stmt();
        }
        if self.at_kw(Kw::Reg) || self.at_kw(Kw::Wire) {
            return self.parse_local_decl();
        }
        if self.at_kw(Kw::Integer) || self.at_kw(Kw::Genvar) {
            let span = self.span();
            self.bump();
            let name = match self.expect_ident() {
                Some(n) => n,
                None => {
                    self.sync_stmt();
                    return Stmt::Empty;
                }
            };
            self.expect_punct(";");
            return Stmt::Decl {
                width: Some((31, 0)),
                name,
                span,
            };
        }
        self.parse_simple_stmt()
    }

    /// `for (i = 0; i < N; i = i + 1) stmt` inside a procedural block / function.
    fn parse_for_stmt(&mut self) -> Stmt {
        let span = self.span();
        self.bump(); // for
        let Some((init, cond, step)) = self.parse_for_header() else {
            self.sync_stmt();
            return Stmt::Empty;
        };
        let body = self.parse_stmt_or_block();
        Stmt::For {
            init,
            cond,
            step,
            body,
            span,
        }
    }

    /// 函数体内允许的局部声明：`reg [hi:lo] name;` / `wire [hi:lo] name;`
    /// （`integer` 由 `parse_stmt` 处理）。初始化与 always 块内声明由语义阶段拒绝。
    fn parse_local_decl(&mut self) -> Stmt {
        let span = self.span();
        self.bump(); // reg / wire
        let width = self.parse_optional_range();
        let name = match self.expect_ident() {
            Some(n) => n,
            None => {
                self.sync_stmt();
                return Stmt::Empty;
            }
        };
        // 解析但不支持 `= init`：交给语义阶段报出清晰错误。
        if self.eat_punct("=") {
            let _ = self.parse_expr();
            self.bag.error(
                "E2009",
                span,
                format!("局部变量 `{}` 不支持声明时初始化，请另写赋值语句", name),
            );
        }
        self.expect_punct(";");
        Stmt::Decl { width, name, span }
    }

    fn parse_simple_stmt(&mut self) -> Stmt {
        let span = self.span();
        let lhs = self.parse_lvalue();
        let nonblocking = if self.eat_punct("=") {
            false
        } else if self.eat_punct("<=") {
            true
        } else {
            self.error_here("E2003", "赋值语句缺少 `=` 或 `<=`");
            self.sync_stmt();
            return Stmt::Empty;
        };
        let rhs = self.parse_expr();
        self.expect_punct(";");
        Stmt::Assign {
            lhs,
            rhs,
            nonblocking,
            span,
        }
    }

    fn parse_if(&mut self) -> Stmt {
        let span = self.span();
        self.bump(); // if
        self.expect_punct("(");
        let cond = self.parse_expr();
        self.expect_punct(")");
        let then = self.parse_stmt_or_block();
        let els = if self.eat_kw(Kw::Else) {
            let span2 = self.span();
            if self.at_kw(Kw::If) {
                let inner = self.parse_if();
                Some(Block {
                    stmts: vec![inner],
                    span: span2,
                })
            } else {
                Some(self.parse_stmt_or_block())
            }
        } else {
            None
        };
        Stmt::If {
            cond,
            then,
            els,
            span,
        }
    }

    fn parse_case(&mut self) -> Stmt {
        let span = self.span();
        self.bump(); // case
        self.expect_punct("(");
        let scrut = self.parse_expr();
        self.expect_punct(")");
        self.expect_punct("{");
        let mut arms = Vec::new();
        while !self.at_punct("}") && !self.at_eof() {
            if self.eat_punct(";") {
                continue;
            }
            let label = if self.eat_kw(Kw::Default) {
                None
            } else {
                Some(self.parse_expr())
            };
            self.expect_punct(":");
            let body = self.parse_stmt_or_block();
            arms.push(CaseArm { label, body });
        }
        self.expect_punct("}");
        Stmt::Case { scrut, arms, span }
    }

    fn parse_stmt_or_block(&mut self) -> Block {
        if self.at_punct("{") {
            self.parse_block()
        } else {
            let span = self.span();
            Block {
                stmts: vec![self.parse_stmt()],
                span,
            }
        }
    }

    fn sync_stmt(&mut self) {
        let mut depth = 0i32;
        while !self.at_eof() {
            if self.at_punct("{") {
                depth += 1;
            } else if self.at_punct("}") {
                if depth == 0 {
                    return;
                }
                depth -= 1;
            } else if self.at_punct(";") && depth == 0 {
                self.bump();
                return;
            }
            self.bump();
        }
    }

    // ---------- 表达式 ----------
    fn parse_expr(&mut self) -> Expr {
        self.parse_ternary()
    }

    fn parse_ternary(&mut self) -> Expr {
        let cond = self.parse_binary(1);
        if self.at_punct("?") {
            let span = self.span();
            self.bump();
            let a = self.parse_expr();
            self.expect_punct(":");
            let b = self.parse_expr();
            return Expr {
                kind: ExprKind::Ternary(Box::new(cond), Box::new(a), Box::new(b)),
                span,
            };
        }
        cond
    }

    fn parse_binary(&mut self, min_prec: u8) -> Expr {
        let mut lhs = self.parse_unary();
        while let Some((op, prec)) = self.bin_op_at() {
            if prec < min_prec {
                break;
            }
            let span = self.span();
            self.bump();
            let rhs = self.parse_binary(prec + 1);
            lhs = Expr {
                kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)),
                span,
            };
        }
        lhs
    }

    fn bin_op_at(&self) -> Option<(BinOp, u8)> {
        let p = match &self.cur().kind {
            TokKind::Punct(p) => *p,
            TokKind::Kw(Kw::And) => "and",
            TokKind::Kw(Kw::Or) => "or",
            TokKind::Kw(Kw::Xor) => "xor",
            _ => return None,
        };
        Some(match p {
            "||" => (BinOp::LogOr, 1),
            "&&" => (BinOp::LogAnd, 2),
            "|" | "or" => (BinOp::BitOr, 3),
            "^" | "xor" => (BinOp::BitXor, 4),
            "&" | "and" => (BinOp::BitAnd, 5),
            "==" => (BinOp::Eq, 6),
            "!=" => (BinOp::Ne, 6),
            "<" => (BinOp::Lt, 7),
            "<=" => (BinOp::Le, 7),
            ">" => (BinOp::Gt, 7),
            ">=" => (BinOp::Ge, 7),
            "<<" => (BinOp::Shl, 8),
            ">>" => (BinOp::Shr, 8),
            "+" => (BinOp::Add, 9),
            "-" => (BinOp::Sub, 9),
            "*" => (BinOp::Mul, 10),
            "/" => (BinOp::Div, 10),
            "%" => (BinOp::Mod, 10),
            _ => return None,
        })
    }

    fn parse_unary(&mut self) -> Expr {
        let span = self.span();
        let op = match &self.cur().kind {
            TokKind::Punct("!") => Some(UnOp::LogNot),
            TokKind::Punct("~") => Some(UnOp::BitNot),
            TokKind::Punct("-") => Some(UnOp::Neg),
            TokKind::Punct("+") => Some(UnOp::Plus),
            TokKind::Kw(Kw::Not) => Some(UnOp::BitNot),
            _ => None,
        };
        if let Some(op) = op {
            self.bump();
            let inner = self.parse_unary();
            return Expr {
                kind: ExprKind::Unary(op, Box::new(inner)),
                span,
            };
        }
        self.parse_postfix()
    }

    fn parse_postfix(&mut self) -> Expr {
        let mut e = self.parse_primary();
        loop {
            if !self.at_punct("[") {
                break;
            }
            let span = self.span();
            self.bump();
            let first = self.parse_expr();
            if self.eat_punct(":") {
                let second = self.parse_expr();
                e = Expr {
                    kind: ExprKind::Slice(Box::new(e), Box::new(first), Box::new(second)),
                    span,
                };
            } else {
                e = Expr {
                    kind: ExprKind::Index(Box::new(e), Box::new(first)),
                    span,
                };
            }
            self.expect_punct("]");
        }
        e
    }

    fn parse_primary(&mut self) -> Expr {
        let span = self.span();
        match self.cur().kind.clone() {
            TokKind::Ident(name) => {
                self.bump();
                if self.eat_punct("(") {
                    let mut args = Vec::new();
                    while !self.at_punct(")") && !self.at_eof() {
                        args.push(self.parse_expr());
                        if !self.eat_punct(",") {
                            break;
                        }
                    }
                    self.expect_punct(")");
                    Expr {
                        kind: ExprKind::Call(name, args),
                        span,
                    }
                } else {
                    Expr {
                        kind: ExprKind::Ident(name),
                        span,
                    }
                }
            }
            TokKind::Int { width, value, .. } => {
                self.bump();
                let w = width.unwrap_or_else(|| minimal_bits(value));
                Expr {
                    kind: ExprKind::Int {
                        width: w.max(1),
                        value,
                    },
                    span,
                }
            }
            TokKind::Str(s) => {
                self.bump();
                Expr {
                    kind: ExprKind::Str(s),
                    span,
                }
            }
            TokKind::Punct("(") => {
                self.bump();
                let e = self.parse_expr();
                self.expect_punct(")");
                e
            }
            TokKind::Punct("{") => {
                self.bump();
                let mut parts = Vec::new();
                while !self.at_punct("}") && !self.at_eof() {
                    parts.push(self.parse_expr());
                    if !self.eat_punct(",") {
                        break;
                    }
                }
                self.expect_punct("}");
                Expr {
                    kind: ExprKind::Concat(parts),
                    span,
                }
            }
            other => {
                self.error_here("E2001", format!("期望表达式，实际为 {}", other.describe()));
                self.bump();
                Expr {
                    kind: ExprKind::Int { width: 1, value: 0 },
                    span,
                }
            }
        }
    }

    /// 左值只允许：标识符 / 索引 / 位选 / 拼接。
    fn parse_lvalue(&mut self) -> Expr {
        self.parse_postfix()
    }
}

fn minimal_bits(v: u128) -> u32 {
    if v == 0 {
        1
    } else {
        128 - v.leading_zeros()
    }
}
