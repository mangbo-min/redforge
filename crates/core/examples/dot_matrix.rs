//! 生成 P3 点阵屏（4×4 或 16×16）的 `.schem`、`.litematic` 与 harness 时序 spec。
//!
//! ```text
//! cargo run -p redforge-core --example dot_matrix -- \
//!   [--size 4|16] out/dot_matrix_16x16.schem out/dot_matrix_16x16.json [out/dot_matrix_16x16.litematic]
//! ```
//!
//! 路径参数可省略：默认按尺寸写到当前目录的 `dot_matrix_<N>x<N>.schem` /
//! `.json` / `.litematic`。spec 的拉杆与红石灯坐标全部取自 [`DotMatrix`] 的真实
//! 几何；时序期望由与硬件同构的软件模型逐步生成（显存、行扫描计数器、逐行
//! 透明的显示锁存）。
//!
//! English: generates the Sponge `.schem`, Litematica `.litematic`, and the
//! harness timing spec for the 4×4 or 16×16 P3 display. Lever/lamp positions
//! come from the real board geometry, and expected outputs come from a
//! bit-accurate software model of the frame buffer, scan counter, and display
//! latches.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use redforge_core::physical::dot_matrix::{build_16x16, build_4x4, DotMatrix};
use redforge_core::ExportOptions;
use serde_json::{json, Map, Value};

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
            let value = raw.get(i).unwrap_or_else(|| fail("--size 需要 4 或 16"));
            size = value
                .parse()
                .unwrap_or_else(|_| fail(format!("--size 需要 4 或 16，收到 {value:?}")));
        } else if let Some(value) = arg.strip_prefix("--size=") {
            size = value
                .parse()
                .unwrap_or_else(|_| fail(format!("--size 需要 4 或 16，收到 {value:?}")));
        } else if arg == "--" {
            // 允许 `cargo run -- ... -- <paths>` 的可选分隔符；直接运行二进制时也可省略。
            // Accept the optional separator used by `cargo run -- ... -- <paths>`.
        } else {
            positional.push(arg.clone());
        }
        i += 1;
    }
    if size != 4 && size != 16 {
        fail(format!("暂只支持 --size 4 或 16，收到 {size}"));
    }
    let dim = if size == 4 { "4x4" } else { "16x16" };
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
    let matrix = if args.size == 4 {
        build_4x4()
    } else {
        build_16x16()
    }
    .unwrap_or_else(|e| fail(format!("点阵屏构建失败: {e}")));
    let size = matrix.grid.size();
    let blocks = matrix.grid.blocks().count();
    let dim = if args.size == 4 { "4x4" } else { "16x16" };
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

    let spec = build_spec(&matrix, &args.schem);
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

/// 与硬件同构的点阵屏软件模型。
///
/// 仅在每一步“输入已稳定并经过足够 tick”之后求值：时钟上升沿推进扫描计数器
/// 并刷新新选中行的显示锁存；`we=1` 时按 `addr` 写入显存行，若该行正好被扫描
/// 选中则显示锁存透明跟随。其余行的显示锁存保持旧值。
///
/// 4×4 用 2 位 Johnson 计数器（00→01→11→10）；16×16 用 4 位二进制计数器。
struct Model {
    rows: usize,
    cols: usize,
    addr_bits: usize,
    /// 计数器位，`q[0]` 是最低位。
    q: [bool; 4],
    clk: bool,
    rst: bool,
    we: bool,
    addr: usize,
    data: Vec<bool>,
    mem: Vec<Vec<bool>>,
    disp: Vec<Vec<bool>>,
}

