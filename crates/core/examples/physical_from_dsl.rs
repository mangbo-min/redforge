//! 从 `.rf` DSL 自动生成**真实红石**电路，并导出 Sponge `.schem` 与 harness spec。
//!
//! 这是 M3-c 的端到端入口：DSL → 位级展开 → NAND 降级 → 自动布局布线 →
//! 可粘贴的红石结构 + 真值表 spec。
//!
//! ```text
//! cargo run -p redforge-core --example physical_from_dsl -- \
//!   examples/full_adder.rf out/full_adder_auto.schem out/full_adder_auto.json
//! ```
//!
//! 第三、四个参数可省略，默认写到当前目录。spec 里的拉杆/灯坐标全部来自
//! [`Built`]，不是手写的；输入位数不超过 12 时会展开完整真值表。
//!
//! 诊断开关：`RF_DEBUG_BUILD=1` 打印每种布局、每轮尝试，以及失败汇点的四邻格
//! （方块类型 / 所属网络 / 是否 `blocked`）；`RF_DUMP_ROUTES=1` 打印每条网络的
//! 路径；`RF_LAYOUT=auto|layered|linear` 覆盖布局策略。

use std::env;
use std::fs;
use std::path::Path;

use redforge_core::bitblast::blast;
use redforge_core::physical::build::{lower_to_nand, NandNetlist};
use redforge_core::{compile_source, ExportOptions};

/// 把端口名和位号拼成 spec 里唯一的键，例如 `a[0]`、`cout`。
fn bit_key(name: &str, bit: usize) -> String {
    if name.contains('[') {
        name.to_string()
    } else {
        format!("{name}[{bit}]")
    }
}

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1)
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let input = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "examples/full_adder.rf".to_string());
    let schem_path = args
        .get(2)
        .cloned()
        .unwrap_or_else(|| "full_adder_auto.schem".to_string());
    let spec_path = args
        .get(3)
        .cloned()
        .unwrap_or_else(|| "full_adder_auto.json".to_string());
    let top = args.get(4).map(String::as_str);

    let src = fs::read_to_string(&input).unwrap_or_else(|e| fail(format!("读取 {input}: {e}")));
    let (_, net_ir, mut bag) = compile_source(&src, top);
    if bag.has_errors() {
        for item in &bag.items {
            eprintln!("{item:?}");
        }
        fail(format!("{} 个编译错误", bag.error_count()));
    }
    let design = blast(&net_ir, &mut bag);
    if bag.has_errors() {
        for item in &bag.items {
            eprintln!("{item:?}");
        }
        fail(format!("{} 个位级展开错误", bag.error_count()));
    }

    let mut nand = lower_to_nand(&design).unwrap_or_else(|e| fail(format!("NAND 降级失败: {e}")));
    // 诊断开关：把指定门引出灯，便于在 harness 里逐级观察时序网络。
    // `RF_TAP_GATES=0,1,2`（逗号分隔）；`RF_TAP_ALL=1` 引出全部门。
    let tap_all = env::var_os("RF_TAP_ALL").is_some();
    let mut tapped_outputs = 0usize;
    let tap_gates: Vec<usize> = match env::var("RF_TAP_GATES") {
        Ok(raw) => raw
            .split(',')
            .filter_map(|s| s.trim().parse::<usize>().ok())
            .collect(),
        Err(_) => Vec::new(),
    };
    if tap_all || !tap_gates.is_empty() {
        let indices: Vec<usize> = if tap_all {
            (0..nand.gates.len()).collect()
        } else {
            tap_gates
        };
        let taps: Vec<_> = indices
            .into_iter()
            .map(|i| redforge_core::physical::build::OutputBit {
                name: format!("g{i}"),
                bit: 0,
                signal: redforge_core::physical::build::Signal::Gate(i),
            })
            .collect();
        tapped_outputs = taps.len();
        nand.outputs.extend(taps);
    }
    if env::var_os("RF_TAP_INPUTS").is_some() {
        let taps: Vec<_> = (0..nand.inputs.len())
            .map(|i| redforge_core::physical::build::OutputBit {
                name: format!("tap_{}", nand.inputs[i].name),
                bit: nand.inputs[i].bit,
                signal: redforge_core::physical::build::Signal::Input(i),
            })
            .collect();
        tapped_outputs += taps.len();
        nand.outputs.extend(taps);
    }
    let built = if tapped_outputs > 0 {
        redforge_core::physical::build::build_net(&nand)
    } else if let Ok(layout) = env::var("RF_LAYOUT") {
        // 诊断/复现用：强制一种布局策略（`auto` / `layered` / `linear`）。
        let strategy = redforge_core::physical::build::LayoutStrategy::parse(&layout);
        redforge_core::physical::build::build_report_with_options(
            &design,
            strategy,
            net_ir.options.output,
        )
        .map_err(|failure| fail(format!("物理构建失败: {}", failure.error)))
    } else {
        redforge_core::physical::build::build_report_with_options(
            &design,
            net_ir.options.layout.unwrap_or_default(),
            net_ir.options.output,
        )
        .map_err(|failure| fail(format!("物理构建失败: {}", failure.error)))
    }
    .unwrap_or_else(|e| fail(format!("物理构建失败: {e}")));

    // 结构自检：支撑、附着、红石线形状，以及「红石线紧贴强充能方块」这类
    // 连通性审计看不到的隐性串扰（add4 的 y1 输出曾被它点亮）。
    let physical_errors = built.grid.verify();
    if !physical_errors.is_empty() {
        fail(format!(
            "物理自检失败（{} 项）: {:?}",
            physical_errors.len(),
            physical_errors
        ));
    }

    let size = built.grid.size();
    let blocks = built.grid.blocks().count();
    println!(
        "{}: {} 个输入位 -> {} 个 NAND -> {} 个输出位",
        nand.name,
        nand.inputs.len(),
        nand.gates.len(),
        nand.outputs.len()
    );
    if env::var_os("RF_DUMP_NET").is_some() {
        for (i, gate) in nand.gates.iter().enumerate() {
            println!("  g{i} = NAND({:?}, {:?})", gate.a, gate.b);
        }
        for (i, out) in nand.outputs.iter().enumerate() {
            println!("  out{i} {out:?}");
        }
        for (i, input) in built.inputs.iter().enumerate() {
            println!("  in{i} {input:?}");
        }
        for out in &built.outputs {
            println!("  out {out:?}");
        }
    }
    println!("物理尺寸: {} x {} x {}", size[0], size[1], size[2]);
    println!("方块数  : {blocks}");

    // 导出 Sponge v3 结构。
    let mut opts = ExportOptions::new(format!("redforge_{}", nand.name));
    opts.author = "RedForge".to_string();
    opts.description = format!(
        "Auto-generated from {} ({} NAND gates)",
        input,
        nand.gates.len()
    );
    // 固定时间戳，保证同样的 DSL 每次导出的字节完全一致。
    opts.time_millis = Some(0);
    let bytes = built
        .grid
        .to_sponge(&opts)
        .unwrap_or_else(|e| fail(format!("导出 .schem 失败: {e}")));
    if let Some(parent) = Path::new(&schem_path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).unwrap_or_else(|e| fail(format!("创建目录: {e}")));
        }
    }
    fs::write(&schem_path, bytes).unwrap_or_else(|e| fail(format!("写入 {schem_path}: {e}")));

    // 根据 Built 的真实坐标生成 harness spec。
    let spec = build_spec(&nand, &built, &schem_path);
    if let Some(parent) = Path::new(&spec_path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).unwrap_or_else(|e| fail(format!("创建目录: {e}")));
        }
    }
    let text = serde_json::to_string_pretty(&spec).expect("spec is valid JSON");
    fs::write(&spec_path, text).unwrap_or_else(|e| fail(format!("写入 {spec_path}: {e}")));

    println!("已写出 {schem_path}");
    println!(
        "已写出 {spec_path}（{} 个用例）",
        spec["cases"].as_array().map(Vec::len).unwrap_or(0)
    );
}

