//! P3 点阵屏的共享 CLI / MCP / Studio 入口。
//!
//! 把 4×4 / 8×8 / 16×16 点阵屏的构建、产物导出（`.schem` / `.litematic` /
//! 时序 spec）和端口坐标整理成一套实现，供 `redforge dot_matrix`、
//! `redforge_dot_matrix` MCP 工具与 Studio 的 `/api/dot_matrix` 复用。
//!
//! English: shared CLI, MCP, and Studio entry points for the P3 dot matrix.
//! One implementation builds the 4×4 / 8×8 / 16×16 board, exports `.schem`,
//! `.litematic`, and the timing spec, and reports lever/lamp coordinates.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use serde_json::{json, Value};

use redforge_core::physical::dot_matrix::{build_16x16, build_4x4, build_8x8, DotMatrix};
pub use redforge_core::physical::dot_matrix_spec::resolve_origin;
use redforge_core::physical::dot_matrix_spec::{build_spec_with_origin, ticks_for};
use redforge_core::ExportOptions;

/// 把 `4` / `4x4` / `8` / `8x8` / `16` / `16x16` 解析成边长。
pub fn size_from_str(raw: &str) -> Result<usize, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "4" | "4x4" | "4×4" => Ok(4),
        "8" | "8x8" | "8×8" => Ok(8),
        "16" | "16x16" | "16×16" => Ok(16),
        other => Err(format!("点阵屏尺寸只支持 4、8 或 16，收到 `{other}`")),
    }
}

/// 从 MCP/Studio 的 JSON 值解析尺寸。
pub fn size_from_value(value: Option<&Value>) -> Result<usize, String> {
    match value {
        None | Some(Value::Null) => Ok(4),
        Some(Value::Number(number)) => size_from_str(&number.to_string()),
        Some(Value::String(text)) => size_from_str(text),
        Some(other) => Err(format!("点阵屏尺寸只支持 4、8 或 16，收到 `{other}`")),
    }
}

pub fn dim_label(size: usize) -> &'static str {
    match size {
        4 => "4x4",
        8 => "8x8",
        _ => "16x16",
    }
}

/// 构建指定尺寸的点阵屏。
pub fn build(size: usize) -> Result<DotMatrix, String> {
    match size {
        4 => build_4x4().map_err(|e| format!("4x4 点阵屏构建失败: {e}")),
        8 => build_8x8().map_err(|e| format!("8x8 点阵屏构建失败: {e}")),
        16 => build_16x16().map_err(|e| format!("16x16 点阵屏构建失败: {e}")),
        other => Err(format!("点阵屏尺寸只支持 4、8 或 16，收到 {other}")),
    }
}

/// 点阵屏统计信息（尺寸、方块数、网络数、端口位、每步 tick、耗时）。
pub fn info_json(matrix: &DotMatrix, size: usize, elapsed_ms: u128) -> Value {
    let dimensions = matrix.grid.size();
    json!({
        "dim": dim_label(size),
        "rows": matrix.rows,
        "cols": matrix.cols,
        "dimensions": dimensions,
        "blocks": matrix.grid.blocks().count(),
        "nets": matrix.nets,
        "inputs": matrix.inputs.len(),
        "pixels": matrix.pixels.len(),
        "lamps": matrix.pixels.len(),
        "ticksPerStep": ticks_for(matrix.rows),
        "elapsedMs": elapsed_ms,
    })
}

/// 端口坐标，形状与物理后端的 `ports` 一致（`input` / `output` 数组）。
/// 每个条目带 `key`（与 harness spec 的键一致）、`kind`、`x`/`y`/`z`。
pub fn ports_json(matrix: &DotMatrix) -> Value {
    let inputs: Vec<Value> = matrix
        .inputs
        .iter()
        .map(|input| {
            json!({
                "name": input.name,
                "bit": input.bit,
                "key": format!("{}[{}]", input.name, input.bit),
                "kind": "lever",
                "x": input.lever.0,
                "y": 1,
                "z": input.lever.1,
            })
        })
        .collect();
    let outputs: Vec<Value> = matrix
        .pixels
        .iter()
        .map(|pixel| {
            json!({
                "name": pixel.name,
                "bit": 0,
                "key": pixel.name,
                "kind": "lamp",
                "x": pixel.lamp.0,
                "y": 1,
                "z": pixel.lamp.1,
                "row": pixel.row,
                "col": pixel.col,
            })
        })
        .collect();
    json!({ "inputs": inputs, "outputs": outputs })
}

/// 导出产物路径集合。
#[derive(Debug, Clone)]
pub struct Artifacts {
    pub schematic: PathBuf,
    pub spec: PathBuf,
    pub litematic: PathBuf,
}

