//! 生成 P3 4×4 点阵屏的 `.schem` 与 harness 时序 spec。
//!
//! ```text
//! cargo run -p redforge-core --example dot_matrix -- \
//!   out/dot_matrix_4x4.schem out/dot_matrix_4x4.json
//! ```
//!
//! 两个路径参数可省略，默认写到当前目录。spec 的拉杆与红石灯坐标全部取自
//! [`DotMatrix`] 的真实几何；时序期望由与硬件同构的 4×4 软件模型逐步生成
//! （显存 4 行、Johnson 扫描计数、逐行透明的显示锁存）。

use std::env;
use std::fs;
use std::path::Path;

use redforge_core::physical::dot_matrix::{build_4x4, COLS, ROWS};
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

fn main() {
    let args: Vec<String> = env::args().collect();
    let schem_path = args
        .get(1)
        .cloned()
        .unwrap_or_else(|| "dot_matrix_4x4.schem".to_string());
    let spec_path = args
        .get(2)
        .cloned()
        .unwrap_or_else(|| "dot_matrix_4x4.json".to_string());

    let matrix = build_4x4().unwrap_or_else(|e| fail(format!("点阵屏构建失败: {e}")));
    let size = matrix.grid.size();
    let blocks = matrix.grid.blocks().count();
    println!(
        "4x4 点阵屏：{} 个网络，{} 个端口位，{} 个像素",
        matrix.nets,
        matrix.inputs.len(),
        matrix.pixels.len()
    );
    println!("物理尺寸: {} x {} x {}", size[0], size[1], size[2]);
    println!("方块数  : {blocks}");

    let mut opts = ExportOptions::new("redforge_dot_matrix_4x4");
    opts.author = "RedForge".to_string();
    opts.description =
        "RedForge P3 4x4 dot matrix: frame buffer + scanning display controller".to_string();
    opts.time_millis = Some(0);
    let bytes = matrix
        .grid
        .to_sponge(&opts)
        .unwrap_or_else(|e| fail(format!("导出 .schem 失败: {e}")));
    if let Some(parent) = Path::new(&schem_path).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).unwrap_or_else(|e| fail(format!("创建目录: {e}")));
        }
    }
    fs::write(&schem_path, bytes).unwrap_or_else(|e| fail(format!("写入 {schem_path}: {e}")));

    let spec = build_spec(&matrix, &schem_path);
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

/// 与硬件同构的 4×4 点阵屏软件模型。
///
/// 仅在每一步“输入已稳定并经过足够 tick”之后求值：时钟上升沿推进 Johnson
/// 状态并刷新新选中行的显示锁存；`we=1` 时按 `addr` 写入显存行，若该行正好
/// 被扫描选中则显示锁存透明跟随。其余行的显示锁存保持旧值。
struct Model {
    q1: bool,
    q0: bool,
    clk: bool,
    rst: bool,
    we: bool,
    addr: usize,
    data: [bool; COLS],
    mem: [[bool; COLS]; ROWS],
    disp: [[bool; COLS]; ROWS],
}

impl Model {
    fn new() -> Self {
        Self {
            q1: false,
            q0: false,
            clk: false,
            rst: false,
            we: false,
            addr: 0,
            data: [false; COLS],
            mem: [[false; COLS]; ROWS],
            disp: [[false; COLS]; ROWS],
        }
    }

