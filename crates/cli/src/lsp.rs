//! RedForge LSP Server（stdio）。
//!
//! 提供实时诊断、补全、定义跳转、引用查找、重命名和基础格式化。诊断和符号都
//! 来自当前打开的文件；位置换算成 LSP 的 0-based 行号与 UTF-16 列号。
//! 所有日志写 stderr，stdout 只写协议消息。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use serde_json::{json, Value};

use redforge_core::diag::Level;
use redforge_core::lexer::{lex, Kw, TokKind, Token};
use redforge_core::project::{self, ProjectFile};

/// DSL 关键字，与 `redforge_core::lexer::Kw::parse_kw` 保持一致。
/// DSL keywords, kept in sync with `redforge_core::lexer::Kw::parse_kw`.
const KEYWORDS: &[&str] = &[
    "module", "input", "output", "wire", "reg", "assign", "always", "posedge", "negedge", "or",
    "and", "not", "xor", "if", "else", "case", "default", "for", "cell", "signed", "function",
    "integer", "genvar",
];

/// 内置标准单元 ID（`cell rs_and2 u(...)` 的单元类型）。
/// Built-in standard-cell IDs accepted as the type in `cell <id> <inst>(...)`.
const STANDARD_CELLS: &[&str] = &[
    "rs_not", "rs_buf", "rs_and2", "rs_or2", "rs_xor2", "rs_nand2", "rs_nor2", "rs_mux2", "rs_dff",
];

/// 模块级属性（`@redstone(style = ...)`）。
/// Module-level attributes accepted before `module`.
const MODULE_ATTRS: &[&str] = &["@redstone"];

struct Document {
    uri: String,
    name: String,
    source: String,
}

pub fn run(args: &[String]) -> ExitCode {
    let mut root = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dir" if i + 1 < args.len() => {
                root = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--help" | "-h" => {
                println!("redforge lsp [--dir DIR]  启动 LSP Server（stdio）");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("未知参数 `{other}`");
                return ExitCode::from(2);
            }
        }
    }

    let mut server = Server {
        root,
        docs: Vec::new(),
        active: None,
        exit: false,
    };
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut stdout = io::stdout();
    while let Some(message) = read_message(&mut reader) {
        let outgoing = server.handle(&message);
        for reply in outgoing {
            if write_message(&mut stdout, &reply).is_err() {
                return ExitCode::SUCCESS;
            }
        }
        if server.exit {
            break;
        }
    }
    ExitCode::SUCCESS
}

struct Server {
    root: PathBuf,
    docs: Vec<Document>,
    active: Option<String>,
    exit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Loc {
    uri: String,
    line: u32,
    start: u32,
    end: u32,
}

impl Loc {
    fn range_json(&self) -> Value {
        json!({
            "start": { "line": self.line, "character": self.start },
            "end": { "line": self.line, "character": self.end }
        })
    }

