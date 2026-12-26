//! 词法分析。

use crate::diag::{DiagBag, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kw {
    Module,
    Input,
    Output,
    Wire,
    Reg,
    Assign,
    Always,
    If,
    Else,
    Case,
    Default,
    For,
    Cell,
    Posedge,
    Negedge,
    Signed,
    And,
    Or,
    Xor,
    Not,
    Function,
    Integer,
    Genvar,
}

impl Kw {
    pub fn as_str(self) -> &'static str {
        match self {
            Kw::Module => "module",
            Kw::Input => "input",
            Kw::Output => "output",
            Kw::Wire => "wire",
            Kw::Reg => "reg",
            Kw::Assign => "assign",
            Kw::Always => "always",
            Kw::If => "if",
            Kw::Else => "else",
            Kw::Case => "case",
            Kw::Default => "default",
            Kw::For => "for",
            Kw::Cell => "cell",
            Kw::Posedge => "posedge",
            Kw::Negedge => "negedge",
            Kw::Signed => "signed",
            Kw::And => "and",
            Kw::Or => "or",
            Kw::Xor => "xor",
            Kw::Not => "not",
            Kw::Function => "function",
            Kw::Integer => "integer",
            Kw::Genvar => "genvar",
        }
    }

    pub fn parse_kw(s: &str) -> Option<Kw> {
        Some(match s {
            "module" => Kw::Module,
            "input" => Kw::Input,
            "output" => Kw::Output,
            "wire" => Kw::Wire,
            "reg" => Kw::Reg,
            "assign" => Kw::Assign,
            "always" => Kw::Always,
            "if" => Kw::If,
            "else" => Kw::Else,
            "case" => Kw::Case,
            "default" => Kw::Default,
            "for" => Kw::For,
            "cell" => Kw::Cell,
            "posedge" => Kw::Posedge,
            "negedge" => Kw::Negedge,
            "signed" => Kw::Signed,
            "and" => Kw::And,
            "or" => Kw::Or,
            "xor" => Kw::Xor,
            "not" => Kw::Not,
            "function" => Kw::Function,
            "integer" => Kw::Integer,
            "genvar" => Kw::Genvar,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokKind {
    Ident(String),
    Kw(Kw),
    Int {
        width: Option<u32>,
        radix: u32,
        value: u128,
        raw: String,
    },
    Str(String),
    Punct(&'static str),
    Eof,
}

impl TokKind {
    pub fn describe(&self) -> String {
        match self {
            TokKind::Ident(s) => format!("标识符 `{}`", s),
            TokKind::Kw(k) => format!("关键字 `{}`", k.as_str()),
            TokKind::Int { raw, .. } => format!("数字 `{}`", raw),
            TokKind::Str(_) => "字符串".to_string(),
            TokKind::Punct(p) => format!("`{}`", p),
            TokKind::Eof => "文件结尾".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokKind,
    pub span: Span,
}

const MULTI_PUNCT: [&str; 8] = ["<<", ">>", "<=", ">=", "==", "!=", "&&", "||"];

pub fn lex(src: &str, bag: &mut DiagBag) -> Vec<Token> {
    Lexer::new(src, bag).run()
}

struct Lexer<'a> {
    chars: Vec<char>,
    pos: usize,
    line: u32,
    col: u32,
    bag: &'a mut DiagBag,
}

impl<'a> Lexer<'a> {
    fn new(src: &str, bag: &'a mut DiagBag) -> Self {
        Lexer {
            chars: src.chars().collect(),
            pos: 0,
            line: 1,
            col: 1,
            bag,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<char> {
        self.chars.get(self.pos + n).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        if c == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(c)
    }

    fn span_from(&self, start: usize, line: u32, col: u32) -> Span {
        Span::new(start, self.pos, line, col)
    }

    fn run(mut self) -> Vec<Token> {
        let mut out = Vec::new();
        loop {
            self.skip_trivia();
            let start = self.pos;
            let line = self.line;
            let col = self.col;
            let c = match self.peek() {
                Some(c) => c,
                None => {
                    out.push(Token {
                        kind: TokKind::Eof,
                        span: Span::new(start, start, line, col),
                    });
                    break;
                }
            };

            if c.is_alphabetic() || c == '_' {
                let ident = self.read_ident();
                let kind = match Kw::parse_kw(&ident) {
                    Some(k) => TokKind::Kw(k),
                    None => TokKind::Ident(ident),
                };
                out.push(Token {
                    kind,
                    span: self.span_from(start, line, col),
                });
                continue;
            }

            if c.is_ascii_digit() {
                let kind = self.read_number(start, line, col);
                out.push(Token {
                    kind,
                    span: self.span_from(start, line, col),
                });
                continue;
            }

            if c == '"' {
                let kind = self.read_string(start, line, col);
                out.push(Token {
                    kind,
                    span: self.span_from(start, line, col),
                });
                continue;
            }

            // 多字符标点
            let rest: String = self.chars[self.pos..].iter().take(2).collect();
            if let Some(&p) = MULTI_PUNCT.iter().find(|p| **p == rest.as_str()) {
                self.bump();
                self.bump();
                out.push(Token {
                    kind: TokKind::Punct(p),
                    span: self.span_from(start, line, col),
                });
                continue;
            }

            match c {
                '(' | ')' | '[' | ']' | '{' | '}' | ':' | ';' | ',' | '.' | '=' | '<' | '>'
                | '!' | '~' | '+' | '-' | '*' | '/' | '%' | '&' | '|' => {
                    self.bump();
                    let p = single_punct(c);
                    out.push(Token {
                        kind: TokKind::Punct(p),
                        span: self.span_from(start, line, col),
                    });
                }
                '^' | '?' | '@' | '#' => {
                    self.bump();
                    let p = single_punct(c);
                    out.push(Token {
                        kind: TokKind::Punct(p),
                        span: self.span_from(start, line, col),
                    });
                }
                other => {
                    self.bump();
                    let span = self.span_from(start, line, col);
                    self.bag
                        .error("E1001", span, format!("非法字符 `{}`", other));
                }
            }
        }
        out
    }

    fn skip_trivia(&mut self) {
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() || c == '\u{feff}' => {
                    // \u{feff}：文件开头的 UTF-8 BOM，Windows 编辑器常见。
                    self.bump();
                }
                Some('/') if self.peek_at(1) == Some('/') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some('/') if self.peek_at(1) == Some('*') => {
                    self.bump();
                    self.bump();
                    while let Some(c) = self.peek() {
                        if c == '*' && self.peek_at(1) == Some('/') {
                            self.bump();
                            self.bump();
                            break;
                        }
                        self.bump();
                    }
                }
                _ => break,
            }
        }
    }

    fn read_ident(&mut self) -> String {
        let mut s = String::new();
        while let Some(c) = self.peek() {
            if c.is_alphanumeric() || c == '_' {
                s.push(c);
                self.bump();
            } else {
                break;
            }
        }
        s
    }

    fn read_number(&mut self, start: usize, line: u32, col: u32) -> TokKind {
        let mut int_part = String::new();
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() || c == '_' {
                if c != '_' {
                    int_part.push(c);
                }
                self.bump();
            } else {
                break;
            }
        }

        if self.peek() == Some('\'') {
            self.bump(); // '
            let radix_char = self.bump().unwrap_or('d');
            let radix = match radix_char {
                'b' | 'B' => 2,
                'd' | 'D' => 10,
                'h' | 'H' | 'x' | 'X' => 16,
                'o' | 'O' => 8,
                other => {
                    let span = self.span_from(start, line, col);
                    self.bag
                        .error("E1002", span, format!("未知进制 `{}`", other));
                    10
                }
            };
            let mut digits = String::new();
            while let Some(c) = self.peek() {
                if c.is_ascii_alphanumeric() || c == '_' {
                    if c != '_' {
                        digits.push(c);
                    }
                    self.bump();
                } else {
                    break;
                }
            }
            let width = int_part.parse::<u32>().ok();
            let value = u128::from_str_radix(&digits, radix).unwrap_or(0);
            let raw = format!("{}'{}{}", int_part, radix_char, digits);
            return TokKind::Int {
                width,
                radix,
                value,
                raw,
            };
        }

        let value = int_part.parse::<u128>().unwrap_or(0);
        TokKind::Int {
            width: None,
            radix: 10,
            value,
            raw: int_part,
        }
    }

    fn read_string(&mut self, start: usize, line: u32, col: u32) -> TokKind {
        self.bump(); // opening quote
        let mut s = String::new();
        loop {
            match self.bump() {
                Some('"') => break,
                Some('\\') => match self.bump() {
                    Some('n') => s.push('\n'),
                    Some('t') => s.push('\t'),
                    Some('"') => s.push('"'),
                    Some('\\') => s.push('\\'),
                    Some(other) => s.push(other),
                    None => break,
                },
                Some(c) => s.push(c),
                None => {
                    let span = self.span_from(start, line, col);
                    self.bag.error("E1003", span, "字符串未闭合");
                    break;
                }
            }
        }
        TokKind::Str(s)
    }
}

fn single_punct(c: char) -> &'static str {
    match c {
        '(' => "(",
        ')' => ")",
        '[' => "[",
        ']' => "]",
        '{' => "{",
        '}' => "}",
        ':' => ":",
        ';' => ";",
        ',' => ",",
        '.' => ".",
        '=' => "=",
        '<' => "<",
        '>' => ">",
        '!' => "!",
        '~' => "~",
        '+' => "+",
        '-' => "-",
        '*' => "*",
        '/' => "/",
        '%' => "%",
        '&' => "&",
        '|' => "|",
        '^' => "^",
        '?' => "?",
        '@' => "@",
        '#' => "#",
        _ => "?",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokKind> {
        let mut bag = DiagBag::default();
        lex(src, &mut bag).into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn lexes_module_header() {
        let k = kinds("module adder8 (input [7:0] a);");
        assert_eq!(k[0], TokKind::Kw(Kw::Module));
        assert_eq!(k[1], TokKind::Ident("adder8".into()));
        assert_eq!(k[2], TokKind::Punct("("));
        assert_eq!(k[3], TokKind::Kw(Kw::Input));
    }

    #[test]
    fn lexes_sized_literals() {
        let k = kinds("8'd255 4'b1010 2'h3");
        assert_eq!(
            k[0],
            TokKind::Int {
                width: Some(8),
                radix: 10,
                value: 255,
                raw: "8'd255".into()
            }
        );
        assert_eq!(
            k[1],
            TokKind::Int {
                width: Some(4),
                radix: 2,
                value: 10,
                raw: "4'b1010".into()
            }
        );
        assert_eq!(
            k[2],
            TokKind::Int {
                width: Some(2),
                radix: 16,
                value: 3,
                raw: "2'h3".into()
            }
        );
    }

    #[test]
    fn skips_comments() {
        let k = kinds("// line\n/* block */ ident");
        assert_eq!(k[0], TokKind::Ident("ident".into()));
        assert_eq!(k[1], TokKind::Eof);
    }

    #[test]
    fn skips_utf8_bom() {
        let mut bag = DiagBag::default();
        let toks = lex("\u{feff}module m(input a);", &mut bag);
        assert!(!bag.has_errors(), "{:?}", bag.items);
        assert_eq!(toks[0].kind, TokKind::Kw(Kw::Module));
    }

    #[test]
    fn lexes_strings_and_attrs() {
        let k = kinds("@redstone(style = \"compact\")");
        assert_eq!(k[0], TokKind::Punct("@"));
        assert_eq!(k[1], TokKind::Ident("redstone".into()));
        assert_eq!(k[5], TokKind::Str("compact".into()));
    }

    #[test]
    fn lexes_word_operators() {
        let k = kinds("a and b or c xor d not e");
        assert_eq!(k[0], TokKind::Ident("a".into()));
        assert_eq!(k[1], TokKind::Kw(Kw::And));
        assert_eq!(k[2], TokKind::Ident("b".into()));
        assert_eq!(k[3], TokKind::Kw(Kw::Or));
        assert_eq!(k[4], TokKind::Ident("c".into()));
        assert_eq!(k[5], TokKind::Kw(Kw::Xor));
        assert_eq!(k[6], TokKind::Ident("d".into()));
        assert_eq!(k[7], TokKind::Kw(Kw::Not));
        assert_eq!(k[8], TokKind::Ident("e".into()));
    }
}
