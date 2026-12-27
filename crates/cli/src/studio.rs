//! RedForge Studio：本地图形工作台。
//!
//! `redforge gui` 在 `127.0.0.1` 上启动一个只服务本机的 HTTP 面板，用浏览器
//! 打开。它不引入任何前端构建链：HTML/CSS/JS 通过 `include_str!` 编进二进制，
//! 后端直接调用 `redforge-core` 完成编译、物理构建和 `.schem` 导出。
//!
//! 选这个形态而不是原生窗口，是为了先把「编辑器 + 诊断 + 布局预览」这条闭环
//! 做通；页面本身不依赖外部 CDN，之后要套 Tauri 或其他桌面壳时可以直接复用。

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};

use redforge_core::ir::{Direction, Netlist};
use redforge_core::physical::build::{
    build_report_with_options, BuildAttempt, BuildError, BuildFailure, Built, LayoutStrategy,
};
use redforge_core::physical::PhysicalBlock;
use redforge_core::physical::PhysicalGrid;
use redforge_core::project::ProjectFile;
use redforge_core::{sim, ExportOptions};

use crate::engine::{
    analyze, diags_json, input_value, input_values_json, output_values_json, port_list, ports_json,
    stats_json,
};

const INDEX_HTML: &str = include_str!("../assets/studio.html");
const STUDIO_CSS: &str = include_str!("../assets/studio.css");
const STUDIO_JS: &str = include_str!("../assets/studio.js");

/// 启动图形工作台。参数已经去掉 `gui` / `studio` 子命令本身。
pub fn run(args: &[String]) -> ExitCode {
    let mut port = 7878u16;
    let mut open = true;
    let mut root = env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "--port" | "-p" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("--port 需要一个端口号");
                    return ExitCode::from(2);
                };
                match value.parse() {
                    Ok(p) => {
                        port = p;
                        i += 2;
                    }
                    Err(_) => {
                        eprintln!("端口号不合法: {value}");
                        return ExitCode::from(2);
                    }
                }
            }
            "--no-open" => {
                open = false;
                i += 1;
            }
            "--dir" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("--dir 需要一个目录");
                    return ExitCode::from(2);
                };
                root = PathBuf::from(value);
                i += 2;
            }
            "-h" | "--help" => {
                help();
                return ExitCode::SUCCESS;
            }
            other if other.starts_with("--port=") => {
                let value = &other["--port=".len()..];
                match value.parse() {
                    Ok(p) => {
                        port = p;
                        i += 1;
                    }
                    Err(_) => {
                        eprintln!("端口号不合法: {value}");
                        return ExitCode::from(2);
                    }
                }
            }
            other if other.starts_with("--dir=") => {
                root = PathBuf::from(&other["--dir=".len()..]);
                i += 1;
            }
            other => {
                eprintln!("未知参数 `{other}`");
                help();
                return ExitCode::from(2);
            }
        }
    }

    let mut bound = None;
    for offset in 0..20u16 {
        let candidate = port.saturating_add(offset);
        if let Ok(listener) = TcpListener::bind(("127.0.0.1", candidate)) {
            bound = Some((listener, candidate));
            break;
        }
    }
    let Some((listener, port)) = bound else {
        eprintln!("无法在 127.0.0.1:{port} 附近找到可用端口");
        return ExitCode::from(1);
    };

    let url = format!("http://127.0.0.1:{port}/");
    println!("RedForge Studio 已启动：{url}");
    println!("项目目录：{}", root.display());
    println!("按 Ctrl+C 停止。");
    if open {
        if let Err(e) = open_browser(&url) {
            eprintln!("无法自动打开浏览器（{e}），请手动访问 {url}");
        }
    }

    let root = Arc::new(root);
    for incoming in listener.incoming() {
        match incoming {
            Ok(stream) => {
                let root = Arc::clone(&root);
                thread::spawn(move || handle(stream, root.as_path()));
            }
            Err(e) => eprintln!("[studio] 接受连接失败: {e}"),
        }
    }
    ExitCode::SUCCESS
}

fn help() {
    eprintln!(
        "redforge gui —— 本地图形工作台\n\
         \n\
         用法:\n\
         \x20 redforge gui [--port N] [--no-open] [--dir DIR]\n\
         \n\
         \x20 --port N    监听端口（默认 7878，被占用时自动顺延）\n\
         \x20 --no-open   不自动打开浏览器\n\
         \x20 --dir DIR   项目目录（默认当前目录，用于读取 examples/）"
    );
}

fn open_browser(url: &str) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .map(|_| ())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(url).spawn().map(|_| ())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(url).spawn().map(|_| ())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
    {
        let _ = url;
        Ok(())
    }
}

fn handle(mut stream: TcpStream, root: &Path) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
    let request = match read_request(&mut stream) {
        Ok(r) => r,
        Err(e) => {
            let _ = write_response(&mut stream, json_response(400, &json!({ "error": e })));
            return;
        }
    };
    let response = route(&request, root);
    if let Err(e) = write_response(&mut stream, response) {
        eprintln!("[studio] 写响应失败: {e}");
    }
}

struct Request {
    method: String,
    path: String,
    query: String,
    body: Vec<u8>,
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

fn route(request: &Request, root: &Path) -> Response {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => {
            asset_response(INDEX_HTML.as_bytes(), "text/html; charset=utf-8")
        }
        ("GET", "/studio.css") => asset_response(STUDIO_CSS.as_bytes(), "text/css; charset=utf-8"),
        ("GET", "/studio.js") => asset_response(
            STUDIO_JS.as_bytes(),
            "application/javascript; charset=utf-8",
        ),
        ("GET", "/api/health") => json_response(
            200,
            &json!({ "ok": true, "name": "redforge-studio", "version": env!("CARGO_PKG_VERSION") }),
        ),
        ("GET", "/api/examples") => json_response(200, &list_examples(root)),
        ("GET", "/api/example") => example_response(request, root),
        ("GET", "/api/project") => project_response(root),
        ("POST", "/api/compile") => compile_response(request),
        ("POST", "/api/eval") => eval_response(request),
        ("POST", "/api/wave") => wave_response(request),
        ("POST", "/api/physical") => physical_response(request, root),
        ("POST", "/api/dot_matrix") => dot_matrix_response(request, root),
        ("POST", "/api/save") => save_response(request, root),
        ("GET", "/favicon.ico") => Response {
            status: 204,
            content_type: "text/plain",
            body: Vec::new(),
        },
        _ => json_response(404, &json!({ "error": "not found" })),
    }
}

