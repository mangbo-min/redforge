//! RedForge MCP Server（stdio）。
//!
//! 把编译、求值、逐拍波形、物理构建、文件读写和 harness 调用暴露成 MCP 工具，
//! 让 AI 客户端可以在同一套 DSL / 编译器上写代码、读诊断、验证并导出红石电路。
//!
//! 传输是 MCP 标准的「每行一个 JSON-RPC 2.0 消息」。任何日志都写 stderr，
//! stdout 只写协议消息。

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use redforge_core::physical::build::{build_report_with_options, LayoutStrategy};
use redforge_core::project::ProjectFile;
use redforge_core::{sim, ExportOptions};

use crate::engine::{analyze, diags_json, input_value, ports_json, stats_json};

const PROTOCOL_VERSION: &str = "2024-11-05";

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
                println!("redforge mcp [--dir DIR]  启动 MCP Server（stdio）");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("未知参数 `{other}`");
                return ExitCode::from(2);
            }
        }
    }

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if message.get("id").is_none() {
            // 通知（例如 notifications/initialized）不需要回复。
            continue;
        }
        let shutdown = message.get("method").and_then(Value::as_str) == Some("shutdown");
        if let Some(response) = handle_message(&root, &message) {
            if writeln!(stdout, "{response}").is_err() {
                break;
            }
            let _ = stdout.flush();
        }
        if shutdown {
            break;
        }
    }
    ExitCode::SUCCESS
}

fn handle_message(root: &Path, message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message.get("method").and_then(Value::as_str).unwrap_or("");
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

    let result = match method {
        "initialize" => Ok(initialize_result(&params)),
        "ping" => Ok(json!({})),
        "shutdown" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_defs() })),
        "tools/call" => Ok(call_tool(root, &params)),
        other => Err(json!({
            "code": -32601,
            "message": format!("未知方法 `{other}`"),
        })),
    };

    Some(match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(error) => json!({ "jsonrpc": "2.0", "id": id, "error": error }),
    })
}

fn initialize_result(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(PROTOCOL_VERSION);
    json!({
        "protocolVersion": requested,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": {
            "name": "redforge",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "instructions": "RedForge 把 Verilog 子集 + @redstone 编译成可运行的真实红石电路。\
    建议流程：redforge_check 编译并读诊断 → 修复 → redforge_eval / redforge_wave 验证 → \
    redforge_physical 导出 .schem。物理构建失败时读 failure.net/from/to 与 attempts，\
    再用 layout 切换 auto/layered/linear 重试。",
    })
}

fn call_tool(root: &Path, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let result = match name {
        "redforge_check" => tool_check(&args),
        "redforge_eval" => tool_eval(&args),
        "redforge_wave" => tool_wave(&args),
        "redforge_physical" => tool_physical(root, &args),
        "redforge_dot_matrix" => tool_dot_matrix(root, &args),
        "redforge_list_examples" => tool_list_examples(root),
        "redforge_read_file" => tool_read_file(root, &args),
        "redforge_write_file" => tool_write_file(root, &args),
        "redforge_docs" => tool_docs(root, &args),
        "redforge_harness" => tool_harness(root, &args),
        other => Err(format!("未知工具 `{other}`")),
    };
    match result {
        Ok(value) => tool_content(&value, false),
        Err(error) => tool_content(&json!({ "error": error }), true),
    }
}

fn tool_content(value: &Value, is_error: bool) -> Value {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    })
}

