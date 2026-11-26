//! redforge 命令行入口。
//!
//! 用法：
//!   redforge check  <file.rf> [--top NAME]   仅检查语法与语义
//!   redforge report <file.rf> [--top NAME]   输出网表统计
//!   redforge map    <file.rf> [--top NAME]   技术映射到标准单元
//!   redforge layout <file.rf> [--top NAME]   映射并布局布线
//!   redforge export <file.rf> [-o OUT]       导出 .litematic / .schem 结构文件
//!   redforge ast    <file.rf>                打印 AST（调试）

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use redforge_core::diag::Diag;
use redforge_core::ir::Direction;
use redforge_core::{
    compile_source, export_litematic, export_sponge, synthesize, synthesize_layout, ExportOptions,
    Layout, Level, MappedDesign, Netlist,
};

struct Cli {
    cmd: String,
    path: Option<String>,
    top: Option<String>,
    out: Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.is_empty() {
        usage();
        return ExitCode::from(2);
    }

    let Cli {
        cmd,
        path,
        top,
        out,
    } = parse_args(&args);
    let path = match path {
        Some(p) => p,
        None => {
            usage();
            return ExitCode::from(2);
        }
    };

    let src = match fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("无法读取 {}: {}", path, e);
            return ExitCode::from(2);
        }
    };

    let ok = match cmd.as_str() {
        "ast" | "check" | "report" | "build" => run_frontend(&cmd, &path, &src, top.as_deref()),
        "map" | "synth" => run_map(&path, &src, top.as_deref()),
        "layout" | "place" => run_layout(&path, &src, top.as_deref()),
        "export" => run_export(&path, &src, top.as_deref(), out.as_deref()),
        other => {
            eprintln!("未知命令 `{}`", other);
            usage();
            return ExitCode::from(2);
        }
    };

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// 前端三条命令：共用一次编译。
fn run_frontend(cmd: &str, path: &str, src: &str, top: Option<&str>) -> bool {
    let (modules, net, bag) = compile_source(src, top);
    print_diags(path, &bag.items);

    match cmd {
        "ast" => {
            for m in &modules {
                println!("{:#?}", m);
            }
        }
        "check" => {
            if !bag.has_errors() {
                println!(
                    "检查通过：{} 个模块，{} 个错误，{} 个警告",
                    modules.len(),
                    bag.error_count(),
                    bag.warning_count()
                );
            }
        }
        _ => {
            if !bag.has_errors() && !net.is_empty() {
                print_report(&net);
            }
        }
    }

    !bag.has_errors()
}

/// 技术映射：编译 → 位级展开 → 单元映射，最后统一打印诊断。
fn run_map(path: &str, src: &str, top: Option<&str>) -> bool {
    let (net, design, mapped, bag) = synthesize(src, top);
    print_diags(path, &bag.items);

    if bag.has_errors() {
        return false;
    }

    println!("模块      : {}", net.name);
    println!("字级门数  : {}", net.gate_count());
    println!("位级门数  : {}", design.gate_count());
    println!("单元实例  : {}", mapped.stats.cell_count);
    println!("触发器    : {}", mapped.stats.dff_count);
    println!("总面积    : {}", mapped.stats.area);
    println!("估计延迟  : {} tick", mapped.stats.depth);
    println!();

    print_instances(&mapped);
    print_mapped_ports(&mapped);
    true
}

/// 布局布线：编译 → 映射 → 布局，最后统一打印诊断。
fn run_layout(path: &str, src: &str, top: Option<&str>) -> bool {
    let (net, mapped, lay, bag) = synthesize_layout(src, top);
    print_diags(path, &bag.items);

    if bag.has_errors() {
        return false;
    }

    println!("模块      : {}", net.name);
    println!("单元实例  : {}", mapped.stats.cell_count);
    println!("网络数    : {}", lay.stats.net_count);
    println!(
        "结构尺寸  : {} x {} x {}",
        lay.stats.size[0], lay.stats.size[1], lay.stats.size[2]
    );
    println!("布线层数  : {}", lay.stats.layers);
    println!("中继器    : {}", lay.stats.repeater_count);
    println!("布线方块  : {}", lay.stats.wire_blocks);
    println!("最大网络  : {} 格", lay.stats.max_net_length);
    println!("布线延迟  : {} tick", lay.stats.wire_delay);
    println!();

    print_layout(&lay);
    true
}