fn list_examples(root: &Path) -> Value {
    let mut names = Vec::new();
    if let Ok(entries) = fs::read_dir(root.join("examples")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("rf") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    names.push(stem.to_string());
                }
            }
        }
    }
    names.sort();
    json!(names)
}

fn example_response(request: &Request, root: &Path) -> Response {
    let Some(raw) = query_param(&request.query, "name") else {
        return json_response(400, &json!({ "error": "缺少 name 参数" }));
    };
    let Some(stem) = safe_stem(&raw) else {
        return json_response(400, &json!({ "error": "非法示例名" }));
    };
    let path = root.join("examples").join(format!("{stem}.rf"));
    match fs::read_to_string(&path) {
        Ok(source) => json_response(200, &json!({ "name": stem, "source": source })),
        Err(e) => json_response(
            404,
            &json!({ "error": format!("无法读取 {}: {e}", path.display()) }),
        ),
    }
}

#[derive(Deserialize)]
struct FileInput {
    name: String,
    #[serde(default)]
    source: String,
}

#[derive(Deserialize)]
struct SourceRequest {
    #[serde(default)]
    files: Vec<FileInput>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    top: Option<String>,
}

impl SourceRequest {
    fn project(&self) -> Vec<ProjectFile> {
        project_files(&self.files, &self.source)
    }
}

#[derive(Deserialize)]
struct PhysicalRequest {
    #[serde(default)]
    files: Vec<FileInput>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    top: Option<String>,
    #[serde(default = "default_true")]
    save: bool,
    /// `auto` / `layered` / `linear`；缺省自动。
    #[serde(default)]
    layout: Option<String>,
}

impl PhysicalRequest {
    fn project(&self) -> Vec<ProjectFile> {
        project_files(&self.files, &self.source)
    }
}