fn tool_defs() -> Value {
    let project = || {
        json!({
            "source": { "type": "string", "description": "单个文件的 DSL 源码" },
            "files": {
                "type": "array",
                "description": "多文件工程；每项 { name, source }",
                "items": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "source": { "type": "string" }
                    },
                    "required": ["name", "source"]
                }
            },
            "top": { "type": "string", "description": "顶层模块名；省略时取最后一个模块" }
        })
    };
    let check = project();
    let mut eval = project();
    let mut wave = project();
    let mut physical = project();
    if let Some(map) = eval.as_object_mut() {
        map.insert(
            "inputs".into(),
            json!({
                "type": "object",
                "description": "端口名 → 整数或布尔值，例如 {\"a\":1,\"b\":0}",
                "additionalProperties": true
            }),
        );
    }
    if let Some(map) = wave.as_object_mut() {
        map.insert(
            "ticks".into(),
            json!({ "type": "integer", "description": "拍数，默认 8，最大 256" }),
        );
        map.insert(
            "stimulus".into(),
            json!({
                "type": "object",
                "description": "端口名 → 每拍的值数组；短数组沿用最后一个值。clk 自动翻转。",
                "additionalProperties": {
                    "type": "array",
                    "items": { "type": "integer" }
                }
            }),
        );
    }
    if let Some(map) = physical.as_object_mut() {
        map.insert(
            "save".into(),
            json!({ "type": "boolean", "description": "是否写出 .schem，默认 false" }),
        );
        map.insert(
            "out".into(),
            json!({ "type": "string", "description": "相对工程根目录的 .schem 路径" }),
        );
        map.insert(
            "layout".into(),
            json!({
                "type": "string",
                "enum": ["auto", "layered", "linear"],
                "description": "布局策略；默认 auto"
            }),
        );
    }
    json!([
        {
            "name": "redforge_check",
            "description": "编译 DSL（单文件或多文件工程），返回诊断、模块表、端口和统计。写代码后先调用它。",
            "inputSchema": { "type": "object", "properties": check }
        },
        {
            "name": "redforge_eval",
            "description": "组合逻辑求值：给输入端口赋值，返回每个输出端口的值和二进制位。时序设计请改用 redforge_wave。",
            "inputSchema": { "type": "object", "properties": eval }
        },
        {
            "name": "redforge_wave",
            "description": "逐拍功能仿真：给每个输入逐拍激励，时钟端口自动 0/1 翻转，返回每拍输入/输出。",
            "inputSchema": { "type": "object", "properties": wave }
        },
        {
            "name": "redforge_physical",
            "description": "真实红石布局布线。返回尺寸、方块数、端口坐标；save=true 时写出 .schem。失败时返回结构化 failure 和每种布局的 attempts。",
            "inputSchema": { "type": "object", "properties": physical }
        },
        {
            "name": "redforge_dot_matrix",
            "description": "生成 P3 点阵屏（4×4、8×8 或 16×16 帧缓冲 + 扫描显示控制器），返回尺寸、方块数、网络数与端口坐标；save=true 时写出 .schem / .litematic / harness 时序 spec。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "size": { "type": "integer", "enum": [4, 8, 16], "description": "点阵屏边长：4、8 或 16，默认 4" },
                    "save": { "type": "boolean", "description": "是否写出 .schem / .litematic / .json，默认 false" },
                    "out": { "type": "string", "description": "相对工程根目录的输出基名（可省略扩展名），默认 redforge-out/dot_matrix_<dim>" },
                    "origin": { "type": "string", "description": "时序 spec 的粘贴原点 x,y,z；默认取 RF_SPEC_ORIGIN 或 1612,80,2500" },
                    "text": { "type": "string", "description": "可选：用内置 64 字符 8×8 字库（ASCII 0x20–0x5F，6 位索引）把文本渲染用例追加到时序 spec；8×8 每页 1 字、16×16 每页 2×2 共 4 字，4×4 不支持，最多 32 字符" }
                }
            }
        },
        {
            "name": "redforge_list_examples",
            "description": "列出工程 examples/ 下的 .rf 示例（名称、大小）。",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "redforge_read_file",
            "description": "读取工程根目录内的 .rf 文件。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "相对工程根目录的 .rf 路径" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "redforge_write_file",
            "description": "把 DSL 源码写入工程根目录内的 .rf 文件；目录不存在会自动创建。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "source": { "type": "string" }
                },
                "required": ["path", "source"]
            }
        },
        {
            "name": "redforge_docs",
            "description": "读取内置文档：beginner（零基础 DSL 指南）、readme、mcp（MCP 使用指南）、m5b（多文件工程与物理布线报告）、m6（MCP 技术报告）、physical（物理后端报告）。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "enum": ["beginner", "readme", "mcp", "m5b", "m6", "physical"]
                    }
                },
                "required": ["name"]
            }
        },
        {
            "name": "redforge_harness",
            "description": "调用 redstone-harness 的 Node 验收脚本。需要设置环境变量 REDFORGE_HARNESS_DIR 指向 harness 仓库，并自行启动 MCHPRS 或官方服务端。",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "spec": { "type": "string", "description": "相对 harness 目录的 spec JSON" },
                    "base": { "type": "string", "description": "可选 --base x,y,z" },
                    "timeoutMs": { "type": "integer", "description": "超时毫秒，默认 180000" }
                },
                "required": ["spec"]
            }
        }
    ])
}