fn print_layout(lay: &Layout) {
    println!("网络明细（前 20 个）:");
    let mut nets: Vec<_> = lay.nets.iter().collect();
    nets.sort_by_key(|n| std::cmp::Reverse(n.length));
    for n in nets.iter().take(20) {
        println!(
            "  net#{:<4} layer={:<3} len={:<5} delay={:<3} sinks={:<3} repl={}",
            n.id,
            n.layer,
            n.length,
            n.delay,
            n.sinks.len(),
            n.repeaters.len()
        );
    }
    if nets.len() > 20 {
        println!("  …… 其余 {} 个已省略", nets.len() - 20);
    }
    println!();
    println!("单元摆放（前 20 个）:");
    for p in lay.placements.iter().take(20) {
        println!(
            "  {:<10} {:<6} @({},{},{}) {}x{}x{}",
            p.cell,
            p.name,
            p.pos.x,
            p.pos.y,
            p.pos.z,
            p.footprint[0],
            p.footprint[1],
            p.footprint[2]
        );
    }
    if lay.placements.len() > 20 {
        println!("  …… 其余 {} 个已省略", lay.placements.len() - 20);
    }
}

/// 导出：编译 → 映射 → 布局 → 结构文件。
///
/// 输出格式由扩展名决定：`.schem` 走 Sponge Schematic v3，
/// 其余（默认 `.litematic`）走 Litematica。
fn run_export(path: &str, src: &str, top: Option<&str>, out: Option<&str>) -> bool {
    let (net, mapped, lay, bag) = synthesize_layout(src, top);
    print_diags(path, &bag.items);
    if bag.has_errors() {
        return false;
    }

    let out = out.map(PathBuf::from).unwrap_or_else(|| {
        let mut p = PathBuf::from(path);
        p.set_extension("litematic");
        p
    });
    let sponge = out
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("schem"));

    let mut opts = ExportOptions::new(net.name.clone());
    opts.description = format!(
        "RedForge 结构示意：{} 单元 / {} 网络 / {} 层（单元为占位方块）",
        mapped.stats.cell_count, lay.stats.net_count, lay.stats.layers
    );

    let result = if sponge {
        export_sponge(&lay, &opts)
    } else {
        export_litematic(&lay, &opts)
    };

    let dims = (
        lay.stats.size[0] + 1,
        lay.stats.size[2] + 2,
        lay.stats.size[1] + 1,
    );

    match result {
        Ok(bytes) => match fs::write(&out, &bytes) {
            Ok(()) => {
                let format = if sponge {
                    "Sponge v3 (.schem)"
                } else {
                    "Litematica (.litematic)"
                };
                println!("模块      : {}", net.name);
                println!("导出格式  : {format}");
                println!("导出文件  : {}", out.display());
                println!("文件大小  : {} 字节", bytes.len());
                println!(
                    "结构尺寸  : {} x {} x {}（x, y, z）",
                    dims.0, dims.1, dims.2
                );
                println!(
                    "单元 / 网络: {} / {}",
                    mapped.stats.cell_count, lay.stats.net_count
                );
                println!(
                    "说明      : 结构可视化导出；标准单元用彩色混凝土示意，布线用按层着色的玻璃示意。"
                );
                true
            }
            Err(e) => {
                eprintln!("无法写入 {}: {}", out.display(), e);
                false
            }
        },
        Err(e) => {
            eprintln!("导出失败: {e}");
            false
        }
    }
}