fn strip_known_extension(base: &Path) -> PathBuf {
    let known = base
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["schem", "json", "litematic"]
                .iter()
                .any(|known| ext.eq_ignore_ascii_case(known))
        });
    if known {
        base.with_extension("")
    } else {
        base.to_path_buf()
    }
}

fn with_extension(base: &Path, extension: &str) -> PathBuf {
    let mut raw = base.as_os_str().to_os_string();
    raw.push(".");
    raw.push(extension);
    PathBuf::from(raw)
}

/// 根据输出基名（可以带 `.schem` / `.json` / `.litematic` 之一，也可以不带）
/// 计算三个产物路径。
pub fn artifact_paths(base: &Path) -> Artifacts {
    let base = strip_known_extension(base);
    Artifacts {
        schematic: with_extension(&base, "schem"),
        spec: with_extension(&base, "json"),
        litematic: with_extension(&base, "litematic"),
    }
}

/// 写出 `.schem`、`.litematic` 与时序 spec。返回路径集合；空父目录会被创建。
pub fn write_artifacts(
    matrix: &DotMatrix,
    size: usize,
    base: &Path,
    origin: [i64; 3],
) -> Result<Artifacts, String> {
    let paths = artifact_paths(base);
    for path in [&paths.schematic, &paths.spec, &paths.litematic] {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("创建目录 {} 失败: {e}", parent.display()))?;
            }
        }
    }
    let dim = dim_label(size);
    let mut opts = ExportOptions::new(format!("redforge_dot_matrix_{dim}"));
    opts.author = "RedForge".to_string();
    opts.description =
        format!("RedForge P3 {dim} dot matrix: frame buffer + scanning display controller");
    opts.time_millis = Some(0);

    let schem_bytes = matrix
        .grid
        .to_sponge(&opts)
        .map_err(|e| format!("导出 .schem 失败: {e}"))?;
    let litematic_bytes = matrix
        .grid
        .to_litematic(&opts)
        .map_err(|e| format!("导出 .litematic 失败: {e}"))?;

    fs::write(&paths.schematic, &schem_bytes)
        .map_err(|e| format!("写入 {} 失败: {e}", paths.schematic.display()))?;
    fs::write(&paths.litematic, &litematic_bytes)
        .map_err(|e| format!("写入 {} 失败: {e}", paths.litematic.display()))?;

    let spec = build_spec_with_origin(matrix, &paths.schematic, origin);
    let text = serde_json::to_string_pretty(&spec).expect("spec is valid JSON");
    fs::write(&paths.spec, text.as_bytes())
        .map_err(|e| format!("写入 {} 失败: {e}", paths.spec.display()))?;
    Ok(paths)
}

/// 校验一个相对输出基名（MCP/Studio 用），返回工程根目录下的绝对路径。
/// 只允许 `redforge-out/foo_bar` 这类相对路径；不允许绝对路径、`..`、隐藏文件。
pub fn safe_output_base(root: &Path, raw: &str) -> Result<PathBuf, String> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty() || normalized.len() > 200 {
        return Err("输出路径为空或过长".to_string());
    }
    if normalized.starts_with('/') || normalized.contains(':') {
        return Err("只接受相对路径".to_string());
    }
    let mut path = PathBuf::new();
    let mut parts = 0;
    for part in normalized.split('/') {
        if part.is_empty() {
            continue;
        }
        if part == "." || part == ".." || part.starts_with('.') {
            return Err("路径不能包含 . 或 ..".to_string());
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
    if parts == 0 {
        return Err("输出路径为空".to_string());
    }
    Ok(root.join(path))
}

/// 生成文件名（不含目录）默认基名。
pub fn default_base_name(size: usize) -> String {
    format!("dot_matrix_{}", dim_label(size))
}

pub fn usage() -> String {
    "redforge dot_matrix —— 生成 P3 点阵屏（4×4、8×8 或 16×16）及其验收产物\n\
     \n\
     用法:\n\
     \x20 redforge dot_matrix [--size 4|8|16] [-o BASE] [--origin x,y,z]\n\
     \n\
     \x20 --size N       4、8 或 16（默认 4）\n\
     \x20 -o, --out BASE 输出基名（默认 dot_matrix_<N>x<N>）；生成 BASE.schem / BASE.json / BASE.litematic\n\
     \x20 --origin x,y,z 时序 spec 的粘贴原点（默认取 RF_SPEC_ORIGIN 或 1612,80,2500）"
        .to_string()
}

struct CliArgs {
    size: usize,
    base: PathBuf,
    origin: Option<String>,
}

fn parse_cli(args: &[String]) -> Result<Option<CliArgs>, String> {
    let mut size = 4usize;
    let mut base: Option<String> = None;
    let mut origin: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        match arg {
            "-h" | "--help" => return Ok(None),
            "--size" => {
                i += 1;
                let value = args.get(i).ok_or("--size 需要一个值（4、8 或 16）")?;
                size = size_from_str(value)?;
            }
            "--out" | "-o" => {
                i += 1;
                let value = args.get(i).ok_or("--out 需要一个输出基名")?;
                base = Some(value.clone());
            }
            "--origin" => {
                i += 1;
                let value = args.get(i).ok_or("--origin 需要 x,y,z")?;
                origin = Some(value.clone());
            }
            other if other.starts_with("--size=") => {
                size = size_from_str(&other["--size=".len()..])?;
            }
            other if other.starts_with("--out=") => {
                base = Some(other["--out=".len()..].to_string());
            }
            other if other.starts_with("--origin=") => {
                origin = Some(other["--origin=".len()..].to_string());
            }
            "--" => {}
            other => return Err(format!("未知参数 `{other}`\n\n{}", usage())),
        }
        i += 1;
    }
    let base = base.unwrap_or_else(|| default_base_name(size));
    if base.trim().is_empty() {
        return Err("输出基名不能为空".to_string());
    }
    Ok(Some(CliArgs {
        size,
        base: PathBuf::from(base),
        origin,
    }))
}