fn tool_check(args: &Value) -> Result<Value, String> {
    let files = project_from(args)?;
    let analysis = analyze(&files, top_of(args));
    let diags = diags_json(&analysis.bag, &analysis.map);
    let stats = stats_json(&analysis);
    Ok(json!({
        "ok": !analysis.bag.has_errors(),
        "diags": diags,
        "stats": stats,
    }))
}

fn tool_eval(args: &Value) -> Result<Value, String> {
    let files = project_from(args)?;
    let analysis = analyze(&files, top_of(args));
    let diags = diags_json(&analysis.bag, &analysis.map);
    let stats = stats_json(&analysis);
    if analysis.bag.has_errors() {
        return Ok(json!({ "ok": false, "diags": diags, "stats": stats }));
    }
    let Some(nand) = analysis.nand.as_ref() else {
        return Ok(json!({
            "ok": false,
            "diags": diags,
            "stats": stats,
            "error": "没有可求值的 NAND 网表",
        }));
    };
    if nand.sequential {
        return Ok(json!({
            "ok": false,
            "diags": diags,
            "stats": stats,
            "error": "时序设计需要逐拍激励；请改用 redforge_wave",
        }));
    }
    let inputs: BTreeMap<String, Value> = args
        .get("inputs")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("inputs 解析失败：{e}"))?
        .unwrap_or_default();
    let input_bits: Vec<bool> = nand
        .inputs
        .iter()
        .map(|bit| input_value(inputs.get(&bit.name), bit.bit))
        .collect();
    let output_bits = nand.eval(&input_bits);
    Ok(json!({
        "ok": true,
        "diags": diags,
        "stats": stats,
        "inputs": crate::engine::input_values_json(&analysis.net, &inputs),
        "outputs": crate::engine::output_values_json(&analysis.net, nand, &output_bits),
    }))
}

fn tool_wave(args: &Value) -> Result<Value, String> {
    let files = project_from(args)?;
    let analysis = analyze(&files, top_of(args));
    let diags = diags_json(&analysis.bag, &analysis.map);
    let stats = stats_json(&analysis);
    if analysis.bag.has_errors() {
        return Ok(json!({ "ok": false, "diags": diags, "stats": stats }));
    }
    let ticks = args
        .get("ticks")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .filter(|value| *value > 0)
        .unwrap_or(8);
    let stimulus: BTreeMap<String, Vec<u64>> = args
        .get("stimulus")
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| format!("stimulus 解析失败：{e}"))?
        .unwrap_or_default();
    let stimulus: BTreeMap<String, Vec<u128>> = stimulus
        .into_iter()
        .map(|(name, values)| (name, values.into_iter().map(u128::from).collect()))
        .collect();
    let trace = sim::run(&analysis.net, ticks, &stimulus);
    let frames: Vec<Value> = trace
        .ticks
        .iter()
        .enumerate()
        .map(|(tick, frame)| {
            json!({
                "tick": tick,
                "inputs": wave_values(&frame.inputs),
                "outputs": wave_values(&frame.outputs),
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "diags": diags,
        "stats": stats,
        "sequential": trace.sequential,
        "clock": trace.clock,
        "ticks": frames,
    }))
}

fn wave_values(values: &BTreeMap<String, u128>) -> Value {
    let mut map = serde_json::Map::new();
    for (name, value) in values {
        let low = (*value).min(u64::MAX as u128) as u64;
        map.insert(
            name.clone(),
            json!({ "value": low, "hex": format!("0x{value:x}") }),
        );
    }
    Value::Object(map)
}