#[derive(Deserialize)]
struct DotMatrixRequest {
    #[serde(default)]
    size: Option<Value>,
    #[serde(default = "default_true")]
    save: bool,
    /// 相对工程根目录的输出基名；缺省 `redforge-out/dot_matrix_<dim>`。
    #[serde(default)]
    out: Option<String>,
    /// 显式 `x,y,z` 粘贴原点；缺省取 `RF_SPEC_ORIGIN` 或默认值。
    #[serde(default)]
    origin: Option<String>,
    /// 可选：内置 64 字符 8×8 字库文本，追加文本页用例到 spec（8×8 / 16×16）。
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct SaveRequest {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    path: Option<String>,
    source: String,
}

#[derive(Deserialize)]
struct EvalRequest {
    #[serde(default)]
    files: Vec<FileInput>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    top: Option<String>,
    #[serde(default)]
    inputs: BTreeMap<String, Value>,
}

impl EvalRequest {
    fn project(&self) -> Vec<ProjectFile> {
        project_files(&self.files, &self.source)
    }
}

#[derive(Deserialize)]
struct WaveRequest {
    #[serde(default)]
    files: Vec<FileInput>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    top: Option<String>,
    #[serde(default)]
    ticks: usize,
    #[serde(default)]
    stimulus: BTreeMap<String, Vec<u64>>,
}

impl WaveRequest {
    fn project(&self) -> Vec<ProjectFile> {
        project_files(&self.files, &self.source)
    }
}

fn project_files(files: &[FileInput], source: &Option<String>) -> Vec<ProjectFile> {
    if files.is_empty() {
        vec![ProjectFile::new(
            "editor.rf",
            source.clone().unwrap_or_default(),
        )]
    } else {
        files
            .iter()
            .map(|file| {
                let name = if file.name.trim().is_empty() {
                    "untitled.rf".to_string()
                } else {
                    file.name.clone()
                };
                ProjectFile::new(name, file.source.clone())
            })
            .collect()
    }
}

fn default_true() -> bool {
    true
}

fn compile_response(request: &Request) -> Response {
    let body: SourceRequest = match parse_json(request) {
        Ok(v) => v,
        Err(res) => return res,
    };
    let started = Instant::now();
    let analysis = analyze(&body.project(), body.top.as_deref());
    let ok = !analysis.bag.has_errors() && analysis.nand.is_some();
    json_response(
        200,
        &json!({
            "ok": ok,
            "diags": diags_json(&analysis.bag, &analysis.map),
            "stats": stats_json(&analysis),
            "elapsedMs": started.elapsed().as_millis(),
        }),
    )
}

/// 组合求值：给定一组输入值，直接算输出。
///
/// 这里走的是 NAND 降级后的 `eval`，和物理布线共用同一份网表；因此它不是
/// 另写一套仿真器。时序设计含反馈环，组合 `eval` 不适用，留给 M5-b 的
/// 逐拍波形面板。
fn eval_response(request: &Request) -> Response {
    let body: EvalRequest = match parse_json(request) {
        Ok(v) => v,
        Err(res) => return res,
    };
    let started = Instant::now();
    let analysis = analyze(&body.project(), body.top.as_deref());
    let diags = diags_json(&analysis.bag, &analysis.map);
    let stats = stats_json(&analysis);
    if analysis.bag.has_errors() {
        return json_response(200, &json!({ "ok": false, "diags": diags, "stats": stats }));
    }
    let Some(nand) = analysis.nand.as_ref() else {
        return json_response(
            200,
            &json!({ "ok": false, "diags": diags, "stats": stats, "error": "没有可求值的 NAND 网表" }),
        );
    };
    if nand.sequential {
        return json_response(
            200,
            &json!({
                "ok": false,
                "diags": diags,
                "stats": stats,
                "error": "时序设计需要逐拍激励；请用「波形」标签页运行，组合求值只支持纯组合电路",
            }),
        );
    }

    let mut input_bits = Vec::with_capacity(nand.inputs.len());
    for bit in &nand.inputs {
        input_bits.push(input_value(body.inputs.get(&bit.name), bit.bit));
    }
    let output_bits = nand.eval(&input_bits);
    let outputs = output_values_json(&analysis.net, nand, &output_bits);
    let inputs = input_values_json(&analysis.net, &body.inputs);
    json_response(
        200,
        &json!({
            "ok": true,
            "diags": diags,
            "stats": stats,
            "inputs": inputs,
            "outputs": outputs,
            "elapsedMs": started.elapsed().as_millis(),
        }),
    )
}

fn wave_response(request: &Request) -> Response {
    let body: WaveRequest = match parse_json(request) {
        Ok(value) => value,
        Err(response) => return response,
    };
    let started = Instant::now();
    let analysis = analyze(&body.project(), body.top.as_deref());
    let diags = diags_json(&analysis.bag, &analysis.map);
    let stats = stats_json(&analysis);
    if analysis.bag.has_errors() {
        return json_response(200, &json!({ "ok": false, "diags": diags, "stats": stats }));
    }

    let stimulus: BTreeMap<String, Vec<u128>> = body
        .stimulus
        .iter()
        .map(|(name, values)| {
            (
                name.clone(),
                values.iter().map(|value| *value as u128).collect(),
            )
        })
        .collect();
    let ticks = if body.ticks == 0 { 8 } else { body.ticks };
    let trace = sim::run(&analysis.net, ticks, &stimulus);
    let frames: Vec<Value> = trace
        .ticks
        .iter()
        .enumerate()
        .map(|(tick, frame)| {
            json!({
                "tick": tick,
                "inputs": wave_values_json(&frame.inputs),
                "outputs": wave_values_json(&frame.outputs),
            })
        })
        .collect();

    json_response(
        200,
        &json!({
            "ok": true,
            "diags": diags,
            "stats": stats,
            "sequential": trace.sequential,
            "clock": trace.clock,
            "inputs": port_list(&analysis.net, Direction::Input),
            "outputs": port_list(&analysis.net, Direction::Output),
            "ticks": frames,
            "elapsedMs": started.elapsed().as_millis(),
        }),
    )
}

fn wave_values_json(values: &BTreeMap<String, u128>) -> Value {
    let mut map = serde_json::Map::new();
    for (name, value) in values {
        let low = if *value > u64::MAX as u128 {
            u64::MAX
        } else {
            *value as u64
        };
        map.insert(
            name.clone(),
            json!({ "value": low, "hex": format!("0x{value:x}") }),
        );
    }
    Value::Object(map)
}

fn physical_response(request: &Request, root: &Path) -> Response {
    let body: PhysicalRequest = match parse_json(request) {
        Ok(v) => v,
        Err(res) => return res,
    };
    let started = Instant::now();
    let analysis = analyze(&body.project(), body.top.as_deref());
    let stats = stats_json(&analysis);
    let diags = diags_json(&analysis.bag, &analysis.map);
    if analysis.bag.has_errors() || analysis.nand.is_none() {
        return json_response(200, &json!({ "ok": false, "diags": diags, "stats": stats }));
    }
    let Some(design) = analysis.design.as_ref() else {
        return json_response(
            200,
            &json!({
                "ok": false,
                "diags": diags,
                "stats": stats,
                "error": "位级展开没有产生可布线的设计",
                "failure": {
                    "kind": "no_design",
                    "message": "位级展开没有产生可布线的设计",
                    "hint": "检查顶层模块与端口；时序设计需要先完成位级展开。",
                    "attempts": [],
                },
            }),
        );
    };
    // 优先级：Studio 显式 layout 参数 > @redstone(layout=...) > 自动默认。
    let strategy = body
        .layout
        .as_deref()
        .map(LayoutStrategy::parse)
        .or(analysis.net.options.layout)
        .unwrap_or_default();

    let build_started = Instant::now();
    match build_report_with_options(design, strategy, analysis.net.options.output) {
        Err(failure) => json_response(
            200,
            &json!({
                "ok": false,
                "diags": diags,
                "stats": stats,
                "error": format!("物理构建失败：{}", failure.error),
                "failure": build_failure_json(&failure),
            }),
        ),
        Ok(built) => {
            let size = built.grid.size();
            let blocks = built.grid.blocks().count();
            let mut saved = None;
            let mut save_error = None;
            if body.save {
                match save_schematic(&built, &analysis.net, root) {
                    Ok(path) => saved = Some(path.display().to_string()),
                    Err(e) => save_error = Some(e),
                }
            }
            json_response(
                200,
                &json!({
                    "ok": true,
                    "diags": diags,
                    "stats": stats,
                    "physical": {
                        "size": size,
                        "blocks": blocks,
                        "nandCells": built.nand_cells,
                        "inputs": built.inputs.len(),
                        "outputs": built.outputs.len(),
                        "saved": saved,
                        "saveError": save_error,
                        "layout": strategy.name(),
                        "buildMs": build_started.elapsed().as_millis(),
                        "elapsedMs": started.elapsed().as_millis(),
                    },
                    "ports": ports_json(&built),
                    "layers": layers_json(&built),
                }),
            )
        }
    }
}

/// 点阵屏面板：构建 4×4 / 8×8 / 16×16 板子，可选导出 `.schem` / `.litematic` / spec。
fn dot_matrix_response(request: &Request, root: &Path) -> Response {
    let body: DotMatrixRequest = match parse_json(request) {
        Ok(v) => v,
        Err(res) => return res,
    };
    let size = match crate::dot_matrix::size_from_value(body.size.as_ref()) {
        Ok(size) => size,
        Err(error) => return json_response(200, &json!({ "ok": false, "error": error })),
    };
    let origin = match crate::dot_matrix::resolve_origin(body.origin.as_deref()) {
        Ok(origin) => origin,
        Err(error) => return json_response(200, &json!({ "ok": false, "error": error })),
    };
    let text = body.text.as_deref();
    if let Some(text) = text {
        if let Err(error) = crate::dot_matrix::validate_text(size, text) {
            return json_response(200, &json!({ "ok": false, "error": error }));
        }
    }
    let started = Instant::now();
    let matrix = match crate::dot_matrix::build(size) {
        Ok(matrix) => matrix,
        Err(error) => return json_response(200, &json!({ "ok": false, "error": error })),
    };
    let build_ms = started.elapsed().as_millis();
    let info = crate::dot_matrix::info_json(&matrix, size, build_ms);
    let ports = crate::dot_matrix::ports_json(&matrix);
    let layers = grid_layers_json(&matrix.grid);
    let font = match text {
        Some(text) => match crate::dot_matrix::font_json(matrix.rows, matrix.cols, text) {
            Ok(font) => font,
            Err(error) => return json_response(200, &json!({ "ok": false, "error": error })),
        },
        None => Value::Null,
    };
    let mut saved = Value::Null;
    let mut save_error = None;
    if body.save {
        let raw = body.out.unwrap_or_else(|| {
            format!(
                "redforge-out/{}",
                crate::dot_matrix::default_base_name(size)
            )
        });
        match crate::dot_matrix::safe_output_base(root, &raw) {
            Ok(base) => {
                match crate::dot_matrix::write_artifacts_with_text(
                    &matrix, size, &base, origin, text,
                ) {
                    Ok(paths) => {
                        saved = json!({
                            "schematic": relative_to(root, &paths.schematic),
                            "spec": relative_to(root, &paths.spec),
                            "litematic": relative_to(root, &paths.litematic),
                        });
                    }
                    Err(error) => save_error = Some(error),
                }
            }
            Err(error) => save_error = Some(error),
        }
    }
    json_response(
        200,
        &json!({
            "ok": true,
            "dotMatrix": info,
            "ports": ports,
            "font": font,
            "layers": layers,
            "saved": saved,
            "saveError": save_error,
            "elapsedMs": started.elapsed().as_millis(),
        }),
    )
}

fn relative_to(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// 把一次物理构建失败展开成前端可读的结构。
pub(crate) fn build_failure_json(failure: &BuildFailure) -> Value {
    let mut value = json!({
        "kind": failure.error.kind(),
        "message": failure.error.to_string(),
        "hint": build_failure_hint(&failure.error),
        "attempts": failure
            .attempts
            .iter()
            .enumerate()
            .map(|(index, attempt)| attempt_json(index, attempt))
            .collect::<Vec<_>>(),
    });
    let Some(map) = value.as_object_mut() else {
        return value;
    };
    match &failure.error {
        BuildError::RouteFailed { from, to, net } => {
            map.insert("net".into(), json!(net));
            map.insert("from".into(), json!([from.0, from.1]));
            map.insert("to".into(), json!([to.0, to.1]));
        }
        BuildError::NetNotConnected {
            net,
            goal,
            shorted_with,
        } => {
            map.insert("net".into(), json!(net));
            map.insert("goal".into(), json!([goal.0, goal.1]));
            map.insert("shortedWith".into(), json!(shorted_with));
        }
        BuildError::PhysicalVerifyFailed { first, count } => {
            map.insert("firstError".into(), json!(first));
            map.insert("errorCount".into(), json!(count));
        }
        BuildError::SequentialUnsupported { gate } => {
            map.insert("gate".into(), json!(gate));
        }
        BuildError::BadArity {
            gate,
            op,
            expected,
            actual,
        } => {
            map.insert("gate".into(), json!(gate));
            map.insert("op".into(), json!(op));
            map.insert("expected".into(), json!(expected));
            map.insert("actual".into(), json!(actual));
        }
        BuildError::DisplayNeedsSevenOutputs { actual } => {
            map.insert("actual".into(), json!(actual));
        }
        BuildError::TooLarge => {}
    }
    value
}

fn attempt_json(index: usize, attempt: &BuildAttempt) -> Value {
    json!({
        "index": index + 1,
        "layout": attempt.layout_name(),
        "kind": attempt.error.kind(),
        "message": attempt.error.to_string(),
    })
}

fn build_failure_hint(error: &BuildError) -> &'static str {
    match error {
        BuildError::SequentialUnsupported { .. } => {
            "物理后端只支持组合逻辑；先用「波形」面板验证时序行为，或只构建组合部分。"
        }
        BuildError::BadArity { .. } => "这是位级展开的内部问题，请把设计附到 issue 里。",
        BuildError::RouteFailed { .. } => {
            "换一种布局策略重跑；仍失败时拆分模块，减少同时布线的网络数。"
        }
        BuildError::NetNotConnected { .. } => {
            "真实红石复核发现了布线模型漏掉的断线/短接；换一种布局策略重跑，仍失败请附设计到 issue。"
        }
        BuildError::PhysicalVerifyFailed { .. } => {
            "板子连通但结构自检失败（例如红石线贴住了会强充能的石头）；换一种布局策略重跑，仍失败请附设计到 issue。"
        }
        BuildError::DisplayNeedsSevenOutputs { .. } => {
            "七段夹具要求正好 7 位输出（seg[6:0]）；改用灯列或调整输出位宽。"
        }
        BuildError::TooLarge => "设计超出板面；拆分模块或减少门数后再试。",
    }
}

fn project_response(root: &Path) -> Response {
    let mut files = Vec::new();
    collect_project_files(root, root, 0, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let list: Vec<Value> = files
        .into_iter()
        .map(|(path, source)| json!({ "path": path, "source": source }))
        .collect();
    json_response(
        200,
        &json!({ "root": root.display().to_string(), "files": list }),
    )
}

fn collect_project_files(root: &Path, dir: &Path, depth: usize, out: &mut Vec<(String, String)>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.')
            || matches!(
                name.as_ref(),
                "target" | "redforge-out" | "node_modules" | "1.20.4"
            )
        {
            continue;
        }
        if path.is_dir() {
            collect_project_files(root, &path, depth + 1, out);
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rf"))
        {
            let Ok(meta) = path.metadata() else {
                continue;
            };
            if meta.len() > 1_000_000 {
                continue;
            }
            let Ok(source) = fs::read_to_string(&path) else {
                continue;
            };
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            out.push((rel, source));
        }
    }
}

fn save_response(request: &Request, root: &Path) -> Response {
    let body: SaveRequest = match parse_json(request) {
        Ok(v) => v,
        Err(res) => return res,
    };
    let (path, display) = if let Some(raw) = body.path.as_deref() {
        let Some(rel) = safe_project_path(raw) else {
            return json_response(
                400,
                &json!({ "error": "路径必须是工程内的相对 .rf 路径（不能包含 .. 或绝对路径）" }),
            );
        };
        let display = rel.to_string_lossy().replace('\\', "/");
        (root.join(&rel), display)
    } else if let Some(raw) = body.name.as_deref() {
        let Some(stem) = safe_stem(raw) else {
            return json_response(400, &json!({ "error": "文件名只能包含字母、数字、_ 和 -" }));
        };
        let rel = PathBuf::from("examples").join(format!("{stem}.rf"));
        (root.join(&rel), rel.to_string_lossy().replace('\\', "/"))
    } else {
        return json_response(400, &json!({ "error": "缺少 path 或 name" }));
    };

    if let Some(parent) = path.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            return json_response(
                500,
                &json!({ "error": format!("无法创建 {}: {e}", parent.display()) }),
            );
        }
    }
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("design")
        .to_string();
    match fs::write(&path, body.source.as_bytes()) {
        Ok(()) => json_response(200, &json!({ "ok": true, "name": name, "path": display })),
        Err(e) => json_response(
            500,
            &json!({ "error": format!("写入 {} 失败: {e}", path.display()) }),
        ),
    }
}