    /// 当前被扫描选中的行：Johnson 状态 (q1,q0) = 00/01/11/10 对应 0/1/2/3。
    fn selected(&self) -> usize {
        match (self.q1, self.q0) {
            (false, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (true, false) => 3,
        }
    }

    fn set_input(&mut self, key: &str, value: bool) {
        match key {
            "clk[0]" => {
                let rising = !self.clk && value;
                self.clk = value;
                if rising {
                    if self.rst {
                        // 同步复位：计数器清零到 00，row0 重新被扫描选中。
                        self.q1 = false;
                        self.q0 = false;
                    } else {
                        // q1' = q0，q0' = !q1。
                        let next_q1 = self.q0;
                        let next_q0 = !self.q1;
                        self.q1 = next_q1;
                        self.q0 = next_q0;
                    }
                    let row = self.selected();
                    self.disp[row] = self.mem[row];
                }
            }
            "rst[0]" => self.rst = value,
            "we[0]" => self.we = value,
            "addr[0]" => {
                self.addr = (self.addr & !1) | usize::from(value);
            }
            "addr[1]" => {
                self.addr = (self.addr & !2) | (usize::from(value) << 1);
            }
            key if key.starts_with("data[") => {
                let col: usize = key[5..key.len() - 1]
                    .parse()
                    .unwrap_or_else(|_| fail(format!("未知输入 `{key}`")));
                self.data[col] = value;
            }
            other => fail(format!("未知输入 `{other}`")),
        }
    }

    fn settle(&mut self) {
        if self.we {
            self.mem[self.addr] = self.data;
            let row = self.selected();
            if self.addr == row {
                self.disp[row] = self.data;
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
    fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            model: Model::new(),
            steps: Vec::new(),
        }
    }

    fn expect_map(&self) -> Map<String, Value> {
        let mut expect = Map::new();
        for (row, disp) in self.model.disp.iter().enumerate().take(ROWS) {
            for (col, lit) in disp.iter().enumerate().take(COLS) {
                expect.insert(format!("pixel_r{row}_c{col}"), json!(lit));
            }
        }
        expect
    }

    fn step(&mut self, changes: &[(&str, bool)], ticks: u32) {
        let mut inputs = Map::new();
        for &(key, value) in changes {
            self.model.set_input(key, value);
            inputs.insert(key.to_string(), json!(value));
        }
        self.model.settle();
        self.steps.push(json!({
            "inputs": inputs,
            "ticks": ticks,
            "expect": self.expect_map(),
        }));
    }

    /// 上电后显存内容未知、计数器相位未知：先用 `rst=1` 的一次时钟上升沿
    /// 同步复位计数器到 row0；显存和显示锁存在初始粘贴后的状态由第一个
    /// 全灭断言确认（上电全为 0）。
    fn reset(&mut self) {
        self.step(&[("rst[0]", true)], TICKS);
        self.step(&[("clk[0]", true)], TICKS);
        self.step(&[("clk[0]", false)], TICKS);
        self.step(&[("rst[0]", false)], TICKS);
    }

    /// 写一行显存。显存锁存是电平透明的：`we=1` 期间改地址或数据会让
    /// 正在透明的行跟着变化，因此按总线时序先在 `we=0` 时放好 `addr/data`，
    /// 再拉高 `we` 写入，最后拉低 `we` 锁存。每步之间有 `TICKS` 个 tick，
    /// 足够上一行的锁定信号经真实布线完全释放后再改总线。
    fn write_row(&mut self, row: usize, pattern: [bool; COLS]) {
        let addr0 = (row & 1) != 0;
        let addr1 = (row & 2) != 0;
        let mut changes: Vec<(String, bool)> = vec![
            ("we[0]".to_string(), false),
            ("addr[0]".to_string(), addr0),
            ("addr[1]".to_string(), addr1),
        ];
        for (col, bit) in pattern.iter().enumerate() {
            changes.push((format!("data[{col}]"), *bit));
        }
        let refs: Vec<(&str, bool)> = changes.iter().map(|(k, v)| (k.as_str(), *v)).collect();
        self.step(&refs, TICKS);
        self.step(&[("we[0]", true)], TICKS);
        self.step(&[("we[0]", false)], TICKS);
    }
}

/// 每步推进的 tick 数。
///
/// 从级选通脉冲和扫描译码都走真实布线，长网络带中继器后，`clk` 上升沿到
/// 显示锁存/灯稳定的最坏延迟接近 120 tick（官方 1.20.4 实测）。这里留出
/// 约 80 tick 余量，保证每步读到的都是稳定态。
const TICKS: u32 = 200;

fn build_spec(matrix: &redforge_core::physical::dot_matrix::DotMatrix, schem_path: &str) -> Value {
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

    // 四个可区分的行图案（col0..col3）。
    let row_patterns: [[bool; COLS]; ROWS] = [
        [true, false, true, false], // 1010
        [false, true, true, false], // 0110
        [true, true, false, false], // 1100
        [false, false, true, true], // 0011
    ];

    let mut cases = Vec::new();

    // 用例 1：时钟为低时写满四行显存，再靠时钟扫描逐行显示；
    // 扫描期间改写某行的显存，只有之后再次扫到该行时灯才更新。
    let mut c1 = Case::new("write all rows while clk low, scan frame, then update one row");
    c1.reset();
    for (row, pattern) in row_patterns.iter().enumerate() {
        c1.write_row(row, *pattern);
    }
    // 初始 clk=0 时第 0 行已被选中，写第 0 行后立即显示；其余行要等扫描到。
    for _ in 0..3 {
        c1.step(&[("clk[0]", true)], TICKS);
        c1.step(&[("clk[0]", false)], TICKS);
    }
    // 此时四行都已在扫描中刷新过，整帧应稳定显示；再转一圈回到 row0。
    c1.step(&[("clk[0]", true)], TICKS);
    c1.step(&[("clk[0]", false)], TICKS);
    // 扫描停在 row0 时改写 row1 显存：灯仍显示旧图案。
    c1.write_row(1, [true; COLS]);
    // 下一个上升沿扫到 row1，显示锁存透明显存新值；再下一个扫到 row2 不变。
    c1.step(&[("clk[0]", true)], TICKS);
    c1.step(&[("clk[0]", false)], TICKS);
    c1.step(&[("clk[0]", true)], TICKS);
    c1.step(&[("clk[0]", false)], TICKS);
    cases.push(json!({ "name": c1.name, "steps": c1.steps }));

    // 用例 2：we=0 时写总线完全无效；写入未被扫描的行只改显存，扫描到才显示。
    let mut c2 = Case::new("write enable gates memory and update waits for scan");
    c2.reset();
    // we=0 时把 addr=row2、data=1111 放上总线，不应写入任何行。
    c2.step(
        &[
            ("we[0]", false),
            ("addr[0]", false),
            ("addr[1]", true),
            ("data[0]", true),
            ("data[1]", true),
            ("data[2]", true),
            ("data[3]", true),
        ],
        TICKS,
    );
    c2.step(&[("clk[0]", true)], TICKS);
    c2.step(&[("clk[0]", false)], TICKS);
    // 现在真正写 row2（当前扫描在 row1，row2 显示锁存未选中）。
    c2.write_row(2, [true; COLS]);
    // 连续推进一整圈：扫到 row2 时 1111 出现，其他行保持全灭。
    for _ in 0..4 {
        c2.step(&[("clk[0]", true)], TICKS);
        c2.step(&[("clk[0]", false)], TICKS);
    }
    cases.push(json!({ "name": c2.name, "steps": c2.steps }));

    let schem_name = Path::new(schem_path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| schem_path.to_string());

    json!({
        "name": "dot_matrix_4x4",
        "schematic": schem_name,
        "origin": spec_origin(),
        "resetEachCase": true,
        "reuseBoard": false,
        "settleTicks": 20,
        "advanceTicks": TICKS,
        "inputs": inputs,
        "outputs": outputs,
        "cases": cases,
    })
}

/// 时序板默认粘贴原点：板面约 160×190，远离其他测试板。
fn spec_origin() -> [i64; 3] {
    let raw = env::var("RF_SPEC_ORIGIN").unwrap_or_else(|_| "1612,80,2500".to_string());
    let mut parts = raw.split(',').map(|p| p.trim().parse::<i64>());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(Ok(x)), Some(Ok(y)), Some(Ok(z))) => [x, y, z],
        _ => fail(format!("RF_SPEC_ORIGIN 需要 x,y,z 三个整数，收到 {raw:?}")),
    }
}