fn tool_physical(root: &Path, args: &Value) -> Result<Value, String> {
    let files = project_from(args)?;
    let analysis = analyze(&files, top_of(args));
    let diags = diags_json(&analysis.bag, &analysis.map);
    let stats = stats_json(&analysis);
    if analysis.bag.has_errors() || analysis.nand.is_none() {
        return Ok(json!({ "ok": false, "diags": diags, "stats": stats }));
    }
    let Some(design) = analysis.design.as_ref() else {
        return Ok(json!({
            "ok": false,
            "diags": diags,
            "stats": stats,
            "error": "位级展开没有产生可布线的设计",
        }));
    };
    let strategy = args
        .get("layout")
        .and_then(Value::as_str)
        .map(LayoutStrategy::parse)
        .or(analysis.net.options.layout)
        .unwrap_or_default();
    let started = Instant::now();
    match build_report_with_options(design, strategy, analysis.net.options.output) {
        Err(failure) => Ok(json!({
            "ok": false,
            "diags": diags,
            "stats": stats,
            "error": format!("物理构建失败：{}", failure.error),
            "failure": crate::studio::build_failure_json(&failure),
        })),
        Ok(built) => {
            let save = args.get("save").and_then(Value::as_bool).unwrap_or(false);
            let mut saved = None;
            if save {
                saved = Some(save_schematic(
                    root,
                    &built,
                    &analysis.net.name,
                    args.get("out").and_then(Value::as_str),
                )?);
            }
            Ok(json!({
                "ok": true,
                "diags": diags,
                "stats": stats,
                "physical": {
                    "size": built.grid.size(),
                    "blocks": built.grid.blocks().count(),
                    "nandCells": built.nand_cells,
                    "inputs": built.inputs.len(),
                    "outputs": built.outputs.len(),
                    "layout": strategy.name(),
                    "saved": saved,
                    "elapsedMs": started.elapsed().as_millis(),
                },
                "ports": ports_json(&built),
            }))
        }
    }
}

fn tool_dot_matrix(root: &Path, args: &Value) -> Result<Value, String> {
    let size = crate::dot_matrix::size_from_value(args.get("size"))?;
    let origin = crate::dot_matrix::resolve_origin(args.get("origin").and_then(Value::as_str))?;
    let text = match args.get("text") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.as_str()),
        Some(_) => return Err("text 必须是字符串".to_string()),
    };
    if let Some(text) = text {
        crate::dot_matrix::validate_text(size, text)?;
    }
    let started = Instant::now();
    let matrix = crate::dot_matrix::build(size)?;
    let info = crate::dot_matrix::info_json(&matrix, size, started.elapsed().as_millis());
    let ports = crate::dot_matrix::ports_json(&matrix);
    let font = match text {
        Some(text) => crate::dot_matrix::font_json(matrix.rows, matrix.cols, text)?,
        None => Value::Null,
    };
    let save = args.get("save").and_then(Value::as_bool).unwrap_or(false);
    let mut saved = Value::Null;
    if save {
        let raw = args
            .get("out")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!(
                    "redforge-out/{}",
                    crate::dot_matrix::default_base_name(size)
                )
            });
        let base = crate::dot_matrix::safe_output_base(root, &raw)?;
        let paths =
            crate::dot_matrix::write_artifacts_with_text(&matrix, size, &base, origin, text)?;
        saved = json!({
            "schematic": relative(root, &paths.schematic),
            "spec": relative(root, &paths.spec),
            "litematic": relative(root, &paths.litematic),
        });
    }
    Ok(json!({
        "ok": true,
        "dotMatrix": info,
        "ports": ports,
        "font": font,
        "saved": saved,
    }))
}

fn tool_list_examples(root: &Path) -> Result<Value, String> {
    let dir = root.join("examples");
    let entries = fs::read_dir(&dir).map_err(|e| format!("无法读取 {}: {e}", dir.display()))?;
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rf") {
            continue;
        }
        let size = entry.metadata().map(|meta| meta.len()).unwrap_or(0);
        files.push(json!({
            "name": path.file_stem().and_then(|s| s.to_str()).unwrap_or(""),
            "path": format!("examples/{}", path.file_name().unwrap_or_default().to_string_lossy()),
            "bytes": size,
        }));
    }
    files.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok(json!({ "root": root.display().to_string(), "examples": files }))
}