fn safe_project_path(raw: &str) -> Option<PathBuf> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty() || normalized.len() > 200 {
        return None;
    }
    if normalized.starts_with('/') || normalized.contains(':') {
        return None;
    }
    let mut path = PathBuf::new();
    let mut parts = 0;
    for part in normalized.split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "." || part == ".." || part.starts_with('.') {
            return None;
        }
        if !part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return None;
        }
        path.push(part);
        parts += 1;
    }
    if parts == 0
        || path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("rf"))
    {
        return None;
    }
    Some(path)
}

fn layers_json(built: &Built) -> Value {
    grid_layers_json(&built.grid)
}

fn grid_layers_json(grid: &PhysicalGrid) -> Value {
    let mut layers: BTreeMap<u32, Vec<Value>> = BTreeMap::new();
    for (pos, block) in grid.blocks() {
        layers
            .entry(pos.y)
            .or_default()
            .push(json!([pos.x, pos.z, kind_of(block)]));
    }
    Value::Array(
        layers
            .into_iter()
            .map(|(y, blocks)| json!({ "y": y, "blocks": blocks }))
            .collect(),
    )
}

fn kind_of(block: &PhysicalBlock) -> &'static str {
    match block {
        PhysicalBlock::Stone => "stone",
        PhysicalBlock::Dust { .. } => "dust",
        PhysicalBlock::Repeater { .. } => "repeater",
        PhysicalBlock::Lever { .. } => "lever",
        PhysicalBlock::RedstoneTorch { .. } | PhysicalBlock::RedstoneWallTorch { .. } => "torch",
        PhysicalBlock::RedstoneLamp { .. } => "lamp",
        PhysicalBlock::RedstoneBlock => "block",
    }
}