impl Model {
    fn new(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            addr_bits: if rows == 16 { 4 } else { 2 },
            q: [false; 4],
            clk: false,
            rst: false,
            we: false,
            addr: 0,
            data: vec![false; cols],
            mem: vec![vec![false; cols]; rows],
            disp: vec![vec![false; cols]; rows],
        }
    }

    /// 当前被扫描选中的行。
    fn selected(&self) -> usize {
        if self.rows == 4 {
            // 2 位 Johnson 状态 (q1,q0) = 00/01/11/10 对应 0/1/2/3。
            match (self.q[1], self.q[0]) {
                (false, false) => 0,
                (false, true) => 1,
                (true, true) => 2,
                (true, false) => 3,
            }
        } else {
            self.q
                .iter()
                .enumerate()
                .fold(0usize, |acc, (bit, &value)| {
                    acc | (usize::from(value) << bit)
                })
        }
    }

    fn advance_counter(&mut self) {
        if self.rows == 4 {
            // q1' = q0，q0' = !q1。
            let next_q0 = !self.q[1];
            let next_q1 = self.q[0];
            self.q[0] = next_q0;
            self.q[1] = next_q1;
        } else {
            let mut carry = true;
            for bit in 0..self.addr_bits {
                if !carry {
                    break;
                }
                let old = self.q[bit];
                self.q[bit] = !old;
                carry = old;
            }
        }
    }

    fn set_input(&mut self, key: &str, value: bool) {
        match key {
            "clk[0]" => {
                let rising = !self.clk && value;
                self.clk = value;
                if rising {
                    if self.rst {
                        // 同步复位：计数器清零，row0 重新被扫描选中。
                        self.q = [false; 4];
                    } else {
                        self.advance_counter();
                    }
                    let row = self.selected();
                    self.disp[row] = self.mem[row].clone();
                }
            }
            "rst[0]" => self.rst = value,
            "we[0]" => self.we = value,
            key if key.starts_with("addr[") => {
                let bit: usize = key[5..key.len() - 1]
                    .parse()
                    .unwrap_or_else(|_| fail(format!("未知输入 `{key}`")));
                if bit >= self.addr_bits {
                    fail(format!("地址位越界 `{key}`"));
                }
                if value {
                    self.addr |= 1 << bit;
                } else {
                    self.addr &= !(1 << bit);
                }
            }
            key if key.starts_with("data[") => {
                let col: usize = key[5..key.len() - 1]
                    .parse()
                    .unwrap_or_else(|_| fail(format!("未知输入 `{key}`")));
                if col >= self.cols {
                    fail(format!("数据位越界 `{key}`"));
                }
                self.data[col] = value;
            }
            other => fail(format!("未知输入 `{other}`")),
        }
    }

    fn settle(&mut self) {
        if self.we {
            self.mem[self.addr] = self.data.clone();
            let row = self.selected();
            if self.addr == row {
                self.disp[row] = self.data.clone();
            }
        }
    }
}

struct Case {
    name: String,
    model: Model,
    steps: Vec<Value>,
}

impl Case {
    fn new(name: &str, rows: usize, cols: usize) -> Self {
        Self {
            name: name.to_string(),
            model: Model::new(rows, cols),
            steps: Vec::new(),
        }
    }

    fn expect_map(&self) -> Map<String, Value> {
        let mut expect = Map::new();
        for (row, disp) in self.model.disp.iter().enumerate() {
            for (col, lit) in disp.iter().enumerate() {
                expect.insert(format!("pixel_r{row}_c{col}"), json!(lit));
            }
        }
        expect
    }

    fn step(&mut self, changes: &[(&str, bool)], ticks: u32) {
        self.step_inner(changes, ticks, true);
    }

    /// 记录一步但不检查输出：只用于 16×16 的显存清零初始化，粘贴后锁存内容
    /// 未知，清零过程中的旧显示值不构成错误，整圈扫描后再检查全灭。
    /// Record a step without checking outputs: used only by the 16×16 memory
    /// clear initialization, where post-paste latch contents are unknown until
    /// every row has been overwritten and scanned once.
    fn step_unchecked(&mut self, changes: &[(&str, bool)], ticks: u32) {
        self.step_inner(changes, ticks, false);
    }

    fn step_inner(&mut self, changes: &[(&str, bool)], ticks: u32, check: bool) {
        let mut inputs = Map::new();
        for &(key, value) in changes {
            self.model.set_input(key, value);
            inputs.insert(key.to_string(), json!(value));
        }
        self.model.settle();
        let expect = if check { self.expect_map() } else { Map::new() };
        self.steps.push(json!({
            "inputs": inputs,
            "ticks": ticks,
            "expect": expect,
        }));
    }

    /// 16×16 上电/热粘贴时显存和显示锁存的内容不可保证：先通过写总线把
    /// 16 行显存全部清零，再扫描完整一圈刷新所有显示锁存，最后一步检查全灭。
    /// 4×4 已验收 spec 不调用此流程，保持产物逐字节不变。
    ///
    /// 16×16 memory and display latches may hold arbitrary values after a hot
    /// paste: clear all 16 memory rows through the write bus, scan a full ring
    /// so every display latch refreshes to zero, then check all lamps off. The
    /// accepted 4×4 spec does not call this, keeping its artifact byte-identical.
    fn clear_frame_16x16(&mut self, ticks: u32) {
        self.step_unchecked(&[("rst[0]", true)], ticks);
        self.step_unchecked(&[("clk[0]", true)], ticks);
        self.step_unchecked(&[("clk[0]", false)], ticks);
        self.step_unchecked(&[("rst[0]", false)], ticks);
        for row in 0..self.model.rows {
            let mut changes: Vec<(String, bool)> = vec![("we[0]".to_string(), false)];
            for bit in 0..self.model.addr_bits {
                changes.push((format!("addr[{bit}]"), ((row >> bit) & 1) != 0));
            }
            for col in 0..self.model.cols {
                changes.push((format!("data[{col}]"), false));
            }
            let refs: Vec<(&str, bool)> = changes.iter().map(|(k, v)| (k.as_str(), *v)).collect();
            self.step_unchecked(&refs, ticks);
            self.step_unchecked(&[("we[0]", true)], ticks);
            self.step_unchecked(&[("we[0]", false)], ticks);
        }
        for pulse in 0..self.model.rows {
            self.step_unchecked(&[("clk[0]", true)], ticks);
            if pulse + 1 == self.model.rows {
                self.step(&[("clk[0]", false)], ticks);
            } else {
                self.step_unchecked(&[("clk[0]", false)], ticks);
            }
        }
    }