fn tool_read_file(root: &Path, args: &Value) -> Result<Value, String> {
    let path = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or("缺少 path")?;
    let path = resolve_rf(root, path)?;
    let meta = fs::metadata(&path).map_err(|e| format!("无法读取 {}: {e}", path.display()))?;
    if meta.len() > 1_000_000 {
        return Err("文件超过 1 MB，拒绝读取".into());
    }
    let source = fs::read_to_string(&path).map_err(|e| format!("读取失败: {e}"))?;
    Ok(json!({ "path": relative(root, &path), "source": source }))
}

fn tool_write_file(root: &Path, args: &Value) -> Result<Value, String> {
    let raw = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or("缺少 path")?;
    let source = args
        .get("source")
        .and_then(Value::as_str)
        .ok_or("缺少 source")?;
    let path = resolve_rf(root, raw)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建目录: {e}"))?;
    }
    fs::write(&path, source).map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
    Ok(json!({
        "path": relative(root, &path),
        "bytes": source.len(),
    }))
}

fn tool_docs(_root: &Path, args: &Value) -> Result<Value, String> {
    let name = args
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("beginner");
    let (path, text) = match name {
        "beginner" => (
            "docs/dsl-beginner-guide.md",
            include_str!("../../../docs/dsl-beginner-guide.md"),
        ),
        "readme" => ("README.md", include_str!("../../../README.md")),
        "mcp" => ("docs/mcp.md", include_str!("../../../docs/mcp.md")),
        "m5b" => (
            "docs/technical-report-m5b.md",
            include_str!("../../../docs/technical-report-m5b.md"),
        ),
        "m6" => (
            "docs/technical-report-m6.md",
            include_str!("../../../docs/technical-report-m6.md"),
        ),
        "physical" => (
            "docs/technical-report-m4.md",
            include_str!("../../../docs/technical-report-m4.md"),
        ),
        other => return Err(format!("未知文档 `{other}`")),
    };
    Ok(json!({ "name": name, "path": path, "content": text }))
}

fn tool_harness(_root: &Path, args: &Value) -> Result<Value, String> {
    let dir = env::var("REDFORGE_HARNESS_DIR")
        .map(PathBuf::from)
        .map_err(|_| "未设置 REDFORGE_HARNESS_DIR；请指向 redstone-harness 仓库".to_string())?;
    let spec = args
        .get("spec")
        .and_then(Value::as_str)
        .ok_or("缺少 spec")?;
    let spec = safe_relative(spec, "json")?;
    let timeout = args
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(180_000)
        .clamp(10_000, 600_000);
    let mut command = Command::new("node");
    command
        .arg("vanilla/run_vanilla_spec.js")
        .arg(&spec)
        .current_dir(&dir);
    if let Some(base) = args.get("base").and_then(Value::as_str) {
        command.arg("--base").arg(base);
    }
    let output = run_with_timeout(command, Duration::from_millis(timeout))?;
    Ok(json!({
        "dir": dir.display().to_string(),
        "spec": spec,
        "exit": output.status,
        "timedOut": output.timed_out,
        "stdout": output.stdout,
        "stderr": output.stderr,
    }))
}

struct HarnessOutput {
    status: Option<i32>,
    timed_out: bool,
    stdout: String,
    stderr: String,
}

fn run_with_timeout(mut command: Command, timeout: Duration) -> Result<HarnessOutput, String> {
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("无法启动 node: {e}"))?;
    let stdout = child.stdout.take().expect("stdout piped");
    let stderr = child.stderr.take().expect("stderr piped");
    let out_reader = thread::spawn(move || read_stream(stdout));
    let err_reader = thread::spawn(move || read_stream(stderr));

    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                timed_out = true;
                break None;
            }
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("等待 node 失败: {e}")),
        }
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok(HarnessOutput {
        status,
        timed_out,
        stdout: truncate(stdout, 12_000),
        stderr: truncate(stderr, 12_000),
    })
}

