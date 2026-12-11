//! RedForge LSP Server（stdio）。
//!
//! 这是一个只做编译诊断的最小 Language Server：编辑器每次打开/修改/保存 `.rf`
//! 文件，它就把当前打开的文件当成一个工程重新编译，并把诊断按 LSP 的
//! `textDocument/publishDiagnostics` 推回编辑器。补全只提供关键字和已声明信号，
//! 不做语义级推断。
//!
//! 协议是 LSP 标准的 `Content-Length` 头 + JSON-RPC 2.0 正文。stdout 只写协议
//! 消息，任何日志都写 stderr。

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{json, Value};

use redforge_core::diag::Level;
use redforge_core::project::{self, ProjectFile};

const KEYWORDS: &[&str] = &[
    "module", "input", "output", "wire", "reg", "assign", "always", "posedge", "negedge", "or",
    "and", "not", "xor", "if", "else", "case", "endcase", "default", "begin", "end", "initial",
];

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
                        "completionProvider": { "triggerCharacters": [" "] }
                    },
                    "serverInfo": { "name": "redforge-lsp", "version": env!("CARGO_PKG_VERSION") }
                }),
            )),
            "initialized" | "workspace/didChangeConfiguration" => {}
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
            _ => {
                if message.get("id").is_some() {
                    out.push(json!({
                        "jsonrpc": "2.0",
                        "id": message.get("id").cloned().unwrap_or(Value::Null),
                        "error": { "code": -32601, "message": format!("未支持的方法 `{method}`") }
                    }));
                }
            }
        }
        out
    }

    /// 工程内的文件用相对路径当编译单元名，工程外的回退到文件名。
    fn doc_name(&self, uri: &str) -> String {
        let path = PathBuf::from(percent_decode(uri.strip_prefix("file://").unwrap_or(uri)));
        if let Ok(relative) = path.strip_prefix(&self.root) {
            let name = relative.to_string_lossy().replace('\\', "/");
            if !name.is_empty() {
                return name;
            }
        }
        file_name(uri)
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
                let item = json!({
                    "range": {
                        "start": { "line": line.saturating_sub(1), "character": col.saturating_sub(1) },
                        "end": { "line": line.saturating_sub(1), "character": col }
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
        let mut names: Vec<String> = KEYWORDS.iter().map(|k| (*k).to_string()).collect();
        if let Some(doc) = self.docs.iter().find(|doc| doc.uri == uri) {
            for name in declared_names(&doc.source) {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        Value::Array(
            names
                .into_iter()
                .map(|name| json!({ "label": name, "kind": 14 }))
                .collect(),
        )
    }
}

/// 从模块端口/信号声明里粗略收集标识符，供补全使用。
fn declared_names(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    for keyword in ["input", "output", "wire", "reg"] {
        let mut rest = source;
        while let Some(start) = find_word(rest, keyword) {
            rest = &rest[start + keyword.len()..];
            let end = rest.find([')', ';', '{']).unwrap_or(rest.len());
            for token in rest[..end].split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
                if !token.is_empty() && !token.chars().next().unwrap().is_ascii_digit() {
                    names.push(token.to_string());
                }
            }
        }
    }
    names
}

fn find_word(haystack: &str, word: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let is_ident = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut from = 0;
    while let Some(offset) = haystack[from..].find(word) {
        let start = from + offset;
        let end = start + word.len();
        let before_ok = start == 0 || !is_ident(bytes[start - 1]);
        let after_ok = end >= bytes.len() || !is_ident(bytes[end]);
        if before_ok && after_ok {
            return Some(start);
        }
        from = start + word.len();
    }
    None
}

fn response(message: &Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": message.get("id").cloned().unwrap_or(Value::Null),
        "result": result,
    })
}

fn file_name(uri: &str) -> String {
    let path = percent_decode(uri.strip_prefix("file://").unwrap_or(uri));
    Path::new(&path)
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

    #[test]
    fn initialize_advertises_sync_and_completion() {
        let mut server = server();
        let reply = server.handle(&request("initialize", json!({})));
        assert_eq!(reply.len(), 1);
        assert_eq!(reply[0]["result"]["capabilities"]["textDocumentSync"], 1);
        assert!(reply[0]["result"]["capabilities"]["completionProvider"].is_object());
        assert_eq!(reply[0]["result"]["serverInfo"]["name"], "redforge-lsp");
    }

    #[test]
    fn did_open_returns_publish_diagnostics() {
        let mut server = server();
        let reply = server.handle(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": "file:///tmp/good.rf",
                    "text": "module m(input a, output y) { assign y = ~a; }"
                }
            }
        }));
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
        let reply = server.handle(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": "file:///tmp/bad.rf",
                    "text": "module m(input a, output y) { assign y = ; }"
                }
            }
        }));
        let diagnostics = reply[0]["params"]["diagnostics"].as_array().unwrap();
        assert!(!diagnostics.is_empty());
        assert_eq!(diagnostics[0]["severity"], 1);
        assert_eq!(diagnostics[0]["range"]["start"]["line"], 0);
    }

    #[test]
    fn multi_file_diagnostics_stay_in_their_file() {
        let mut server = server();
        server.upsert(
            "file:///tmp/a.rf",
            "module a(input x, output y) { assign y = x; }",
        );
        let reply = server.handle(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": "file:///tmp/b.rf",
                    "text": "module b(input x, output y) { assign y = z; }"
                }
            }
        }));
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
    }

    #[test]
    fn percent_decoding_handles_chinese_paths() {
        assert_eq!(file_name("file:///C:/%E9%A1%B9%E7%9B%AE/a.rf"), "a.rf");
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