    /// 上电后显存内容未知、计数器相位未知：先用 `rst=1` 的一次时钟上升沿
    /// 同步复位计数器到 row0；显存和显示锁存在初始粘贴后的状态由第一个
    /// 全灭断言确认（上电全为 0）。
    fn reset(&mut self, ticks: u32) {
        self.step(&[("rst[0]", true)], ticks);
        self.step(&[("clk[0]", true)], ticks);
        self.step(&[("clk[0]", false)], ticks);
        self.step(&[("rst[0]", false)], ticks);
    }

    /// 写一行显存。显存锁存是电平透明的：`we=1` 期间改地址或数据会让
    /// 正在透明的行跟着变化，因此按总线时序先在 `we=0` 时放好 `addr/data`，
    /// 再拉高 `we` 写入，最后拉低 `we` 锁存。每步之间有 `ticks` 个 tick，
    /// 足够上一行的锁定信号经真实布线完全释放后再改总线。
    fn write_row(&mut self, row: usize, pattern: &[bool], ticks: u32) {
        let mut changes: Vec<(String, bool)> = vec![("we[0]".to_string(), false)];
        for bit in 0..self.model.addr_bits {
            changes.push((format!("addr[{bit}]"), ((row >> bit) & 1) != 0));
        }
        for (col, bit) in pattern.iter().enumerate() {
            changes.push((format!("data[{col}]"), *bit));
        }
        let refs: Vec<(&str, bool)> = changes.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        self.step(&refs, ticks);
        self.step(&[("we[0]", true)], ticks);
        self.step(&[("we[0]", false)], ticks);
    }
}

/// 每步推进的 tick 数。
///
/// 4×4 的官方 1.20.4 实测从 `clk` 上升沿到灯稳定最坏约 120 tick，200 tick
/// 留出余量。16×16 最长路径包含显示消隐的 14 级反相链（经长距离布线）与
/// 约 300 格板面的布线中继器延迟：MCHPRS 在 200 tick/步时最右端像素来不
/// 及刷新，官方 1.20.4 在 400 tick/步时 `step #0.52` 的 row1 最右端像素仍
/// 未更新，800 tick/步可稳定通过。官方验收用 `/tick rate` 加速执行同样的
/// 游戏 tick（可选环境变量 `RF_TICK_RATE`），不改变时序语义。
///
/// Ticks advanced per step. The 4×4 board measured ~120 ticks worst case on
/// official 1.20.4, so it uses 200 ticks of margin. The 16×16 board's longest
/// path includes the 14-stage display-blank inverter chain (with long routes)
/// plus routing repeaters across the ~300-block board: MCHPRS missed the
/// rightmost pixels at 200 ticks, and official 1.20.4 at 400 ticks still had
/// row 1's rightmost lamps unset at `step #0.52`. 800 ticks per step settles
/// reliably. The official run may use `/tick rate` (optional `RF_TICK_RATE`)
/// to advance the identical game-tick sequence faster in wall time.
fn ticks_for(size: usize) -> u32 {
    match size {
        4 => 200,
        _ => 800,
    }
}

fn row_patterns(rows: usize, cols: usize) -> Vec<Vec<bool>> {
    if rows == 4 && cols == 4 {
        return vec![
            vec![true, false, true, false], // 1010
            vec![false, true, true, false], // 0110
            vec![true, true, false, false], // 1100
            vec![false, false, true, true], // 0011
        ];
    }
    (0..rows)
        .map(|row| {
            (0..cols)
                .map(|col| (row + col) % 3 == 0 || col == row % cols)
                .collect()
        })
        .collect()
}