fn print_diags(path: &str, items: &[Diag]) {
    for d in items {
        let level = match d.level {
            Level::Error => "error",
            Level::Warning => "warning",
        };
        match d.span {
            Some(s) if s.line > 0 => {
                eprintln!(
                    "{}:{}:{}: {}[{}] {}",
                    path, s.line, s.col, level, d.code, d.message
                )
            }
            _ => eprintln!("{}: {}[{}] {}", path, level, d.code, d.message),
        }
    }
}

fn print_report(net: &Netlist) {
    println!("模块      : {}", net.name);
    println!(
        "端口      : {} 输入 / {} 输出",
        net.input_count(),
        net.output_count()
    );
    println!("信号值    : {}", net.values.len());
    println!("门数      : {}", net.gate_count());
    println!("触发器    : {}", net.dff_count());
    println!("估计延迟  : {} tick", net.depth());
    println!();
    println!("端口明细:");
    for p in &net.ports {
        let dir = match p.dir {
            Direction::Input => "input ",
            Direction::Output => "output",
        };
        println!(
            "  {:<6} {:<8} width={:<3} value#{}",
            dir, p.name, p.width, p.value
        );
    }
    println!();
    println!("门类型分布:");
    for (k, v) in net.op_histogram() {
        println!("  {:<8} {}", k, v);
    }
}

fn print_instances(mapped: &MappedDesign) {
    println!("单元分布:");
    for (cell, n) in &mapped.stats.by_cell {
        println!("  {:<10} {}", cell, n);
    }
    if !mapped.stats.missing_kinds.is_empty() {
        println!("缺失单元类型:");
        for (kind, n) in &mapped.stats.missing_kinds {
            println!("  {:<10} {}", kind, n);
        }
    }
    println!();
    println!("实例明细（前 20 个）:");
    for inst in mapped.instances.iter().take(20) {
        let conns: Vec<String> = inst
            .inputs
            .iter()
            .map(|(p, bit)| format!("{}=bit#{}", p, bit))
            .collect();
        println!(
            "  {:<10} y=bit#{:<4} [{}]",
            inst.cell,
            inst.output,
            conns.join(", ")
        );
    }
    if mapped.instances.len() > 20 {
        println!("  …… 其余 {} 个已省略", mapped.instances.len() - 20);
    }
    println!();
}

fn print_mapped_ports(mapped: &MappedDesign) {
    println!("位级端口:");
    for (name, bits) in &mapped.inputs {
        println!("  input  {:<8} bits={:?}", name, bits);
    }
    for (name, bits) in &mapped.outputs {
        println!("  output {:<8} bits={:?}", name, bits);
    }
}

fn parse_args(args: &[String]) -> Cli {
    // 允许省略子命令：`redforge file.rf`
    let (cmd, rest) = if args[0].ends_with(".rf") || args[0].ends_with(".dsl") {
        ("report".to_string(), args)
    } else {
        (args[0].clone(), &args[1..])
    };
    let mut path = None;
    let mut top = None;
    let mut out = None;
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == "--top" && i + 1 < rest.len() {
            top = Some(rest[i + 1].clone());
            i += 2;
            continue;
        }
        if (rest[i] == "-o" || rest[i] == "--out") && i + 1 < rest.len() {
            out = Some(rest[i + 1].clone());
            i += 2;
            continue;
        }
        if path.is_none() && !rest[i].starts_with('-') {
            path = Some(rest[i].clone());
        }
        i += 1;
    }
    Cli {
        cmd,
        path,
        top,
        out,
    }
}

fn usage() {
    eprintln!(
        "redforge — 红石 DSL 前端与技术映射\n\
         \n\
         用法:\n\
         \x20 redforge check  <file.rf> [--top NAME]\n\
         \x20 redforge report <file.rf> [--top NAME]\n\
         \x20 redforge map    <file.rf> [--top NAME]\n\
         \x20 redforge layout <file.rf> [--top NAME]\n\
         \x20 redforge export <file.rf> [--top NAME] [-o OUT.(litematic|schem)]\n\
         \x20 redforge ast    <file.rf>\n\
         \n\
         退出码: 0 成功 / 1 存在错误 / 2 用法或读取失败"
    );
}