    fn contains(&self, line: u32, character: u32) -> bool {
        self.line == line && character >= self.start && character < self.end
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OccKind {
    ModuleDecl,
    PortDecl,
    LocalDecl,
    CellType,
    InstanceDecl,
    PortKey,
    Use,
}

#[derive(Debug, Clone)]
struct Occurrence {
    kind: OccKind,
    name: String,
    module: String,
    cell_ty: Option<String>,
    loc: Loc,
}

#[derive(Debug, Clone)]
struct ModuleInfo {
    loc: Loc,
    locals: HashMap<String, Loc>,
    ports: HashMap<String, Loc>,
}

#[derive(Debug, Default)]
struct Index {
    modules: HashMap<String, ModuleInfo>,
    occurrences: Vec<Occurrence>,
}

impl Index {
    fn from_docs(docs: &[Document]) -> Self {
        let mut index = Index::default();
        for doc in docs {
            index.add_document(doc);
        }
        index
    }

    fn add_document(&mut self, doc: &Document) {
        let mut bag = redforge_core::diag::DiagBag::default();
        let tokens: Vec<Token> = lex(&doc.source, &mut bag)
            .into_iter()
            .filter(|t| !matches!(t.kind, TokKind::Eof))
            .collect();
        let lines: Vec<&str> = doc.source.split('\n').map(strip_cr).collect();
        let mut i = 0;
        while i < tokens.len() {
            if tokens[i].kind == TokKind::Kw(Kw::Module) {
                i += 1;
                let Some((name, loc)) = ident_at(&tokens, i, &lines, doc) else {
                    continue;
                };
                i += 1;
                self.occurrences.push(Occurrence {
                    kind: OccKind::ModuleDecl,
                    name: name.clone(),
                    module: name.clone(),
                    cell_ty: None,
                    loc: loc.clone(),
                });
                self.modules.entry(name.clone()).or_insert(ModuleInfo {
                    loc,
                    locals: HashMap::new(),
                    ports: HashMap::new(),
                });

                // 端口头：input/output [range] name, ...
                while i < tokens.len() && !is_punct(&tokens[i], "{") {
                    if is_kw(&tokens[i], Kw::Input) || is_kw(&tokens[i], Kw::Output) {
                        i += 1;
                        if is_punct(&tokens[i.min(tokens.len() - 1)], "[") {
                            i = skip_balanced(&tokens, i, "[", "]");
                        }
                        if let Some((pname, ploc)) = ident_at(&tokens, i, &lines, doc) {
                            self.add_local(&name, &pname, &ploc, true);
                            self.occurrences.push(Occurrence {
                                kind: OccKind::PortDecl,
                                name: pname,
                                module: name.clone(),
                                cell_ty: None,
                                loc: ploc,
                            });
                            i += 1;
                        }
                    } else {
                        i += 1;
                    }
                }
                if i < tokens.len() && is_punct(&tokens[i], "{") {
                    i += 1;
                    self.scan_body(doc, &tokens, &lines, &name, &mut i);
                }
                continue;
            }
            if is_punct(&tokens[i], "@") {
                // 模块属性：@name(...)
                i += 1;
                if i < tokens.len() && matches!(tokens[i].kind, TokKind::Ident(_)) {
                    i += 1;
                }
                if i < tokens.len() && is_punct(&tokens[i], "(") {
                    i = skip_balanced(&tokens, i, "(", ")");
                }
                continue;
            }
            i += 1;
        }
    }

    fn add_local(&mut self, module: &str, name: &str, loc: &Loc, port: bool) {
        if let Some(info) = self.modules.get_mut(module) {
            info.locals
                .entry(name.to_string())
                .or_insert_with(|| loc.clone());
            if port {
                info.ports
                    .entry(name.to_string())
                    .or_insert_with(|| loc.clone());
            }
        }
    }

    fn scan_body(
        &mut self,
        doc: &Document,
        tokens: &[Token],
        lines: &[&str],
        module: &str,
        i: &mut usize,
    ) {
        let mut depth = 1i32;
        while *i < tokens.len() && depth > 0 {
            if is_punct(&tokens[*i], "{") {
                depth += 1;
                *i += 1;
                continue;
            }
            if is_punct(&tokens[*i], "}") {
                depth -= 1;
                *i += 1;
                continue;
            }
            if is_kw(&tokens[*i], Kw::Cell) {
                self.scan_cell(doc, tokens, lines, module, i);
                continue;
            }
            if is_kw(&tokens[*i], Kw::Function) {
                self.scan_function(doc, tokens, lines, module, i);
                continue;
            }
            if is_kw(&tokens[*i], Kw::Integer) || is_kw(&tokens[*i], Kw::Genvar) {
                // `integer i, j;` / `genvar i;` 与 `for (integer i = 0; ...)`：
                // 循环变量是编译期声明，不是信号引用。
                *i += 1;
                while let Some((name, loc)) = ident_at(tokens, *i, lines, doc) {
                    self.add_local(module, &name, &loc, false);
                    self.occurrences.push(Occurrence {
                        kind: OccKind::LocalDecl,
                        name,
                        module: module.to_string(),
                        cell_ty: None,
                        loc,
                    });
                    *i += 1;
                    if *i < tokens.len() && is_punct(&tokens[*i], ",") {
                        *i += 1;
                        continue;
                    }
                    break;
                }
                continue;
            }
            if is_kw(&tokens[*i], Kw::Wire) || is_kw(&tokens[*i], Kw::Reg) {
                *i += 1;
                if *i < tokens.len() && is_punct(&tokens[*i], "[") {
                    *i = skip_balanced(tokens, *i, "[", "]");
                }
                if let Some((name, loc)) = ident_at(tokens, *i, lines, doc) {
                    self.add_local(module, &name, &loc, false);
                    self.occurrences.push(Occurrence {
                        kind: OccKind::LocalDecl,
                        name: name.clone(),
                        module: module.to_string(),
                        cell_ty: None,
                        loc,
                    });
                    *i += 1;
                }
                // 跳过可选的数组维度/初始化表达式，只把表达式里的标识符记为引用。
                while *i < tokens.len() && !is_punct(&tokens[*i], ";") {
                    if is_punct(&tokens[*i], "{") {
                        depth += 1;
                    } else if is_punct(&tokens[*i], "}") {
                        depth -= 1;
                    }
                    if let TokKind::Ident(name) = &tokens[*i].kind {
                        let loc = token_loc(doc, &tokens[*i], lines, name);
                        self.push_use(name, module, loc);
                    }
                    *i += 1;
                }
                if *i < tokens.len() && is_punct(&tokens[*i], ";") {
                    *i += 1;
                }
                continue;
            }
            if let TokKind::Ident(name) = &tokens[*i].kind {
                let loc = token_loc(doc, &tokens[*i], lines, name);
                self.push_use(name, module, loc);
            }
            *i += 1;
        }
    }

    /// 扫描组合函数签名：`function [hi:lo] name(input [hi:lo] p, ...) { ... }`。
    /// 函数名与参数登记为模块级扁平符号（词法索引不做函数作用域隔离）；
    /// 函数体仍由 `scan_body` 按通用规则继续扫描，函数名作为返回变量按普通引用处理。
    fn scan_function(
        &mut self,
        doc: &Document,
        tokens: &[Token],
        lines: &[&str],
        module: &str,
        i: &mut usize,
    ) {
        *i += 1; // function
        if *i < tokens.len() && is_punct(&tokens[*i], "[") {
            *i = skip_balanced(tokens, *i, "[", "]");
        }
        if let Some((name, loc)) = ident_at(tokens, *i, lines, doc) {
            self.add_local(module, &name, &loc, false);
            self.occurrences.push(Occurrence {
                kind: OccKind::LocalDecl,
                name,
                module: module.to_string(),
                cell_ty: None,
                loc,
            });
            *i += 1;
        }
        if *i >= tokens.len() || !is_punct(&tokens[*i], "(") {
            return;
        }
        let end = skip_balanced(tokens, *i, "(", ")");
        *i += 1;
        while *i < end && *i < tokens.len() {
            if is_kw(&tokens[*i], Kw::Input) {
                *i += 1;
                if *i < end && is_punct(&tokens[*i], "[") {
                    *i = skip_balanced(tokens, *i, "[", "]");
                }
                if *i < end {
                    if let Some((pname, ploc)) = ident_at(tokens, *i, lines, doc) {
                        self.add_local(module, &pname, &ploc, false);
                        self.occurrences.push(Occurrence {
                            kind: OccKind::LocalDecl,
                            name: pname,
                            module: module.to_string(),
                            cell_ty: None,
                            loc: ploc,
                        });
                    }
                    *i += 1;
                }
                continue;
            }
            *i += 1;
        }
        *i = end;
    }

    fn scan_cell(
        &mut self,
        doc: &Document,
        tokens: &[Token],
        lines: &[&str],
        module: &str,
        i: &mut usize,
    ) {
        *i += 1; // cell
        let Some((ty, ty_loc)) = ident_at(tokens, *i, lines, doc) else {
            return;
        };
        *i += 1;
        self.occurrences.push(Occurrence {
            kind: OccKind::CellType,
            name: ty.clone(),
            module: module.to_string(),
            cell_ty: None,
            loc: ty_loc,
        });
        if *i < tokens.len() && is_punct(&tokens[*i], "#") {
            *i += 1;
            if *i < tokens.len() && is_punct(&tokens[*i], "(") {
                *i = skip_balanced(tokens, *i, "(", ")");
            }
        }
        if let Some((inst, loc)) = ident_at(tokens, *i, lines, doc) {
            *i += 1;
            self.occurrences.push(Occurrence {
                kind: OccKind::InstanceDecl,
                name: inst,
                module: module.to_string(),
                cell_ty: Some(ty.clone()),
                loc,
            });
        }
        if *i >= tokens.len() || !is_punct(&tokens[*i], "(") {
            return;
        }
        *i += 1;
        let mut paren = 1i32;
        while *i < tokens.len() && paren > 0 {
            if paren == 1 && is_punct(&tokens[*i], ".") {
                *i += 1;
                if let Some((port, loc)) = ident_at(tokens, *i, lines, doc) {
                    self.occurrences.push(Occurrence {
                        kind: OccKind::PortKey,
                        name: port,
                        module: module.to_string(),
                        cell_ty: Some(ty.clone()),
                        loc,
                    });
                    *i += 1;
                }
                continue;
            }
            if is_punct(&tokens[*i], "(") {
                paren += 1;
                *i += 1;
                continue;
            }
            if is_punct(&tokens[*i], ")") {
                paren -= 1;
                *i += 1;
                continue;
            }
            if let TokKind::Ident(name) = &tokens[*i].kind {
                let loc = token_loc(doc, &tokens[*i], lines, name);
                self.push_use(name, module, loc);
            }
            *i += 1;
        }
        if *i < tokens.len() && is_punct(&tokens[*i], ";") {
            *i += 1;
        }
    }

    fn push_use(&mut self, name: &str, module: &str, loc: Loc) {
        self.occurrences.push(Occurrence {
            kind: OccKind::Use,
            name: name.to_string(),
            module: module.to_string(),
            cell_ty: None,
            loc,
        });
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Symbol {
    Module(String),
    Signal { module: String, name: String },
    Instance { module: String, name: String },
    UnresolvedPortKey { cell_ty: String, name: String },
}

impl Server {
    fn handle(&mut self, message: &Value) -> Vec<Value> {
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        let mut out = Vec::new();
        match method {
            "initialize" => out.push(response(
                message,
                json!({
                    "capabilities": {
                        "textDocumentSync": 1,
                        "completionProvider": { "triggerCharacters": [" ", ".", "[", "@"] },
                        "definitionProvider": true,
                        "referencesProvider": true,
                        "renameProvider": { "prepareProvider": true },
                        "documentFormattingProvider": true
                    },
                    "serverInfo": { "name": "redforge-lsp", "version": env!("CARGO_PKG_VERSION") }
                }),
            )),
            "initialized" | "workspace/didChangeConfiguration" | "$/cancelRequest" => {}
            "shutdown" => out.push(response(message, Value::Null)),
            "exit" => self.exit = true,
            "textDocument/didOpen" => {
                if let Some(doc) = params.get("textDocument") {
                    let uri = doc.get("uri").and_then(Value::as_str).unwrap_or_default();
                    let text = doc.get("text").and_then(Value::as_str).unwrap_or_default();
                    self.upsert(uri, text);
                }
                out.extend(self.publish_all());
            }
            "textDocument/didChange" => {
                let uri = params
                    .get("textDocument")
                    .and_then(|doc| doc.get("uri"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let text = params
                    .get("contentChanges")
                    .and_then(Value::as_array)
                    .and_then(|changes| changes.last())
                    .and_then(|change| change.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                self.upsert(uri, text);
                out.extend(self.publish_all());
            }
            "textDocument/didSave" => out.extend(self.publish_all()),
            "textDocument/didClose" => {
                let uri = params
                    .get("textDocument")
                    .and_then(|doc| doc.get("uri"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                self.docs.retain(|doc| doc.uri != uri);
                out.push(json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/publishDiagnostics",
                    "params": { "uri": uri, "diagnostics": [] }
                }));
                out.extend(self.publish_all());
            }
            "textDocument/completion" => {
                out.push(response(message, self.completions(&params)));
            }
            "textDocument/definition" => {
                out.push(response(message, self.definition(&params)));
            }
            "textDocument/references" => {
                out.push(response(message, self.references(&params)));
            }
            "textDocument/prepareRename" => match self.prepare_rename(&params) {
                Ok(value) => out.push(response(message, value)),
                Err(err) => out.push(error_response(message, -32602, err)),
            },
            "textDocument/rename" => match self.rename(&params) {
                Ok(value) => out.push(response(message, value)),
                Err(err) => out.push(error_response(message, -32602, err)),
            },
            "textDocument/formatting" => {
                out.push(response(message, self.formatting(&params)));
            }
            _ => {
                if message.get("id").is_some() {
                    out.push(error_response(
                        message,
                        -32601,
                        &format!("未支持的方法 `{method}`"),
                    ));
                }
            }
        }
        out
    }

    /// 工程内的文件用相对路径当编译单元名，工程外的回退到文件名。
    fn doc_name(&self, uri: &str) -> String {
        let path = normalize_path(&uri_to_path(uri));
        let root = normalize_path(&self.root);
        if let Ok(relative) = path.strip_prefix(&root) {
            let name = relative.to_string_lossy().replace('\\', "/");
            if !name.is_empty() {
                return name;
            }
        }
        path.file_name()
            .and_then(|name| name.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| "input.rf".to_string())
    }

    fn upsert(&mut self, uri: &str, text: &str) {
        let name = self.doc_name(uri);
        if let Some(existing) = self.docs.iter_mut().find(|doc| doc.uri == uri) {
            existing.source = text.to_string();
            existing.name = name;
        } else {
            self.docs.push(Document {
                uri: uri.to_string(),
                name,
                source: text.to_string(),
            });
        }
        self.active = Some(uri.to_string());
    }

    fn publish_all(&self) -> Vec<Value> {
        let files: Vec<ProjectFile> = self
            .docs
            .iter()
            .map(|doc| ProjectFile::new(doc.name.clone(), doc.source.clone()))
            .collect();
        // 默认只检查一个顶层模块；LSP 要让每个模块都收到自己的诊断，所以先拿到
        // 模块表，再逐个把模块当顶层编译一遍，最后按位置去重合并。
        let (modules, _net, default_bag, map) = project::compile(&files, None);
        let mut bags = Vec::new();
        let names: BTreeSet<String> = modules.iter().map(|module| module.name.clone()).collect();
        if names.is_empty() {
            bags.push(default_bag);
        } else {
            for name in names {
                let (_modules, _net, bag, _map) = project::compile(&files, Some(&name));
                bags.push(bag);
            }
        }
        let mut by_file: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let mut global = Vec::new();
        let mut seen = BTreeSet::new();
        for bag in &bags {
            for diag in &bag.items {
                let severity = match diag.level {
                    Level::Error => 1,
                    Level::Warning => 2,
                };
                let (file, line, col) = match diag.span {
                    Some(span) => match map.locate(span.line) {
                        Some((name, local)) => (Some(name.to_string()), local, span.col),
                        None => (None, span.line, span.col),
                    },
                    None => (None, 1, 1),
                };
                let key = (
                    file.clone().unwrap_or_default(),
                    line,
                    col,
                    diag.code.to_string(),
                    diag.message.clone(),
                );
                if !seen.insert(key) {
                    continue;
                }
                let source = file
                    .as_deref()
                    .and_then(|name| self.docs.iter().find(|doc| doc.name == name))
                    .map(|doc| doc.source.as_str());
                let (start_line, start_char, end_char) = match (source, line) {
                    (Some(src), line) if line > 0 => {
                        let line_text = source_line(src, line as usize);
                        let start = utf16_col(line_text, col.saturating_sub(1));
                        (line - 1, start, start + 1)
                    }
                    _ => (line.saturating_sub(1), col.saturating_sub(1), col),
                };
                let item = json!({
                    "range": {
                        "start": { "line": start_line, "character": start_char },
                        "end": { "line": start_line, "character": end_char }
                    },
                    "severity": severity,
                    "code": diag.code,
                    "source": "redforge",
                    "message": diag.message,
                });
                match file {
                    Some(file) => by_file.entry(file).or_default().push(item),
                    None => global.push(item),
                }
            }
        }

        let mut out = Vec::with_capacity(self.docs.len());
        for doc in &self.docs {
            let mut items = by_file.remove(&doc.name).unwrap_or_default();
            if self.active.as_deref() == Some(doc.uri.as_str()) {
                // 没有跨行位置的全局诊断挂到当前编辑器，避免被静默丢弃。
                items.extend(global.iter().cloned());
            }
            out.push(json!({
                "jsonrpc": "2.0",
                "method": "textDocument/publishDiagnostics",
                "params": { "uri": doc.uri, "diagnostics": items }
            }));
        }
        out
    }

    fn completions(&self, params: &Value) -> Value {
        let uri = params
            .get("textDocument")
            .and_then(|doc| doc.get("uri"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let index = Index::from_docs(&self.docs);
        let mut names: Vec<(String, u32)> =
            KEYWORDS.iter().map(|k| ((*k).to_string(), 14)).collect();
        let mut add = |label: String, kind: u32| {
            if !names.iter().any(|(existing, _)| existing == &label) {
                names.push((label, kind));
            }
        };
        for attr in MODULE_ATTRS {
            add((*attr).to_string(), 14);
        }
        for cell in STANDARD_CELLS {
            add((*cell).to_string(), 9);
        }
        let mut modules: Vec<String> = index.modules.keys().cloned().collect();
        modules.sort();
        for module in modules {
            add(module, 9);
        }
        let mut locals: Vec<(String, u32)> = Vec::new();
        for occ in &index.occurrences {
            if occ.loc.uri != uri {
                continue;
            }
            match occ.kind {
                OccKind::LocalDecl | OccKind::PortDecl | OccKind::InstanceDecl => {
                    locals.push((occ.name.clone(), 6));
                }
                _ => {}
            }
        }
        locals.sort();
        locals.dedup();
        for (name, kind) in locals {
            add(name, kind);
        }
        Value::Array(
            names
                .into_iter()
                .map(|(name, kind)| json!({ "label": name, "kind": kind }))
                .collect(),
        )
    }

    fn definition(&self, params: &Value) -> Value {
        let Some((uri, line, character)) = text_position(params) else {
            return Value::Null;
        };
        let index = Index::from_docs(&self.docs);
        let Some(symbol) = index.symbol_at(&uri, line, character) else {
            return Value::Null;
        };
        match index.symbol_definition(&symbol) {
            Some(loc) => json!({ "uri": loc.uri, "range": loc.range_json() }),
            None => Value::Null,
        }
    }

    fn references(&self, params: &Value) -> Value {
        let Some((uri, line, character)) = text_position(params) else {
            return json!([]);
        };
        let include_declaration = params
            .get("context")
            .and_then(|ctx| ctx.get("includeDeclaration"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let index = Index::from_docs(&self.docs);
        let Some(symbol) = index.symbol_at(&uri, line, character) else {
            return json!([]);
        };
        let locations: Vec<Value> = index
            .symbol_references(&symbol, include_declaration)
            .into_iter()
            .map(|loc| json!({ "uri": loc.uri, "range": loc.range_json() }))
            .collect();
        Value::Array(locations)
    }

    fn prepare_rename(&self, params: &Value) -> Result<Value, &'static str> {
        let (uri, line, character) =
            text_position(params).ok_or("prepareRename 缺少 textDocument 或 position")?;
        let index = Index::from_docs(&self.docs);
        let occ = index
            .occurrence_at(&uri, line, character)
            .ok_or("当前位置不是可重命名的符号")?;
        Ok(json!({
            "range": occ.loc.range_json(),
            "placeholder": occ.name
        }))
    }

    fn rename(&self, params: &Value) -> Result<Value, &'static str> {
        let (uri, line, character) =
            text_position(params).ok_or("rename 缺少 textDocument 或 position")?;
        let new_name = params
            .get("newName")
            .and_then(Value::as_str)
            .ok_or("rename 缺少 newName")?;
        if !is_valid_identifier(new_name) {
            return Err("新名称不是合法的 DSL 标识符");
        }
        let index = Index::from_docs(&self.docs);
        let symbol = index
            .symbol_at(&uri, line, character)
            .ok_or("当前位置不是可重命名的符号")?;
        if index.has_name_conflict(&symbol, new_name) {
            return Err("新名称与当前作用域中已有符号冲突");
        }
        let mut changes: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for loc in index.symbol_references(&symbol, true) {
            changes.entry(loc.uri.clone()).or_default().push(json!({
                "range": loc.range_json(),
                "newText": new_name
            }));
        }
        if changes.is_empty() {
            return Err("没有找到可重命名的符号");
        }
        Ok(json!({ "changes": changes }))
    }

    fn formatting(&self, params: &Value) -> Value {
        let Some(uri) = params
            .get("textDocument")
            .and_then(|doc| doc.get("uri"))
            .and_then(Value::as_str)
        else {
            return json!([]);
        };
        let Some(doc) = self.docs.iter().find(|doc| doc.uri == uri) else {
            return json!([]);
        };
        let options = params.get("options");
        let tab_size = options
            .and_then(|o| o.get("tabSize"))
            .and_then(Value::as_u64)
            .unwrap_or(2)
            .clamp(1, 16) as usize;
        let insert_spaces = options
            .and_then(|o| o.get("insertSpaces"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let formatted = format_source(&doc.source, tab_size, insert_spaces);
        if formatted == doc.source {
            return json!([]);
        }
        let (end_line, end_char) = end_position(&doc.source);
        json!([{
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": end_line, "character": end_char }
            },
            "newText": formatted
        }])
    }
}

impl Index {
    fn occurrence_at(&self, uri: &str, line: u32, character: u32) -> Option<&Occurrence> {
        self.occurrences
            .iter()
            .filter(|occ| occ.loc.uri == uri)
            .find(|occ| occ.loc.contains(line, character))
    }

    fn resolve_occurrence(&self, occ: &Occurrence) -> Symbol {
        match occ.kind {
            OccKind::ModuleDecl | OccKind::CellType => Symbol::Module(occ.name.clone()),
            OccKind::InstanceDecl => Symbol::Instance {
                module: occ.module.clone(),
                name: occ.name.clone(),
            },
            OccKind::PortKey => {
                let ty = occ.cell_ty.clone().unwrap_or_default();
                if self
                    .modules
                    .get(&ty)
                    .is_some_and(|module| module.ports.contains_key(&occ.name))
                {
                    Symbol::Signal {
                        module: ty,
                        name: occ.name.clone(),
                    }
                } else {
                    Symbol::UnresolvedPortKey {
                        cell_ty: ty,
                        name: occ.name.clone(),
                    }
                }
            }
            OccKind::PortDecl | OccKind::LocalDecl | OccKind::Use => Symbol::Signal {
                module: occ.module.clone(),
                name: occ.name.clone(),
            },
        }
    }

    fn symbol_at(&self, uri: &str, line: u32, character: u32) -> Option<Symbol> {
        self.occurrence_at(uri, line, character)
            .map(|occ| self.resolve_occurrence(occ))
    }

    fn symbol_definition(&self, symbol: &Symbol) -> Option<Loc> {
        match symbol {
            Symbol::Module(name) => self.modules.get(name).map(|m| m.loc.clone()),
            Symbol::Signal { module, name } => self
                .modules
                .get(module)
                .and_then(|m| m.locals.get(name))
                .cloned(),
            Symbol::Instance { module, name } => self
                .occurrences
                .iter()
                .find(|occ| {
                    occ.kind == OccKind::InstanceDecl && occ.module == *module && occ.name == *name
                })
                .map(|occ| occ.loc.clone()),
            Symbol::UnresolvedPortKey { cell_ty, name } => self
                .modules
                .get(cell_ty)
                .and_then(|m| m.ports.get(name))
                .cloned(),
        }
    }

    fn symbol_references(&self, symbol: &Symbol, include_declaration: bool) -> Vec<Loc> {
        let mut locs: Vec<Loc> = Vec::new();
        for occ in &self.occurrences {
            let is_decl = matches!(
                occ.kind,
                OccKind::ModuleDecl
                    | OccKind::PortDecl
                    | OccKind::LocalDecl
                    | OccKind::InstanceDecl
            );
            if is_decl && !include_declaration {
                continue;
            }
            let matched = match symbol {
                Symbol::Module(name) => {
                    occ.name == *name && matches!(occ.kind, OccKind::ModuleDecl | OccKind::CellType)
                }
                Symbol::Signal { module, name } => {
                    if occ.name != *name {
                        false
                    } else if occ.kind == OccKind::PortKey {
                        occ.cell_ty.as_deref() == Some(module.as_str())
                            && self
                                .modules
                                .get(module)
                                .is_some_and(|m| m.ports.contains_key(name))
                    } else {
                        occ.module == *module
                            && matches!(
                                occ.kind,
                                OccKind::PortDecl | OccKind::LocalDecl | OccKind::Use
                            )
                    }
                }
                Symbol::Instance { module, name } => {
                    occ.kind == OccKind::InstanceDecl && occ.module == *module && occ.name == *name
                }
                Symbol::UnresolvedPortKey { cell_ty, name } => {
                    occ.kind == OccKind::PortKey
                        && occ.cell_ty.as_deref() == Some(cell_ty.as_str())
                        && occ.name == *name
                }
            };
            if matched {
                locs.push(occ.loc.clone());
            }
        }
        locs.sort();
        locs.dedup();
        locs
    }

    fn has_name_conflict(&self, symbol: &Symbol, new_name: &str) -> bool {
        match symbol {
            Symbol::Module(name) => self.modules.contains_key(new_name) && new_name != name,
            Symbol::Signal { module, name } => {
                new_name != name
                    && self
                        .modules
                        .get(module)
                        .is_some_and(|m| m.locals.contains_key(new_name))
            }
            Symbol::Instance { module, name } => {
                new_name != name
                    && self.occurrences.iter().any(|occ| {
                        occ.kind == OccKind::InstanceDecl
                            && occ.module == *module
                            && occ.name == new_name
                    })
            }
            Symbol::UnresolvedPortKey { .. } => false,
        }
    }
}

fn is_valid_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !KEYWORDS.contains(&name) && Kw::parse_kw(name).is_none()
}

fn strip_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

fn source_line(source: &str, line_1based: usize) -> &str {
    source
        .split('\n')
        .nth(line_1based.saturating_sub(1))
        .map(strip_cr)
        .unwrap_or("")
}

/// 把 0-based 的字符列号换算为 UTF-16 code unit 偏移。
fn utf16_col(line: &str, char_col: u32) -> u32 {
    line.chars()
        .take(char_col as usize)
        .map(|c| c.len_utf16() as u32)
        .sum()
}

fn token_loc(doc: &Document, token: &Token, lines: &[&str], name: &str) -> Loc {
    let line_text = lines
        .get(token.span.line.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("");
    let start = utf16_col(line_text, token.span.col.saturating_sub(1));
    let len = name.encode_utf16().count() as u32;
    Loc {
        uri: doc.uri.clone(),
        line: token.span.line.saturating_sub(1),
        start,
        end: start + len,
    }
}

fn ident_at(tokens: &[Token], i: usize, lines: &[&str], doc: &Document) -> Option<(String, Loc)> {
    let token = tokens.get(i)?;
    let TokKind::Ident(name) = &token.kind else {
        return None;
    };
    Some((name.clone(), token_loc(doc, token, lines, name)))
}

fn is_punct(token: &Token, p: &str) -> bool {
    matches!(&token.kind, TokKind::Punct(x) if *x == p)
}

fn is_kw(token: &Token, k: Kw) -> bool {
    matches!(token.kind, TokKind::Kw(x) if x == k)
}

fn skip_balanced(tokens: &[Token], start: usize, open: &str, close: &str) -> usize {
    let mut depth = 0i32;
    let mut i = start;
    while i < tokens.len() {
        if is_punct(&tokens[i], open) {
            depth += 1;
        } else if is_punct(&tokens[i], close) {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    i
}

fn text_position(params: &Value) -> Option<(String, u32, u32)> {
    let uri = params
        .get("textDocument")
        .and_then(|doc| doc.get("uri"))
        .and_then(Value::as_str)?
        .to_string();
    let pos = params.get("position")?;
    let line = pos.get("line").and_then(Value::as_u64)? as u32;
    let character = pos.get("character").and_then(Value::as_u64)? as u32;
    Some((uri, line, character))
}

fn format_source(source: &str, tab_size: usize, insert_spaces: bool) -> String {
    let unit = if insert_spaces {
        " ".repeat(tab_size.max(1))
    } else {
        "\t".to_string()
    };
    let mut out: Vec<String> = Vec::new();
    let mut depth = 0i32;
    let mut in_block_comment = false;
    for raw in source.split('\n') {
        let line = strip_cr(raw);
        let trimmed_end = line.trim_end();
        if trimmed_end.trim().is_empty() {
            if !out.is_empty() && out.last().is_some_and(|last| !last.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        let trimmed_start = trimmed_end.trim_start();
        let starts_in_comment = in_block_comment;
        let leading_closes = if starts_in_comment {
            0
        } else {
            trimmed_start.chars().take_while(|c| *c == '}').count()
        };
        let line_depth = (depth - leading_closes as i32).max(0) as usize;
        let delta = brace_delta(trimmed_end, &mut in_block_comment, starts_in_comment);
        out.push(format!("{}{}", unit.repeat(line_depth), trimmed_start));
        depth = (depth + delta).max(0);
    }
    while out.last().is_some_and(|line| line.is_empty()) {
        out.pop();
    }
    if out.is_empty() {
        String::new()
    } else {
        let mut result = out.join("\n");
        result.push('\n');
        result
    }
}

/// 统计一行里不在字符串/注释中的花括号净增量，并维护跨行块注释状态。
fn brace_delta(line: &str, in_block_comment: &mut bool, started_in_comment: bool) -> i32 {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    let mut delta = 0;
    let mut in_string = false;
    if started_in_comment {
        // 块注释延续到本行时，先找本行内的 `*/`。
        while i + 1 < chars.len() {
            if chars[i] == '*' && chars[i + 1] == '/' {
                *in_block_comment = false;
                i += 2;
                break;
            }
            i += 1;
        }
        // 本行没有找到结束标记，整行仍在块注释里。
        if *in_block_comment && !(i >= 1 && chars.get(i - 1) == Some(&'/')) {
            return 0;
        }
        if *in_block_comment {
            return 0;
        }
    }
    while i < chars.len() {
        let c = chars[i];
        if *in_block_comment {
            if c == '*' && i + 1 < chars.len() && chars[i + 1] == '/' {
                *in_block_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_string {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '/' {
            break;
        }
        if c == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            *in_block_comment = true;
            i += 2;
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => delta += 1,
            '}' => delta -= 1,
            _ => {}
        }
        i += 1;
    }
    delta
}

fn end_position(source: &str) -> (u32, u32) {
    let mut line = 0u32;
    let mut last = "";
    for (index, text) in source.split('\n').enumerate() {
        line = index as u32;
        last = strip_cr(text);
    }
    (line, utf16_col(last, last.chars().count() as u32))
}

fn response(message: &Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": message.get("id").cloned().unwrap_or(Value::Null),
        "result": result,
    })
}

fn error_response(message: &Value, code: i64, text: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": message.get("id").cloned().unwrap_or(Value::Null),
        "error": { "code": code, "message": text }
    })
}

fn uri_to_path(uri: &str) -> PathBuf {
    let raw = uri
        .strip_prefix("file://localhost")
        .or_else(|| uri.strip_prefix("file://"))
        .unwrap_or(uri);
    let decoded = percent_decode(raw);
    let trimmed = if decoded.starts_with('/') && decoded.as_bytes().get(2) == Some(&b':') {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    PathBuf::from(trimmed)
}

fn normalize_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

#[cfg(test)]
fn file_name(uri: &str) -> String {
    uri_to_path(uri)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("input.rf")
        .to_string()
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push(high * 16 + low);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn read_message(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).ok()?;
        if read == 0 {
            return None;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length:") {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let mut body = vec![0u8; length?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn write_message(writer: &mut impl Write, message: &Value) -> io::Result<()> {
    let mut body = serde_json::to_vec(message).unwrap_or_else(|_| b"null".to_vec());
    body.push(b'\n');
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server() -> Server {
        Server {
            root: PathBuf::from("."),
            docs: Vec::new(),
            active: None,
            exit: false,
        }
    }

    fn request(method: &str, params: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
    }

    fn open(server: &mut Server, uri: &str, text: &str) -> Vec<Value> {
        server.handle(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": { "uri": uri, "text": text }
            }
        }))
    }

    fn pos(uri: &str, line: u32, character: u32) -> Value {
        json!({ "textDocument": { "uri": uri }, "position": { "line": line, "character": character } })
    }

    #[test]
    fn initialize_advertises_all_capabilities() {
        let mut server = server();
        let reply = server.handle(&request("initialize", json!({})));
        assert_eq!(reply.len(), 1);
        let caps = &reply[0]["result"]["capabilities"];
        assert_eq!(caps["textDocumentSync"], 1);
        assert!(caps["completionProvider"].is_object());
        assert_eq!(caps["definitionProvider"], true);
        assert_eq!(caps["referencesProvider"], true);
        assert!(caps["renameProvider"].is_object());
        assert_eq!(caps["documentFormattingProvider"], true);
        assert_eq!(reply[0]["result"]["serverInfo"]["name"], "redforge-lsp");
    }

    #[test]
    fn did_open_returns_publish_diagnostics() {
        let mut server = server();
        let reply = open(
            &mut server,
            "file:///tmp/good.rf",
            "module m(input a, output y) { assign y = ~a; }",
        );
        assert_eq!(reply[0]["method"], "textDocument/publishDiagnostics");
        assert_eq!(reply[0]["params"]["uri"], "file:///tmp/good.rf");
        assert!(reply[0]["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    #[test]
    fn syntax_error_maps_to_zero_based_position() {
        let mut server = server();
        let reply = open(
            &mut server,
            "file:///tmp/bad.rf",
            "module m(input a, output y) { assign y = ; }",
        );
        let diagnostics = reply[0]["params"]["diagnostics"].as_array().unwrap();
        assert!(!diagnostics.is_empty());
        assert_eq!(diagnostics[0]["severity"], 1);
        assert_eq!(diagnostics[0]["range"]["start"]["line"], 0);
    }

    #[test]
    fn diagnostic_columns_use_utf16() {
        let mut server = server();
        let reply = open(
            &mut server,
            "file:///tmp/emoji.rf",
            "// 😀 note\nmodule m(input a, output y) { assign y = ; }",
        );
        let diagnostics = reply[0]["params"]["diagnostics"].as_array().unwrap();
        assert!(!diagnostics.is_empty());
        assert_eq!(diagnostics[0]["range"]["start"]["line"], 1);
        assert!(
            diagnostics[0]["range"]["start"]["character"]
                .as_u64()
                .unwrap()
                > 0
        );
    }

    #[test]
    fn multi_file_diagnostics_stay_in_their_file() {
        let mut server = server();
        server.upsert(
            "file:///tmp/a.rf",
            "module a(input x, output y) { assign y = x; }",
        );
        let reply = open(
            &mut server,
            "file:///tmp/b.rf",
            "module b(input x, output y) { assign y = z; }",
        );
        let a = reply
            .iter()
            .find(|msg| msg["params"]["uri"] == "file:///tmp/a.rf")
            .unwrap();
        let b = reply
            .iter()
            .find(|msg| msg["params"]["uri"] == "file:///tmp/b.rf")
            .unwrap();
        assert!(a["params"]["diagnostics"].as_array().unwrap().is_empty());
        assert!(!b["params"]["diagnostics"].as_array().unwrap().is_empty());
    }

    #[test]
    fn completion_contains_keywords_and_declared_names() {
        let mut server = server();
        server.upsert(
            "file:///tmp/m.rf",
            "module m(input start, output done) { assign done = start; }",
        );
        let result = server.completions(&json!({ "textDocument": { "uri": "file:///tmp/m.rf" } }));
        let labels: Vec<&str> = result
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect();
        assert!(labels.contains(&"module"));
        assert!(labels.contains(&"start"));
        assert!(labels.contains(&"done"));
        assert!(labels.contains(&"function"));
        assert!(labels.contains(&"integer"));
        assert!(labels.contains(&"genvar"));
        assert!(labels.contains(&"cell"));
        assert!(labels.contains(&"@redstone"));
        for cell in [
            "rs_not", "rs_buf", "rs_and2", "rs_or2", "rs_xor2", "rs_nand2", "rs_nor2", "rs_mux2",
            "rs_dff",
        ] {
            assert!(labels.contains(&cell), "completion should offer {cell}");
        }
    }

    #[test]
    fn definition_and_rename_cover_functions_and_loop_variables() {
        let mut server = server();
        let uri = "file:///tmp/f.rf";
        server.upsert(
            uri,
            "module m(input [3:0] a, input [3:0] b, output [3:0] y) {\n  function [3:0] add4(input [3:0] x, input [3:0] z) {\n    add4 = x + z;\n  }\n  wire [3:0] p;\n  assign p = add4(a, b);\n  genvar i;\n  for (i = 0; i < 4; i = i + 1) {\n    assign y[i] = p[i];\n  }\n}\n",
        );
        // 函数调用 `add4` 与函数体里的返回变量都跳转到函数声明。
        let call = server.handle(&request("textDocument/definition", pos(uri, 5, 14)));
        assert_eq!(call[0]["result"]["uri"], uri);
        assert_eq!(call[0]["result"]["range"]["start"]["line"], 1);
        assert_eq!(call[0]["result"]["range"]["start"]["character"], 17);
        let ret = server.handle(&request("textDocument/definition", pos(uri, 2, 5)));
        assert_eq!(ret[0]["result"]["range"]["start"]["line"], 1);
        assert_eq!(ret[0]["result"]["range"]["start"]["character"], 17);

        // 参数 `x` 的使用跳转到函数参数声明。
        let param = server.handle(&request("textDocument/definition", pos(uri, 2, 11)));
        assert_eq!(param[0]["result"]["range"]["start"]["line"], 1);
        assert_eq!(param[0]["result"]["range"]["start"]["character"], 34);

        // 重命名函数覆盖声明、返回赋值与调用点。
        let renamed = server.handle(&request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": 1, "character": 18 },
                "newName": "sum4"
            }),
        ));
        let edits = renamed[0]["result"]["changes"][uri].as_array().unwrap();
        assert_eq!(edits.len(), 3);
        assert!(edits.iter().all(|edit| edit["newText"] == "sum4"));

        // 循环变量 `i` 声明 + for 头/循环体内的引用都可跳转并重命名。
        let loop_def = server.handle(&request("textDocument/definition", pos(uri, 8, 13)));
        assert_eq!(loop_def[0]["result"]["range"]["start"]["line"], 6);
        assert_eq!(loop_def[0]["result"]["range"]["start"]["character"], 9);
        let loop_rename = server.handle(&request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": 6, "character": 9 },
                "newName": "idx"
            }),
        ));
        let loop_edits = loop_rename[0]["result"]["changes"][uri].as_array().unwrap();
        assert_eq!(loop_edits.len(), 7);
        assert!(loop_edits.iter().all(|edit| edit["newText"] == "idx"));
    }

    #[test]
    fn completion_scans_all_open_documents_for_modules() {
        let mut server = server();
        server.upsert(
            "file:///tmp/child.rf",
            "module child(input x, output y) { assign y = ~x; }",
        );
        server.upsert(
            "file:///tmp/top.rf",
            "module top(input a, output y) { cell child u(.x(a), .y(y)); }",
        );
        let result =
            server.completions(&json!({ "textDocument": { "uri": "file:///tmp/top.rf" } }));
        let labels: Vec<&str> = result
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect();
        assert!(labels.contains(&"child"));
    }

    #[test]
    fn definition_jumps_to_signal_declaration() {
        let mut server = server();
        server.upsert(
            "file:///tmp/m.rf",
            "module m(input a, output y) {\n  wire t;\n  assign t = ~a;\n  assign y = t;\n}\n",
        );
        // 第二处 `t`（assign y = t）跳到声明 `wire t;`
        let reply = server.handle(&request(
            "textDocument/definition",
            pos("file:///tmp/m.rf", 3, 13),
        ));
        assert_eq!(reply[0]["result"]["uri"], "file:///tmp/m.rf");
        assert_eq!(reply[0]["result"]["range"]["start"]["line"], 1);
        assert_eq!(reply[0]["result"]["range"]["start"]["character"], 7);
    }

    #[test]
    fn definition_crosses_files_for_modules_ports_and_port_keys() {
        let mut server = server();
        server.upsert(
            "file:///tmp/child.rf",
            "module child(input x, output y) { assign y = ~x; }\n",
        );
        server.upsert(
            "file:///tmp/top.rf",
            "module top(input a, output y) {\n  cell child u(.x(a), .y(y));\n}\n",
        );
        // cell 类型 child 跳转到 child.rf
        let module = server.handle(&request(
            "textDocument/definition",
            pos("file:///tmp/top.rf", 1, 9),
        ));
        assert_eq!(module[0]["result"]["uri"], "file:///tmp/child.rf");
        assert_eq!(module[0]["result"]["range"]["start"]["line"], 0);
        // `.x` 端口键跳转到 child 的 input x 声明
        let port = server.handle(&request(
            "textDocument/definition",
            pos("file:///tmp/top.rf", 1, 16),
        ));
        assert_eq!(port[0]["result"]["uri"], "file:///tmp/child.rf");
        assert_eq!(port[0]["result"]["range"]["start"]["character"], 19);
    }

    #[test]
    fn references_find_local_uses_but_not_other_modules() {
        let mut server = server();
        server.upsert(
            "file:///tmp/m.rf",
            "module m(input a, output y) {\n  wire t;\n  assign t = a;\n  assign y = t;\n}\nmodule n(input a, output y) { assign y = a; }\n",
        );
        let reply = server.handle(&request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": "file:///tmp/m.rf" },
                "position": { "line": 1, "character": 7 },
                "context": { "includeDeclaration": true }
            }),
        ));
        let locs = reply[0]["result"].as_array().unwrap();
        assert_eq!(locs.len(), 3);
        assert!(locs.iter().all(|loc| loc["uri"] == "file:///tmp/m.rf"));

        let without_decl = server.handle(&request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": "file:///tmp/m.rf" },
                "position": { "line": 1, "character": 7 },
                "context": { "includeDeclaration": false }
            }),
        ));
        assert_eq!(without_decl[0]["result"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn references_for_port_include_instance_port_keys() {
        let mut server = server();
        server.upsert(
            "file:///tmp/child.rf",
            "module child(input x, output y) { assign y = ~x; }\n",
        );
        server.upsert(
            "file:///tmp/top.rf",
            "module top(input a, output z) { cell child u(.x(a), .y(z)); }\n",
        );
        let reply = server.handle(&request(
            "textDocument/references",
            json!({
                "textDocument": { "uri": "file:///tmp/child.rf" },
                "position": { "line": 0, "character": 19 },
                "context": { "includeDeclaration": true }
            }),
        ));
        let locs = reply[0]["result"].as_array().unwrap();
        assert_eq!(locs.len(), 3);
        assert_eq!(
            locs.iter()
                .filter(|loc| loc["uri"] == "file:///tmp/top.rf")
                .count(),
            1
        );
    }

    #[test]
    fn rename_signal_updates_module_uses_only() {
        let mut server = server();
        let uri = "file:///tmp/m.rf";
        server.upsert(
            uri,
            "module m(input a, output y) {\n  wire t;\n  assign t = a;\n  assign y = t;\n}\n",
        );
        let reply = server.handle(&request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": 1, "character": 7 },
                "newName": "tmp"
            }),
        ));
        let edits = reply[0]["result"]["changes"][uri].as_array().unwrap();
        assert_eq!(edits.len(), 3);
        assert!(edits.iter().all(|edit| edit["newText"] == "tmp"));
    }

    #[test]
    fn rename_port_also_updates_parent_port_keys() {
        let mut server = server();
        let child = "file:///tmp/child.rf";
        let top = "file:///tmp/top.rf";
        server.upsert(
            child,
            "module child(input x, output y) { assign y = ~x; }\n",
        );
        server.upsert(
            top,
            "module top(input a, output z) { cell child u(.x(a), .y(z)); }\n",
        );
        let reply = server.handle(&request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": child },
                "position": { "line": 0, "character": 19 },
                "newName": "inp"
            }),
        ));
        let changes = &reply[0]["result"]["changes"];
        assert_eq!(changes[child].as_array().unwrap().len(), 2);
        assert_eq!(changes[top].as_array().unwrap().len(), 1);
        assert_eq!(changes[top][0]["newText"], "inp");
    }