fn read_stream(mut stream: impl Read) -> String {
    let mut buffer = String::new();
    let _ = stream.read_to_string(&mut buffer);
    buffer
}

fn truncate(mut text: String, limit: usize) -> String {
    if text.len() > limit {
        text.truncate(limit);
        text.push_str("\n…（输出已截断）");
    }
    text
}

fn project_from(args: &Value) -> Result<Vec<ProjectFile>, String> {
    if let Some(files) = args.get("files").and_then(Value::as_array) {
        if !files.is_empty() {
            let mut project = Vec::new();
            for file in files {
                let name = file
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or("files 里每项都需要 name")?;
                let source = file
                    .get("source")
                    .and_then(Value::as_str)
                    .ok_or("files 里每项都需要 source")?;
                project.push(ProjectFile::new(name, source));
            }
            return Ok(project);
        }
    }
    if let Some(source) = args.get("source").and_then(Value::as_str) {
        return Ok(vec![ProjectFile::new("input.rf", source)]);
    }
    Err("必须提供 source，或非空的 files 数组".into())
}

fn top_of(args: &Value) -> Option<&str> {
    args.get("top")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
}

fn save_schematic(
    root: &Path,
    built: &redforge_core::physical::build::Built,
    module: &str,
    out: Option<&str>,
) -> Result<String, String> {
    let path = match out {
        Some(raw) => resolve_schematic(root, raw)?,
        None => root
            .join("redforge-out")
            .join(format!("{}.schem", safe_stem(module))),
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建目录: {e}"))?;
    }
    let blocks = built.grid.blocks().count();
    let mut opts = ExportOptions::new(format!("redforge_{}", safe_stem(module)));
    opts.author = "RedForge MCP".to_string();
    opts.description = format!("RedForge 生成：{} NAND / {blocks} 方块", built.nand_cells);
    opts.time_millis = Some(0);
    let bytes = built
        .grid
        .to_sponge(&opts)
        .map_err(|e| format!("导出 .schem 失败: {e}"))?;
    fs::write(&path, &bytes).map_err(|e| format!("写入 {} 失败: {e}", path.display()))?;
    Ok(relative(root, &path))
}

fn resolve_rf(root: &Path, raw: &str) -> Result<PathBuf, String> {
    resolve_relative(root, raw, "rf")
}

fn resolve_schematic(root: &Path, raw: &str) -> Result<PathBuf, String> {
    resolve_relative(root, raw, "schem")
}

fn resolve_relative(root: &Path, raw: &str, extension: &str) -> Result<PathBuf, String> {
    let relative = safe_relative(raw, extension)?;
    Ok(root.join(relative))
}

fn safe_relative(raw: &str, extension: &str) -> Result<PathBuf, String> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty() || normalized.len() > 200 {
        return Err("路径为空或过长".into());
    }
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err("只接受相对路径".into());
    }
    let mut path = PathBuf::new();
    let mut parts = 0;
    for part in normalized.split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "." || part == ".." || part.starts_with('.') {
            return Err("路径不能包含 . 或 ..".into());
        }
        if !part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        {
            return Err(format!("路径 `{part}` 含非法字符"));
        }
        path.push(part);
        parts += 1;
    }
    let matches_ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension));
    if parts == 0 || !matches_ext {
        return Err(format!("路径必须以 .{extension} 结尾"));
    }
    Ok(path)
}