/// 用构建结果的真实坐标生成 harness spec。
fn build_spec(
    nand: &NandNetlist,
    built: &redforge_core::physical::build::Built,
    schem_path: &str,
) -> serde_json::Value {
    use serde_json::{json, Map, Value};

    let name = nand.name.clone();
    let mut inputs = Map::new();
    for input in &built.inputs {
        inputs.insert(
            bit_key(&input.name, input.bit),
            json!({ "type": "lever", "pos": [input.lever.0, 1, input.lever.1] }),
        );
    }
    let mut outputs = Map::new();
    for output in &built.outputs {
        outputs.insert(
            bit_key(&output.name, output.bit),
            json!({ "type": "lit", "pos": [output.lamp.0, 1, output.lamp.1] }),
        );
    }

    // 输入位不超过 12 位时展开完整真值表；更大的设计只导出端口坐标。
    // 时序设计含反馈环，不能用组合求值展开，先留空由专用序列测试填充。
    let total = 1u64 << nand.inputs.len().min(20);
    let cases: Vec<Value> = if nand.sequential {
        Vec::new()
    } else if nand.inputs.len() <= 12 {
        (0..total)
            .map(|value| {
                let bits: Vec<bool> = (0..nand.inputs.len())
                    .map(|i| value & (1 << i) != 0)
                    .collect();
                let outs = nand.eval(&bits);
                let mut case_inputs = Map::new();
                for (i, input) in nand.inputs.iter().enumerate() {
                    case_inputs.insert(bit_key(&input.name, input.bit), json!(bits[i]));
                }
                let mut expect = Map::new();
                for (i, output) in nand.outputs.iter().enumerate() {
                    expect.insert(bit_key(&output.name, output.bit), json!(outs[i]));
                }
                json!({ "inputs": case_inputs, "expect": expect })
            })
            .collect()
    } else {
        Vec::new()
    };

    let schem_name = Path::new(schem_path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| schem_path.to_string());

    json!({
        "name": name,
        "schematic": schem_name,
        // MCHPRS 的默认 plot 只有约 200 格宽，自动布局很容易超出并被裁掉。
        // 世界在 y=7 处是无限平坦地面，所以把测试点固定到远离原点的空地。
        // `RF_SPEC_ORIGIN=x,y,z` 可覆盖；`RF_ORIGIN` 环境变量在运行时优先。
        "origin": spec_origin(),
        "resetEachCase": true,
        // 组合板没有内部状态：放一次板子、后面只改拉杆即可，省掉上万次
        // setblock。时序板必须逐用例重放，否则会带着上一拍的状态。
        "reuseBoard": !nand.sequential,
        "settleTicks": 20,
        "advanceTicks": 600,
        "inputs": inputs,
        "outputs": outputs,
        "cases": cases,
    })
}

/// 自动电路默认的粘贴原点。远离 `/plot middle`，避免被 plot 边界裁剪。
fn spec_origin() -> [i64; 3] {
    let raw = env::var("RF_SPEC_ORIGIN").unwrap_or_else(|_| "1612,80,1612".to_string());
    let mut parts = raw.split(',').map(|p| p.trim().parse::<i64>());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(x)), Some(Ok(y)), Some(Ok(z))) => [x, y, z],
        _ => fail(format!("RF_SPEC_ORIGIN 需要 x,y,z 三个整数，收到 {raw:?}")),
    }
}