    #[test]
    fn rename_rejects_keywords_and_conflicts() {
        let mut server = server();
        let uri = "file:///tmp/m.rf";
        server.upsert(
            uri,
            "module m(input a, output y) { wire t; assign t = a; assign y = t; }\n",
        );
        let keyword = server.handle(&request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": 0, "character": 35 },
                "newName": "module"
            }),
        ));
        assert!(keyword[0].get("result").is_none());
        assert_eq!(keyword[0]["error"]["code"], -32602);

        let conflict = server.handle(&request(
            "textDocument/rename",
            json!({
                "textDocument": { "uri": uri },
                "position": { "line": 0, "character": 35 },
                "newName": "a"
            }),
        ));
        assert!(conflict[0].get("result").is_none());
    }

    #[test]
    fn prepare_rename_returns_range() {
        let mut server = server();
        let uri = "file:///tmp/m.rf";
        server.upsert(
            uri,
            "module m(input a, output y) { wire t; assign t = a; assign y = t; }\n",
        );
        let reply = server.handle(&request("textDocument/prepareRename", pos(uri, 0, 35)));
        assert_eq!(reply[0]["result"]["placeholder"], "t");
        assert_eq!(reply[0]["result"]["range"]["start"]["character"], 35);
        assert_eq!(reply[0]["result"]["range"]["end"]["character"], 36);
    }

    #[test]
    fn formatting_normalizes_indentation_and_trailing_newline() {
        let mut server = server();
        let uri = "file:///tmp/m.rf";
        let source =
            "module m(input a, output y) {\nwire t;\n  assign t = a;\n\n\nassign y = t;\n}";
        server.upsert(uri, source);
        let reply = server.handle(&request(
            "textDocument/formatting",
            json!({
                "textDocument": { "uri": uri },
                "options": { "tabSize": 2, "insertSpaces": true }
            }),
        ));
        let edits = reply[0]["result"].as_array().unwrap();
        assert_eq!(edits.len(), 1);
        let expected =
            "module m(input a, output y) {\n  wire t;\n  assign t = a;\n\n  assign y = t;\n}\n";
        assert_eq!(edits[0]["newText"], expected);
        let end = &edits[0]["range"]["end"];
        assert_eq!(end["line"], 6);
        assert_eq!(end["character"], 1);
    }

    #[test]
    fn formatting_ignores_braces_in_comments_and_strings() {
        let source = "module m {\n// } not a close\n/* {\n   } */\nwire a;\n}\n";
        let formatted = format_source(source, 2, true);
        assert_eq!(
            formatted,
            "module m {\n  // } not a close\n  /* {\n  } */\n  wire a;\n}\n"
        );
    }

    #[test]
    fn percent_decoding_handles_chinese_paths() {
        assert_eq!(file_name("file:///C:/%E9%A1%B9%E7%9B%AE/a.rf"), "a.rf");
    }

    #[test]
    fn windows_file_uri_converts_to_drive_path() {
        let path = uri_to_path("file:///C:/Users/test/a.rf");
        assert_eq!(path, PathBuf::from("C:/Users/test/a.rf"));
    }

    #[test]
    fn read_write_message_round_trips() {
        let message = json!({ "jsonrpc": "2.0", "id": 7, "result": { "ok": true } });
        let mut buffer = Vec::new();
        write_message(&mut buffer, &message).unwrap();
        let mut reader = BufReader::new(buffer.as_slice());
        assert_eq!(read_message(&mut reader).unwrap(), message);
    }
}