fn save_schematic(built: &Built, net: &Netlist, root: &Path) -> Result<PathBuf, String> {
    let dir = root.join("redforge-out");
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建 {}: {e}", dir.display()))?;
    let stem = safe_stem(&net.name).unwrap_or_else(|| "design".to_string());
    let path = dir.join(format!("{stem}.schem"));
    let blocks = built.grid.blocks().count();
    let mut opts = ExportOptions::new(format!("redforge_{stem}"));
    opts.author = "RedForge Studio".to_string();
    opts.description = format!(
        "RedForge Studio 生成：{} NAND / {blocks} 方块",
        built.nand_cells
    );
    opts.time_millis = Some(0);
    let bytes = built
        .grid
        .to_sponge(&opts)
        .map_err(|e| format!("导出 .schem 失败: {e}"))?;
    fs::write(&path, &bytes).map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
    Ok(path)
}

fn parse_json<T: DeserializeOwned>(request: &Request) -> Result<T, Response> {
    serde_json::from_slice(&request.body)
        .map_err(|e| json_response(400, &json!({ "error": format!("请求 JSON 解析失败：{e}") })))
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if percent_decode(k) == key {
            Some(percent_decode(v))
        } else {
            None
        }
    })
}

fn safe_stem(raw: &str) -> Option<String> {
    let mut name = raw.trim();
    if let Some(stripped) = name.strip_suffix(".rf") {
        name = stripped;
    }
    if let Some(stripped) = name.strip_suffix(".schem") {
        name = stripped;
    }
    if name.is_empty() || name.len() > 64 || name.starts_with('.') {
        return None;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        .then(|| name.to_string())
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' if i + 2 < bytes.len() => {
                let hex = |c: u8| -> Option<u8> {
                    match c {
                        b'0'..=b'9' => Some(c - b'0'),
                        b'a'..=b'f' => Some(c - b'a' + 10),
                        b'A'..=b'F' => Some(c - b'A' + 10),
                        _ => None,
                    }
                };
                if let (Some(high), Some(low)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    out.push(high * 16 + low);
                    i += 3;
                    continue;
                }
                out.push(bytes[i]);
                i += 1;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn read_request(stream: &mut TcpStream) -> Result<Request, String> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];
    let header_end = loop {
        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("读取请求失败：{e}"))?;
        if n == 0 {
            return Err("连接在请求完成前关闭".to_string());
        }
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_bytes(&buffer, b"\r\n\r\n") {
            break pos + 4;
        }
        if buffer.len() > 64 * 1024 {
            return Err("请求头过大".to_string());
        }
    };

    let head = std::str::from_utf8(&buffer[..header_end])
        .map_err(|_| "请求头不是合法的 UTF-8".to_string())?;
    let mut lines = head.split("\r\n");
    let request_line = lines.next().ok_or("缺少请求行")?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next().ok_or("缺少请求方法")?.to_string();
    let target = parts.next().ok_or("缺少请求路径")?.to_string();

    let mut content_length = 0usize;
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("content-length") {
                content_length = value
                    .trim()
                    .parse()
                    .map_err(|_| "Content-Length 不合法".to_string())?;
            }
        }
    }
    if content_length > 4 * 1024 * 1024 {
        return Err("请求体超过 4 MB".to_string());
    }

    let mut body = buffer[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream
            .read(&mut chunk)
            .map_err(|e| format!("读取请求体失败：{e}"))?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    let (path, query) = target.split_once('?').unwrap_or((target.as_str(), ""));
    Ok(Request {
        method,
        path: percent_decode(path),
        query: query.to_string(),
        body,
    })
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn asset_response(body: &[u8], content_type: &'static str) -> Response {
    Response {
        status: 200,
        content_type,
        body: body.to_vec(),
    }
}

fn json_response(status: u16, value: &Value) -> Response {
    let body =
        serde_json::to_vec(value).unwrap_or_else(|_| br#"{"error":"serialize failed"}"#.to_vec());
    Response {
        status,
        content_type: "application/json; charset=utf-8",
        body,
    }
}

fn write_response(stream: &mut TcpStream, response: Response) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        response.status,
        reason(response.status),
        response.content_type,
        response.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&response.body)?;
    stream.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        404 => "Not Found",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(path: &str, body: &str) -> Request {
        Request {
            method: "POST".to_string(),
            path: path.to_string(),
            query: String::new(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn body_json(response: &Response) -> Value {
        serde_json::from_slice(&response.body).expect("JSON response")
    }

    #[test]
    fn percent_decodes_utf8_and_plus() {
        assert_eq!(percent_decode("%E4%B8%AD+ok"), "中 ok");
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn compile_endpoint_accepts_valid_source() {
        let request = post(
            "/api/compile",
            r#"{"source":"module m(input a, output y) { assign y = ~a; }"}"#,
        );
        let response = route(&request, Path::new("."));
        assert_eq!(response.status, 200);
        let value = body_json(&response);
        assert_eq!(value["ok"], true);
        assert_eq!(value["stats"]["module"], "m");
        assert!(value["stats"]["nandGates"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn compile_endpoint_reports_syntax_errors() {
        let request = post("/api/compile", r#"{"source":"module m(input a"}"#);
        let response = route(&request, Path::new("."));
        assert_eq!(response.status, 200);
        let value = body_json(&response);
        assert_eq!(value["ok"], false);
        assert!(!value["diags"].as_array().unwrap().is_empty());
    }

    #[test]
    fn eval_endpoint_evaluates_combinational_logic() {
        let body = json!({
            "source": "module m(input a, input b, output y) { assign y = a ^ b; }",
            "inputs": { "a": 1, "b": 0 }
        })
        .to_string();
        let request = post("/api/eval", &body);
        let response = route(&request, Path::new("."));
        assert_eq!(response.status, 200);
        let value = body_json(&response);
        assert_eq!(value["ok"], true);
        assert_eq!(value["outputs"][0]["name"], "y");
        assert_eq!(value["outputs"][0]["value"], 1);
    }

    #[test]
    fn eval_endpoint_decodes_seven_segment_digit() {
        let body = json!({
            "source": include_str!("../../../examples/seven_seg.rf"),
            "inputs": { "value": 3 }
        })
        .to_string();
        let request = post("/api/eval", &body);
        let response = route(&request, Path::new("."));
        let value = body_json(&response);
        assert_eq!(value["ok"], true);
        assert_eq!(value["outputs"][0]["name"], "seg");
        assert_eq!(value["outputs"][0]["width"], 7);
        // 3 -> 7'b1001111 = 0b1001111。
        assert_eq!(value["outputs"][0]["value"], 0b1001111);
    }

    #[test]
    fn eval_endpoint_rejects_sequential_designs() {
        let body = json!({
            "source": include_str!("../../../examples/counter1.rf"),
            "inputs": {}
        })
        .to_string();
        let request = post("/api/eval", &body);
        let response = route(&request, Path::new("."));
        let value = body_json(&response);
        assert_eq!(value["ok"], false);
        assert!(value["error"].as_str().unwrap().contains("时序"));
    }

    #[test]
    fn physical_endpoint_returns_port_coordinates() {
        let request = post(
            "/api/physical",
            r#"{"source":"module m(input a, input b, output y) { assign y = a ^ b; }","save":false}"#,
        );
        let response = route(&request, Path::new("."));
        let value = body_json(&response);
        assert_eq!(value["ok"], true);
        let inputs = value["ports"]["inputs"].as_array().unwrap();
        let outputs = value["ports"]["outputs"].as_array().unwrap();
        assert_eq!(inputs.len(), 2);
        assert_eq!(outputs.len(), 1);
        assert_eq!(inputs[0]["kind"], "lever");
        assert_eq!(outputs[0]["kind"], "lamp");
        assert_eq!(inputs[0]["y"], 1);
    }

    #[test]
    fn physical_endpoint_honours_the_layout_strategy() {
        let request = post(
            "/api/physical",
            r#"{"source":"module m(input a, input b, output y) { assign y = a ^ b; }","save":false,"layout":"linear"}"#,
        );
        let value = body_json(&route(&request, Path::new(".")));
        assert_eq!(value["ok"], true);
        assert_eq!(value["physical"]["layout"], "linear");
    }

    #[test]
    fn build_failure_json_points_at_the_failing_net() {
        let failure = BuildFailure {
            error: BuildError::RouteFailed {
                from: (3, 4),
                to: (80, 6),
                net: "g7".into(),
            },
            attempts: vec![BuildAttempt {
                pitch_x: 16,
                pitch_z: 11,
                linear: true,
                per_row: 8,
                error: BuildError::TooLarge,
            }],
        };
        let value = build_failure_json(&failure);
        assert_eq!(value["kind"], "route_failed");
        assert_eq!(value["net"], "g7");
        assert_eq!(value["from"], json!([3, 4]));
        assert_eq!(value["to"], json!([80, 6]));
        assert!(value["hint"].as_str().unwrap().contains("布局策略"));
        assert_eq!(
            value["attempts"][0]["layout"],
            "线性 · 每行 8 门 · 间距 16×11"
        );
        assert_eq!(value["attempts"][0]["kind"], "too_large");
    }

    #[test]
    fn save_rejects_path_traversal() {
        let request = post(
            "/api/save",
            r#"{"name":"../evil","source":"module m() { }"}"#,
        );
        let response = route(&request, Path::new("."));
        assert_eq!(response.status, 400);
    }

    #[test]
    fn safe_stem_accepts_common_names() {
        assert_eq!(safe_stem("counter1").as_deref(), Some("counter1"));
        assert_eq!(safe_stem("my-design.rf").as_deref(), Some("my-design"));
        assert!(safe_stem("../x").is_none());
        assert!(safe_stem("a b").is_none());
        assert!(safe_stem("").is_none());
    }

    fn temp_root(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("redforge-studio-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn compile_endpoint_merges_project_files() {
        let body = json!({
            "files": [
                {
                    "name": "child.rf",
                    "source": "module child(input a, output y) { assign y = ~a; }\n"
                },
                {
                    "name": "top.rf",
                    "source": "module top(input p, output q) { cell child u(.a(p), .y(q)); }\n"
                }
            ],
            "top": "top"
        })
        .to_string();
        let response = route(&post("/api/compile", &body), Path::new("."));
        let value = body_json(&response);
        assert_eq!(value["ok"], true);
        assert_eq!(value["stats"]["module"], "top");
        assert_eq!(value["stats"]["files"], 2);
        let modules = value["stats"]["modules"].as_array().unwrap();
        assert_eq!(modules.len(), 2);
        assert_eq!(modules[1]["name"], "top");
        assert_eq!(modules[1]["file"], "top.rf");
    }

    #[test]
    fn compile_endpoint_reports_the_file_of_a_diagnostic() {
        let body = json!({
            "files": [
                { "name": "good.rf", "source": "module good(input a, output y) { assign y = a; }\n" },
                { "name": "bad.rf", "source": "module bad(input a\n{\n}\n" }
            ]
        })
        .to_string();
        let response = route(&post("/api/compile", &body), Path::new("."));
        let value = body_json(&response);
        assert_eq!(value["ok"], false);
        let diags = value["diags"].as_array().unwrap();
        let bad = diags
            .iter()
            .find(|diag| diag["file"] == "bad.rf")
            .expect("diagnostic attributed to bad.rf");
        assert_eq!(bad["line"], 2);
    }

    #[test]
    fn save_endpoint_writes_a_nested_project_path() {
        let root = temp_root("save-nested");
        let body = json!({
            "path": "src/main.rf",
            "source": "module m(input a, output y) { assign y = a; }\n"
        })
        .to_string();
        let response = route(&post("/api/save", &body), &root);
        assert_eq!(response.status, 200);
        let value = body_json(&response);
        assert_eq!(value["path"], "src/main.rf");
        assert!(root.join("src").join("main.rf").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn save_endpoint_rejects_escaping_paths() {
        for path in [
            "../evil.rf",
            "C:/evil.rf",
            "src/../../evil.rf",
            "src/evil.txt",
        ] {
            let body = json!({ "path": path, "source": "module m() { }" }).to_string();
            let response = route(&post("/api/save", &body), Path::new("."));
            assert_eq!(response.status, 400, "{path} should be rejected");
        }
    }

    #[test]
    fn project_endpoint_lists_only_project_rf_files() {
        let root = temp_root("project-list");
        fs::create_dir_all(root.join("examples")).unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("examples").join("a.rf"), "module a() { }\n").unwrap();
        fs::write(root.join("examples").join(".hidden.rf"), "module h() { }\n").unwrap();
        fs::write(root.join("target").join("b.rf"), "module b() { }\n").unwrap();
        fs::write(root.join("notes.txt"), "not source\n").unwrap();

        let response = project_response(&root);
        let value = body_json(&response);
        let files = value["files"].as_array().unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0]["path"], "examples/a.rf");
        assert!(files[0]["source"].as_str().unwrap().contains("module a"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn wave_endpoint_runs_a_clocked_design() {
        let body = json!({
            "source": "module dff(input clk, input rst_n, input d, output q) {\n\
                        reg r;\n\
                        always @(posedge clk or negedge rst_n) {\n\
                          if (!rst_n) r <= 1'b0;\n\
                          else r <= d;\n\
                        }\n\
                        assign q = r;\n\
                      }",
            "ticks": 4,
            "stimulus": {
                "rst_n": [0, 1, 1, 1],
                "d": [1, 1, 0, 0]
            }
        })
        .to_string();
        let response = route(&post("/api/wave", &body), Path::new("."));
        assert_eq!(response.status, 200);
        let value = body_json(&response);
        assert_eq!(value["ok"], true);
        assert_eq!(value["sequential"], true);
        assert_eq!(value["clock"], "clk");
        let ticks = value["ticks"].as_array().unwrap();
        assert_eq!(ticks.len(), 4);
        assert_eq!(ticks[0]["outputs"]["q"]["value"], 0);
        assert_eq!(ticks[1]["outputs"]["q"]["value"], 1);
        assert_eq!(ticks[2]["outputs"]["q"]["value"], 0);
        assert_eq!(ticks[3]["outputs"]["q"]["value"], 0);
    }

    #[test]
    fn wave_endpoint_evaluates_combinational_logic() {
        let body = json!({
            "source": "module m(input a, input b, output y) { assign y = a & b; }",
            "ticks": 3,
            "stimulus": { "a": [1, 1, 0], "b": [0, 1, 1] }
        })
        .to_string();
        let response = route(&post("/api/wave", &body), Path::new("."));
        let value = body_json(&response);
        assert_eq!(value["ok"], true);
        assert_eq!(value["sequential"], false);
        let ticks = value["ticks"].as_array().unwrap();
        assert_eq!(ticks[0]["outputs"]["y"]["value"], 0);
        assert_eq!(ticks[1]["outputs"]["y"]["value"], 1);
        assert_eq!(ticks[2]["outputs"]["y"]["value"], 0);
    }

    #[test]
    fn wave_endpoint_reports_syntax_errors() {
        let body = json!({
            "source": "module bad(input a\n{\n}\n",
            "ticks": 2
        })
        .to_string();
        let response = route(&post("/api/wave", &body), Path::new("."));
        let value = body_json(&response);
        assert_eq!(value["ok"], false);
        assert!(!value["diags"].as_array().unwrap().is_empty());
    }

    #[test]
    fn dot_matrix_endpoint_builds_and_saves_artifacts() {
        let root = temp_root("dot_matrix");
        let request = post("/api/dot_matrix", r#"{"size":4,"save":true}"#);
        let response = route(&request, &root);
        assert_eq!(response.status, 200);
        let value = body_json(&response);
        assert_eq!(value["ok"], true);
        assert_eq!(value["dotMatrix"]["dim"], "4x4");
        assert_eq!(value["dotMatrix"]["rows"], 4);
        assert_eq!(value["dotMatrix"]["ticksPerStep"], 200);
        assert!(value["dotMatrix"]["blocks"].as_u64().unwrap() > 0);
        assert_eq!(value["ports"]["inputs"].as_array().unwrap().len(), 9);
        assert_eq!(value["ports"]["outputs"].as_array().unwrap().len(), 16);
        assert_eq!(value["ports"]["inputs"][0]["key"], "clk[0]");
        assert_eq!(value["ports"]["outputs"][0]["key"], "pixel_r0_c0");
        assert!(value["layers"].as_array().unwrap().len() >= 2);
        assert_eq!(
            value["saved"]["schematic"],
            "redforge-out/dot_matrix_4x4.schem"
        );
        assert_eq!(value["saved"]["spec"], "redforge-out/dot_matrix_4x4.json");
        assert_eq!(
            value["saved"]["litematic"],
            "redforge-out/dot_matrix_4x4.litematic"
        );
        assert!(root.join("redforge-out/dot_matrix_4x4.schem").is_file());
        assert!(root.join("redforge-out/dot_matrix_4x4.json").is_file());
        assert!(root.join("redforge-out/dot_matrix_4x4.litematic").is_file());

        let spec: Value = serde_json::from_str(
            &fs::read_to_string(root.join("redforge-out/dot_matrix_4x4.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(spec["schematic"], "dot_matrix_4x4.schem");
        assert_eq!(spec["advanceTicks"], 200);
        assert_eq!(spec["cases"].as_array().unwrap().len(), 2);

        let bad = route(&post("/api/dot_matrix", r#"{"size":5}"#), &root);
        let bad = body_json(&bad);
        assert_eq!(bad["ok"], false);
        assert!(bad["error"].as_str().unwrap().contains("4、8 或 16"));
        assert!(body_json(&route(
            &post("/api/dot_matrix", r#"{"size":4,"origin":"1,2"}"#),
            &root
        ))["error"]
            .as_str()
            .unwrap()
            .contains("x,y,z"));
        // 4×4 屏在构建前就拒绝字库文本，不触发布线。
        let bad_text = body_json(&route(
            &post("/api/dot_matrix", r#"{"size":4,"text":"RF"}"#),
            &root,
        ));
        assert_eq!(bad_text["ok"], false);
        assert!(bad_text["error"].as_str().unwrap().contains("字库"));
        let bad_char = body_json(&route(
            &post("/api/dot_matrix", r#"{"size":8,"text":"R中"}"#),
            &root,
        ));
        assert_eq!(bad_char["ok"], false);
        assert!(bad_char["error"].as_str().unwrap().contains("字库"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn safe_project_path_accepts_nested_rf_and_rejects_escapes() {
        assert_eq!(
            safe_project_path("examples/foo.rf"),
            Some(PathBuf::from("examples").join("foo.rf"))
        );
        assert_eq!(
            safe_project_path("src/sub/foo.RF"),
            Some(PathBuf::from("src").join("sub").join("foo.RF"))
        );
        assert!(safe_project_path("../foo.rf").is_none());
        assert!(safe_project_path("/tmp/foo.rf").is_none());
        assert!(safe_project_path("foo.txt").is_none());
        assert!(safe_project_path("").is_none());
    }
}
