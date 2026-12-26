//! 生成 P3 点阵屏（4×4 / 8×8 / 16×16）的 `.schem`、`.litematic` 与 harness 时序 spec。
//!
//! ```text
//! cargo run -p redforge-core --example dot_matrix -- \
//!   [--size 4|8|16] out/dot_matrix_16x16.schem out/dot_matrix_16x16.json [out/dot_matrix_16x16.litematic]
//! ```
//!
//! 路径参数可省略：默认按尺寸写到当前目录的 `dot_matrix_<N>x<N>.schem` /
//! `.json` / `.litematic`。spec 的拉杆与红石灯坐标全部取自 [`DotMatrix`] 的真实
//! 几何；时序期望由与硬件同构的软件模型逐步生成（显存、行扫描计数器、逐行
//! 透明的显示锁存）。正式入口见 `redforge dot_matrix`，MCP 与 Studio 复用同一
//! 份构建和 spec 生成代码。
//!
//! English: generates the Sponge `.schem`, Litematica `.litematic`, and the
//! harness timing spec for the 4×4, 8×8, or 16×16 P3 display. Lever/lamp
//! positions come from the real board geometry, and expected outputs come from
//! a bit-accurate software model of the frame buffer, scan counter, and display
//! latches. The shared implementation also backs `redforge dot_matrix`, MCP,
//! and Studio.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use redforge_core::physical::dot_matrix::{build_16x16, build_4x4, build_8x8, DotMatrix};
use redforge_core::physical::dot_matrix_spec::build_spec;
use redforge_core::ExportOptions;

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1)
}

fn parse_size(raw: &str) -> usize {
    match raw.trim().to_ascii_lowercase().replace('×', "x").as_str() {
        "4" | "4x4" => 4,
        "8" | "8x8" => 8,
        "16" | "16x16" => 16,
        other => fail(format!("--size 需要 4、8 或 16，收到 {other:?}")),
    }
}

fn dim_label(size: usize) -> &'static str {
    match size {
        4 => "4x4",
        8 => "8x8",
        _ => "16x16",
    }
}

struct Args {
    size: usize,
    schem: PathBuf,
    spec: PathBuf,
    litematic: PathBuf,
}

fn parse_args() -> Args {
    let raw: Vec<String> = env::args().skip(1).collect();
    let mut size = 4usize;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        let arg = &raw[i];
        if arg == "--size" {
            i += 1;
            let value = raw.get(i).unwrap_or_else(|| fail("--size 需要 4、8 或 16"));
            size = parse_size(value);
        } else if let Some(value) = arg.strip_prefix("--size=") {
            size = parse_size(value);
        } else if arg == "--" {
            // 允许 `cargo run -- ... -- <paths>` 的可选分隔符；直接运行二进制时也可省略。
            // Accept the optional separator used by `cargo run -- ... -- <paths>`.
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    let dim = dim_label(size);
    let schem = positional
        .first()
        .cloned()
        .unwrap_or_else(|| format!("dot_matrix_{dim}.schem"));
    let spec = positional
        .get(1)
        .cloned()
        .unwrap_or_else(|| format!("dot_matrix_{dim}.json"));
    let litematic = positional.get(2).cloned().unwrap_or_else(|| {
        let mut path = PathBuf::from(&schem);
        path.set_extension("litematic");
        path.to_string_lossy().into_owned()
    });
    if positional.len() > 3 {
        fail("位置参数最多 3 个：<schem> <spec> <litematic>");
    }
    Args {
        size,
        schem: PathBuf::from(schem),
        spec: PathBuf::from(spec),
        litematic: PathBuf::from(litematic),
    }
}

fn main() {
    let args = parse_args();
    let matrix: Result<DotMatrix, _> = match args.size {
        4 => build_4x4(),
        8 => build_8x8(),
        _ => build_16x16(),
    };
    let matrix = matrix.unwrap_or_else(|e| fail(format!("点阵屏构建失败: {e}")));
    let size = matrix.grid.size();
    let blocks = matrix.grid.blocks().count();
    let dim = dim_label(args.size);
    println!(
        "{dim} 点阵屏：{} 个网络，{} 个端口位，{} 个像素",
        matrix.nets,
        matrix.inputs.len(),
        matrix.pixels.len()
    );
    println!("物理尺寸: {} x {} x {}", size[0], size[1], size[2]);
    println!("方块数  : {blocks}");

    let mut opts = ExportOptions::new(format!("redforge_dot_matrix_{dim}"));
    opts.author = "RedForge".to_string();
    opts.description =
        format!("RedForge P3 {dim} dot matrix: frame buffer + scanning display controller");
    opts.time_millis = Some(0);

    let schem_bytes = matrix
        .grid
        .to_sponge(&opts)
        .unwrap_or_else(|e| fail(format!("导出 .schem 失败: {e}")));
    let litematic_bytes = matrix
        .grid
        .to_litematic(&opts)
        .unwrap_or_else(|e| fail(format!("导出 .litematic 失败: {e}")));
    write_file(&args.schem, &schem_bytes);
    write_file(&args.litematic, &litematic_bytes);

    let spec = build_spec(&matrix, &args.schem).unwrap_or_else(|e| fail(e));
    let text = serde_json::to_string_pretty(&spec).expect("spec is valid JSON");
    write_file(&args.spec, text.as_bytes());

    println!("已写出 {}", args.schem.display());
    println!("已写出 {}", args.litematic.display());
    println!(
        "已写出 {}（{} 个用例）",
        args.spec.display(),
        spec["cases"].as_array().map(Vec::len).unwrap_or(0)
    );
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|e| fail(format!("创建目录 {}: {e}", parent.display())));
        }
    }
    fs::write(path, bytes).unwrap_or_else(|e| fail(format!("写入 {}: {e}", path.display())));
}
