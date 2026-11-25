//! 诊断信息：位置、等级、报错码。
//!
//! 报错码沿用方案书 6.8 节的分段：
//! E1xxx 词法 / E2xxx 语法 / E3xxx 语义 / E4xxx 综合 / E5xxx 布局 / E6xxx 时序。

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub line: u32,
    pub col: u32,
}

impl Span {
    pub fn new(start: usize, end: usize, line: u32, col: u32) -> Self {
        Span {
            start,
            end,
            line,
            col,
        }
    }

    /// 用于没有源码位置的诊断。
    pub fn synthetic() -> Self {
        Span {
            start: 0,
            end: 0,
            line: 0,
            col: 0,
        }
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == 0 {
            write!(f, "<内部>")
        } else {
            write!(f, "{}:{}", self.line, self.col)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Level::Error => write!(f, "error"),
            Level::Warning => write!(f, "warning"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Diag {
    pub level: Level,
    pub code: &'static str,
    pub message: String,
    pub span: Option<Span>,
}

impl Diag {
    pub fn error(code: &'static str, span: Span, message: impl Into<String>) -> Self {
        Diag {
            level: Level::Error,
            code,
            message: message.into(),
            span: Some(span),
        }
    }

    pub fn warning(code: &'static str, span: Span, message: impl Into<String>) -> Self {
        Diag {
            level: Level::Warning,
            code,
            message: message.into(),
            span: Some(span),
        }
    }

    pub fn global_error(code: &'static str, message: impl Into<String>) -> Self {
        Diag {
            level: Level::Error,
            code,
            message: message.into(),
            span: None,
        }
    }
}

impl fmt::Display for Diag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.span {
            Some(s) if s.line > 0 => {
                write!(f, "{}[{}] {}: {}", self.level, self.code, s, self.message)
            }
            _ => write!(f, "{}[{}] {}", self.level, self.code, self.message),
        }
    }
}

#[derive(Debug, Default)]
pub struct DiagBag {
    pub items: Vec<Diag>,
}

impl DiagBag {
    pub fn push(&mut self, d: Diag) {
        self.items.push(d);
    }

    pub fn error(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.push(Diag::error(code, span, message));
    }

    pub fn warning(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.push(Diag::warning(code, span, message));
    }

    pub fn has_errors(&self) -> bool {
        self.items.iter().any(|d| d.level == Level::Error)
    }

    pub fn error_count(&self) -> usize {
        self.items
            .iter()
            .filter(|d| d.level == Level::Error)
            .count()
    }

    pub fn warning_count(&self) -> usize {
        self.items
            .iter()
            .filter(|d| d.level == Level::Warning)
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}