fn safe_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if stem.is_empty() {
        "design".to_string()
    } else {
        stem
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn call(method: &str, params: Value) -> Value {
        handle_message(
            Path::new("."),
            &json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }),
        )
        .expect("response")
    }

    #[test]
    fn initialize_reports_tools_capability() {
        let response = call(
            "initialize",
            json!({ "protocolVersion": "2024-11-05", "capabilities": {} }),
        );
        assert_eq!(response["result"]["protocolVersion"], "2024-11-05");
        assert!(response["result"]["capabilities"]["tools"].is_object());
        assert_eq!(response["result"]["serverInfo"]["name"], "redforge");
    }

    #[test]
    fn tools_list_contains_the_core_tools() {
        let response = call("tools/list", json!({}));
        let names: Vec<&str> = response["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        for expected in [
            "redforge_check",
            "redforge_eval",
            "redforge_wave",
            "redforge_physical",
            "redforge_dot_matrix",
            "redforge_list_examples",
            "redforge_read_file",
            "redforge_write_file",
            "redforge_docs",
            "redforge_harness",
        ] {
            assert!(names.contains(&expected), "missing {expected}");
        }
    }

    #[test]
    fn check_tool_compiles_a_source() {
        let response = call(
            "tools/call",
            json!({
                "name": "redforge_check",
                "arguments": { "source": "module m(input a, output y) { assign y = ~a; }" }
            }),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["stats"]["module"], "m");
        assert!(value["stats"]["nandGates"].as_u64().unwrap() >= 1);
    }

    #[test]
    fn eval_tool_returns_output_bits() {
        let response = call(
            "tools/call",
            json!({
                "name": "redforge_eval",
                "arguments": {
                    "source": "module m(input a, input b, output y) { assign y = a ^ b; }",
                    "inputs": { "a": 1, "b": 0 }
                }
            }),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["outputs"][0]["name"], "y");
        assert_eq!(value["outputs"][0]["value"], 1);
    }

    #[test]
    fn wave_tool_ticks_a_dff() {
        let response = call(
            "tools/call",
            json!({
                "name": "redforge_wave",
                "arguments": {
                    "source": "module m(input clk, input d, output q) { reg r; always @(posedge clk) { r <= d; } assign q = r; }",
                    "ticks": 4,
                    "stimulus": { "d": [1, 0, 1, 1] }
                }
            }),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["clock"], "clk");
        assert_eq!(value["ticks"].as_array().unwrap().len(), 4);
        assert_eq!(value["ticks"][0]["outputs"]["q"]["value"], 1);
        assert_eq!(value["ticks"][1]["outputs"]["q"]["value"], 0);
        assert_eq!(value["ticks"][2]["outputs"]["q"]["value"], 1);
    }

    #[test]
    fn physical_tool_returns_port_coordinates() {
        let response = call(
            "tools/call",
            json!({
                "name": "redforge_physical",
                "arguments": {
                    "source": "module m(input a, input b, output y) { assign y = a ^ b; }",
                    "save": false
                }
            }),
        );
        let text = response["result"]["content"][0]["text"].as_str().unwrap();
        let value: Value = serde_json::from_str(text).unwrap();
        assert_eq!(value["ok"], true);
        assert_eq!(value["ports"]["inputs"].as_array().unwrap().len(), 2);
        assert_eq!(value["ports"]["outputs"].as_array().unwrap().len(), 1);
        assert_eq!(value["physical"]["layout"], "auto");
    }

    #[test]
    fn unknown_tool_is_marked_as_an_error() {
        let response = call("tools/call", json!({ "name": "nope", "arguments": {} }));
        assert_eq!(response["result"]["isError"], true);
    }

    #[test]
    fn path_guard_rejects_escapes() {
        assert!(safe_relative("examples/x.rf", "rf").is_ok());
        assert!(safe_relative("../x.rf", "rf").is_err());
        assert!(safe_relative("C:/x.rf", "rf").is_err());
        assert!(safe_relative("examples/x.txt", "rf").is_err());
        assert!(safe_relative("examples/.hidden.rf", "rf").is_err());
    }

    fn temp_root(tag: &str) -> PathBuf {
        let root = env::temp_dir().join(format!("redforge-mcp-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("examples")).expect("create temp project");
        root
    }

    #[test]
    fn file_tools_stay_inside_the_project_root() {
        let root = temp_root("files");
        let source = "module m(input a, output y) { assign y = ~a; }";

        let written = tool_write_file(
            &root,
            &json!({ "path": "examples/not1.rf", "source": source }),
        )
        .expect("write inside root");
        assert_eq!(written["path"], "examples/not1.rf");
        assert_eq!(written["bytes"].as_u64().unwrap() as usize, source.len());

        let listed = tool_list_examples(&root).expect("list examples");
        assert_eq!(listed["examples"][0]["path"], "examples/not1.rf");
        assert_eq!(
            listed["examples"][0]["bytes"].as_u64().unwrap() as usize,
            source.len()
        );

        let read = tool_read_file(&root, &json!({ "path": "examples/not1.rf" }))
            .expect("read inside root");
        assert_eq!(read["source"], source);

        assert!(tool_read_file(&root, &json!({ "path": "../outside.rf" })).is_err());
        assert!(
            tool_write_file(&root, &json!({ "path": "C:/outside.rf", "source": source })).is_err()
        );
        assert!(tool_read_file(&root, &json!({ "path": "examples/not1.txt" })).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn dot_matrix_tool_reports_board_and_saves_artifacts() {
        let root = temp_root("dotmatrix");
        let value = tool_dot_matrix(
            &root,
            &json!({ "size": 4, "save": true, "out": "redforge-out/board" }),
        )
        .expect("save dot matrix");
        assert_eq!(value["ok"], true);
        assert_eq!(value["dotMatrix"]["dim"], "4x4");
        assert_eq!(value["dotMatrix"]["ticksPerStep"], 200);
        assert!(value["dotMatrix"]["blocks"].as_u64().unwrap() > 0);
        assert_eq!(value["ports"]["inputs"].as_array().unwrap().len(), 9);
        assert_eq!(value["ports"]["outputs"].as_array().unwrap().len(), 16);
        assert_eq!(value["ports"]["inputs"][0]["key"], "clk[0]");
        assert_eq!(value["ports"]["inputs"][0]["name"], "clk");
        assert_eq!(value["ports"]["outputs"][0]["key"], "pixel_r0_c0");
        assert_eq!(value["saved"]["schematic"], "redforge-out/board.schem");
        assert_eq!(value["saved"]["spec"], "redforge-out/board.json");
        assert_eq!(value["saved"]["litematic"], "redforge-out/board.litematic");
        assert!(root.join("redforge-out/board.schem").is_file());
        assert!(root.join("redforge-out/board.json").is_file());
        assert!(root.join("redforge-out/board.litematic").is_file());
        let spec: Value = serde_json::from_str(
            &fs::read_to_string(root.join("redforge-out/board.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(spec["schematic"], "board.schem");
        assert_eq!(spec["advanceTicks"], 200);
        assert_eq!(spec["cases"].as_array().unwrap().len(), 2);

        assert!(tool_dot_matrix(&root, &json!({ "size": 5 })).is_err());
        assert!(tool_dot_matrix(
            &root,
            &json!({ "size": 4, "save": true, "out": "../escape" })
        )
        .is_err());
        // 4×4 不支持 8×8 字库，且在校验阶段就应失败（不必等板子构建）。
        let err = tool_dot_matrix(&root, &json!({ "size": 4, "text": "RF" }))
            .expect_err("4x4 font text must be rejected");
        assert!(err.contains("字库"), "unexpected error: {err}");
        assert!(tool_dot_matrix(&root, &json!({ "size": 4, "text": 7 })).is_err());
        // 8×8 的文本校验同样先于构建：非 ASCII 字符和空文本直接报错。
        let err = tool_dot_matrix(&root, &json!({ "size": 8, "text": "R中" }))
            .expect_err("unsupported font character must be rejected");
        assert!(err.contains("字库"), "unexpected error: {err}");
        assert!(tool_dot_matrix(&root, &json!({ "size": 8, "text": "" })).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn docs_tool_serves_the_mcp_guide_and_m6_report() {
        let mcp = tool_docs(Path::new("."), &json!({ "name": "mcp" })).expect("mcp guide");
        assert_eq!(mcp["path"], "docs/mcp.md");
        assert!(mcp["content"]
            .as_str()
            .unwrap()
            .contains("redforge_harness"));

        let m6 = tool_docs(Path::new("."), &json!({ "name": "m6" })).expect("m6 report");
        assert_eq!(m6["path"], "docs/technical-report-m6.md");
        assert!(m6["content"].as_str().unwrap().contains("MCP Server"));

        assert!(tool_docs(Path::new("."), &json!({ "name": "unknown" })).is_err());
    }
}