/// CLI 入口（`redforge dot_matrix ...`）。
pub fn run(args: &[String]) -> ExitCode {
    let args = match parse_cli(args) {
        Ok(Some(args)) => args,
        Ok(None) => {
            println!("{}", usage());
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let origin = match resolve_origin(args.origin.as_deref()) {
        Ok(origin) => origin,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let started = Instant::now();
    let matrix = match build(args.size) {
        Ok(matrix) => matrix,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let elapsed = started.elapsed().as_millis();
    let dimensions = matrix.grid.size();
    let blocks = matrix.grid.blocks().count();
    println!(
        "{} 点阵屏：{} 个网络，{} 个输入端口位，{} 个像素",
        dim_label(args.size),
        matrix.nets,
        matrix.inputs.len(),
        matrix.pixels.len()
    );
    println!(
        "物理尺寸: {} x {} x {}",
        dimensions[0], dimensions[1], dimensions[2]
    );
    println!("方块数  : {blocks}");
    println!("每步 tick: {}", ticks_for(matrix.rows));
    println!("构建用时: {elapsed} ms");

    let paths = match write_artifacts(&matrix, args.size, &args.base, origin) {
        Ok(paths) => paths,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    println!("已写出 {}", paths.schematic.display());
    println!("已写出 {}", paths.litematic.display());
    println!(
        "已写出 {}（spec 原点 {},{},{}）",
        paths.spec.display(),
        origin[0],
        origin[1],
        origin[2]
    );
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_parsing_accepts_only_supported_boards() {
        assert_eq!(size_from_str("4"), Ok(4));
        assert_eq!(size_from_str("4x4"), Ok(4));
        assert_eq!(size_from_str("8"), Ok(8));
        assert_eq!(size_from_str("8X8"), Ok(8));
        assert_eq!(size_from_str("16"), Ok(16));
        assert_eq!(size_from_str("16X16"), Ok(16));
        assert_eq!(size_from_value(Some(&json!(8))), Ok(8));
        assert_eq!(size_from_value(Some(&json!(16))), Ok(16));
        assert_eq!(size_from_value(None), Ok(4));
        assert!(size_from_str("32").is_err());
        assert!(size_from_value(Some(&json!(32))).is_err());
    }

    #[test]
    fn artifact_paths_replace_known_extensions_and_keep_base() {
        let paths = artifact_paths(Path::new("out/board.schem"));
        assert_eq!(paths.schematic, PathBuf::from("out/board.schem"));
        assert_eq!(paths.spec, PathBuf::from("out/board.json"));
        assert_eq!(paths.litematic, PathBuf::from("out/board.litematic"));
        let paths = artifact_paths(Path::new("out/board"));
        assert_eq!(paths.schematic, PathBuf::from("out/board.schem"));
        assert_eq!(paths.spec, PathBuf::from("out/board.json"));
        assert_eq!(paths.litematic, PathBuf::from("out/board.litematic"));
        let paths = artifact_paths(Path::new("out/my.board.v2"));
        assert_eq!(paths.schematic, PathBuf::from("out/my.board.v2.schem"));
    }

    #[test]
    fn output_base_rejects_traversal_and_absolute_paths() {
        let root = Path::new("root");
        assert_eq!(
            safe_output_base(root, "redforge-out/board").unwrap(),
            root.join("redforge-out").join("board")
        );
        assert!(safe_output_base(root, "../escape").is_err());
        assert!(safe_output_base(root, "/tmp/board").is_err());
        assert!(safe_output_base(root, "C:/board").is_err());
        assert!(safe_output_base(root, ".hidden/board").is_err());
        assert!(safe_output_base(root, "").is_err());
    }
}