fn build_spec(matrix: &DotMatrix, schem_path: &Path) -> Value {
    let rows = matrix.rows;
    let cols = matrix.cols;
    let ticks = ticks_for(rows);
    let mut inputs = Map::new();
    for input in &matrix.inputs {
        inputs.insert(
            bit_key(&input.name, input.bit),
            json!({ "type": "lever", "pos": [input.lever.0, 1, input.lever.1] }),
        );
    }
    let mut outputs = Map::new();
    for pixel in &matrix.pixels {
        outputs.insert(
            pixel.name.clone(),
            json!({ "type": "lit", "pos": [pixel.lamp.0, 1, pixel.lamp.1] }),
        );
    }

    let patterns = row_patterns(rows, cols);
    let mut cases = Vec::new();

    // 用例 1：时钟为低时写满所有行显存，再靠时钟扫描逐行显示；
    // 扫描期间改写某行的显存，只有之后再次扫到该行时灯才更新。
    // Case 1: fill the frame buffer while clk is low, scan the full frame,
    // then update one row and verify the lamps wait for that row's scan slot.
    let mut c1 = Case::new(
        "write all rows while clk low, scan frame, then update one row",
        rows,
        cols,
    );
    if rows == 16 {
        c1.clear_frame_16x16(ticks);
    }
    c1.reset(ticks);
    for (row, pattern) in patterns.iter().enumerate() {
        c1.write_row(row, pattern, ticks);
    }
    // 初始 clk=0 时 row0 已被选中，写 row0 后立即显示；其余行要等扫描到。
    for _ in 0..rows - 1 {
        c1.step(&[("clk[0]", true)], ticks);
        c1.step(&[("clk[0]", false)], ticks);
    }
    // 此时所有行都已在扫描中刷新过，整帧应稳定显示；再转一步回到 row0。
    c1.step(&[("clk[0]", true)], ticks);
    c1.step(&[("clk[0]", false)], ticks);
    // 扫描停在 row0 时改写 row1 显存：灯仍显示旧图案。
    c1.write_row(1, &vec![true; cols], ticks);
    // 下一个上升沿扫到 row1，显示锁存透明显存新值；再下一个扫到 row2 不变。
    c1.step(&[("clk[0]", true)], ticks);
    c1.step(&[("clk[0]", false)], ticks);
    c1.step(&[("clk[0]", true)], ticks);
    c1.step(&[("clk[0]", false)], ticks);
    cases.push(json!({ "name": c1.name, "steps": c1.steps }));

    // 用例 2：we=0 时写总线完全无效；写入未被扫描的行只改显存，扫描到才显示。
    // Case 2: we=0 ignores bus changes, and writes to a non-selected row stay
    // in the frame buffer until that row is scanned.
    let mut c2 = Case::new(
        "write enable gates memory and update waits for scan",
        rows,
        cols,
    );
    if rows == 16 {
        c2.clear_frame_16x16(ticks);
    }
    c2.reset(ticks);
    // we=0 时把 addr=row2、data=全 1 放上总线，不应写入任何行。
    let mut idle_bus: Vec<(String, bool)> = vec![
        ("we[0]".to_string(), false),
        ("addr[0]".to_string(), false),
        ("addr[1]".to_string(), true),
    ];
    for bit in 2..if rows == 16 { 4 } else { 2 } {
        idle_bus.push((format!("addr[{bit}]"), false));
    }
    for col in 0..cols {
        idle_bus.push((format!("data[{col}]"), true));
    }
    let refs: Vec<(&str, bool)> = idle_bus.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    c2.step(&refs, ticks);
    c2.step(&[("clk[0]", true)], ticks);
    c2.step(&[("clk[0]", false)], ticks);
    // 现在真正写 row2（当前扫描在 row1，row2 显示锁存未选中）。
    c2.write_row(2, &vec![true; cols], ticks);
    // 连续推进一整圈：扫到 row2 时全 1 出现，其他行保持全灭。
    for _ in 0..rows {
        c2.step(&[("clk[0]", true)], ticks);
        c2.step(&[("clk[0]", false)], ticks);
    }
    cases.push(json!({ "name": c2.name, "steps": c2.steps }));

    let schem_name = schem_path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| schem_path.to_string_lossy().into_owned());
    let dim = format!("{rows}x{cols}");

    json!({
        "name": format!("dot_matrix_{dim}"),
        "schematic": schem_name,
        "origin": spec_origin(),
        "resetEachCase": true,
        "reuseBoard": false,
        "settleTicks": 20,
        "advanceTicks": ticks,
        "inputs": inputs,
        "outputs": outputs,
        "cases": cases,
    })
}

/// 时序板默认粘贴原点：板面约 160×190（4×4）或 304×420（16×16），远离其他测试板。
/// Default paste origin for timing boards; override with `RF_SPEC_ORIGIN`.
fn spec_origin() -> [i64; 3] {
    let raw = env::var("RF_SPEC_ORIGIN").unwrap_or_else(|_| "1612,80,2500".to_string());
    let mut parts = raw.split(',').map(|p| p.trim().parse::<i64>());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(x)), Some(Ok(y)), Some(Ok(z))) => [x, y, z],
        _ => fail(format!("RF_SPEC_ORIGIN 需要 x,y,z 三个整数，收到 {raw:?}")),
    }
}
