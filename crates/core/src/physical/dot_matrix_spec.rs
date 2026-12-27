//! P3 点阵屏 harness 时序 spec 的共享生成器。
//!
//! 这里放的是与硬件同构的软件模型（显存、行扫描计数器、逐行透明的显示
//! 锁存）和用例生成器，CLI、MCP、Studio 与 `dot_matrix` 示例共用同一份
//! 实现，避免各入口生成的 spec 漂移。
//!
//! English: shared generator for the P3 dot-matrix harness timing spec. The
//! software model mirrors the hardware (frame buffer, scan counter, per-row
//! transparent display latch) and is reused by the CLI, MCP, Studio, and the
//! `dot_matrix` example so every entry point emits the same spec.

use std::env;
use std::path::Path;

use serde_json::{json, Map, Value};

use super::dot_matrix::DotMatrix;
use super::dot_matrix_font::{self, FONT_NAME, GLYPH_COLS, GLYPH_COUNT, GLYPH_ROWS, INDEX_BITS};

/// 默认粘贴原点（未设置 `RF_SPEC_ORIGIN` 且未显式传入时）。
/// Default paste origin when neither an explicit value nor `RF_SPEC_ORIGIN` is set.
pub const DEFAULT_SPEC_ORIGIN: [i64; 3] = [1612, 80, 2500];

/// 单次字库文本 spec 的字符数上限，避免一页页写入把 spec 和验收时间撑得过大。
/// Maximum characters in one font text spec so page-by-page writes stay bounded.
pub const MAX_TEXT_CHARS: usize = 32;

fn bit_key(name: &str, bit: usize) -> String {
    if name.contains('[') {
        name.to_string()
    } else {
        format!("{name}[{bit}]")
    }
}

fn fail(message: impl std::fmt::Display) -> ! {
    panic!("dot_matrix spec: {message}")
}

/// 解析 `x,y,z` 形式的粘贴原点。
/// Parse a `x,y,z` paste origin.
pub fn parse_origin(raw: &str) -> Result<[i64; 3], String> {
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    if parts.len() != 3 {
        return Err(format!("RF_SPEC_ORIGIN 需要 x,y,z 三个整数，收到 {raw:?}"));
    }
    let mut origin = [0i64; 3];
    for (slot, part) in origin.iter_mut().zip(parts.iter()) {
        *slot = part
            .parse::<i64>()
            .map_err(|_| format!("RF_SPEC_ORIGIN 需要 x,y,z 三个整数，收到 {raw:?}"))?;
    }
    Ok(origin)
}

/// 显式原点优先，其次 `RF_SPEC_ORIGIN`，最后 [`DEFAULT_SPEC_ORIGIN`]。
/// Explicit origin first, then `RF_SPEC_ORIGIN`, then [`DEFAULT_SPEC_ORIGIN`].
pub fn resolve_origin(raw: Option<&str>) -> Result<[i64; 3], String> {
    if let Some(raw) = raw {
        return parse_origin(raw);
    }
    match env::var("RF_SPEC_ORIGIN") {
        Ok(raw) => parse_origin(&raw),
        Err(_) => Ok(DEFAULT_SPEC_ORIGIN),
    }
}

/// 每步推进的 tick 数。
///
/// 4×4 的官方 1.20.4 实测从 `clk` 上升沿到灯稳定最坏约 120 tick，200 tick
/// 留出余量。8×8 与 16×16 采用上下/左右分半的低延迟布局、中央通道局部行
/// 译码门和分布在中央带的数据/控制拉杆：16×16 最坏路径（含 14 级消隐链）
/// 可在 400 tick 内稳定刷新；8×8 复用同一布局核心且行列更少、走线不更远，
/// 同样按 400 tick/步验收。官方验收用 `/tick rate` 加速执行同样的游戏 tick
/// （可选环境变量 `RF_TICK_RATE`），不改变时序语义。
///
/// Ticks advanced per step. The 4×4 board measured ~120 ticks worst case on
/// official 1.20.4, so it uses 200 ticks of margin. The 8×8 and 16×16 boards
/// use the split top/bottom × left/right floorplan with local row decoders in
/// the central corridor, bringing the worst path (including the 14-stage
/// blanking chain) within 400 ticks; the 8×8 reuses the same layout core with
/// fewer rows and columns, so it also uses 400 ticks per step. Both MCHPRS and
/// official 1.20.4 pass at 400 ticks per step.
pub fn ticks_for(rows: usize) -> u32 {
    match rows {
        4 => 200,
        _ => 400,
    }
}

/// 与硬件同构的点阵屏软件模型。
///
/// 仅在每一步“输入已稳定并经过足够 tick”之后求值：时钟上升沿推进扫描计数器
/// 并刷新新选中行的显示锁存；`we=1` 时按 `addr` 写入显存行，若该行正好被扫描
/// 选中则显示锁存透明跟随。其余行的显示锁存保持旧值。
///
/// 4×4 用 2 位 Johnson 计数器（00→01→11→10）；8×8 用 3 位二进制计数器；
/// 16×16 用 4 位二进制计数器。
/// Software model mirroring the hardware. It is evaluated once inputs have
/// settled: on a rising clock edge the scan counter advances and the newly
/// selected row latch refreshes; while `we=1` the addressed row is written
/// (and transparently shown if it is the selected row).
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
            addr_bits: if rows == 16 {
                4
            } else if rows == 8 {
                3
            } else {
                2
            },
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
            self.q[..self.addr_bits]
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

    /// 8×8 / 16×16 上电/热粘贴时显存和显示锁存的内容不可保证：先通过写总线把
    /// 所有行显存清零，再扫描完整一圈刷新所有显示锁存，最后一步检查全灭。
    /// 4×4 已验收 spec 不调用此流程，保持产物逐字节不变。
    ///
    /// The 8×8 and 16×16 frame and display latches may hold arbitrary values
    /// after a hot paste: clear every memory row through the write bus, scan a
    /// full ring so every display latch refreshes to zero, then check all lamps
    /// off. The accepted 4×4 spec does not call this, keeping it byte-identical.
    fn clear_frame(&mut self, ticks: u32) {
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

/// 生成时序 spec；原点取 `RF_SPEC_ORIGIN` 或默认值。
/// Build the timing spec; origin comes from `RF_SPEC_ORIGIN` or the default.
pub fn build_spec(matrix: &DotMatrix, schem_path: &Path) -> Result<Value, String> {
    let origin = resolve_origin(None)?;
    Ok(build_spec_with_origin(matrix, schem_path, origin))
}

/// 用显式原点生成时序 spec（JSON 对象）。
/// Build the timing spec (JSON object) with an explicit paste origin.
pub fn build_spec_with_origin(matrix: &DotMatrix, schem_path: &Path, origin: [i64; 3]) -> Value {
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
    if rows >= 8 {
        c1.clear_frame(ticks);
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
    if rows >= 8 {
        c2.clear_frame(ticks);
    }
    c2.reset(ticks);
    // we=0 时把 addr=row2、data=全 1 放上总线，不应写入任何行。
    let mut idle_bus: Vec<(String, bool)> = vec![
        ("we[0]".to_string(), false),
        ("addr[0]".to_string(), false),
        ("addr[1]".to_string(), true),
    ];
    let addr_bits = match rows {
        16 => 4,
        8 => 3,
        _ => 2,
    };
    for bit in 2..addr_bits {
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
        "origin": origin,
        "resetEachCase": true,
        "reuseBoard": false,
        "settleTicks": 20,
        "advanceTicks": ticks,
        "inputs": inputs,
        "outputs": outputs,
        "cases": cases,
    })
}

/// 校验并把字库文本编码成 6 位索引；`4×4`、空文本、超长和不支持的字符都返回
/// 可读错误。CLI、MCP、Studio 在构建板子之前调用，避免无效文本浪费一次协商布线。
///
/// Validate and encode font text into 6-bit indices. Rejects 4×4 panels, empty
/// or overlong text, and unsupported characters. CLI/MCP/Studio call this
/// before building a board so invalid text fails fast without routing.
pub fn encode_text_for_panel(rows: usize, cols: usize, text: &str) -> Result<Vec<u8>, String> {
    if dot_matrix_font::glyphs_per_page(rows, cols).is_none() {
        return Err(format!(
            "{rows}×{cols} 点阵屏无法使用 8×8 字库：需要 8×8 或 16×16（4×4 屏不支持）"
        ));
    }
    let len = text.chars().count();
    if len == 0 {
        return Err("字库文本不能为空".to_string());
    }
    if len > MAX_TEXT_CHARS {
        return Err(format!(
            "字库文本最多 {MAX_TEXT_CHARS} 个字符，收到 {len} 个"
        ));
    }
    dot_matrix_font::encode_text(text).map_err(|e| e.to_string())
}

/// 为字库文本生成逐页的 harness 用例：每页先清零显存/显示锁存（8×8 与 16×16
/// 的 `clear_frame` 流程），复位扫描计数器，按写总线时序写满一帧字位图，再扫描
/// 一整圈让所有显示锁存刷新；每一步的期望输出由同构软件模型生成。
///
/// Build one harness case per text page: clear memory/display latches through
/// the write bus (the 8×8 and 16×16 `clear_frame` flow), reset the scan counter,
/// write the full glyph frame with bus-compliant timing, then scan a full ring
/// and check every lamp against the bit-accurate model.
pub(crate) fn text_cases(
    rows: usize,
    cols: usize,
    indices: &[u8],
    text: &str,
    ticks: u32,
) -> Result<Vec<Value>, String> {
    let cells = dot_matrix_font::glyphs_per_page(rows, cols)
        .ok_or_else(|| format!("{rows}×{cols} 点阵屏无法使用 8×8 字库：需要 8×8 或 16×16"))?;
    let pages = dot_matrix_font::page_count(rows, cols, indices.len())
        .ok_or_else(|| format!("{rows}×{cols} 点阵屏无法使用 8×8 字库"))?;
    let canonical: Vec<char> = text.chars().map(|ch| ch.to_ascii_uppercase()).collect();
    let mut out = Vec::with_capacity(pages);
    for page in 0..pages {
        let start = page * cells;
        let end = (start + cells).min(indices.len());
        let page_text: String = canonical[start..end].iter().collect();
        let name = format!("font page {}/{} \"{}\"", page + 1, pages, page_text);
        let mut case = Case::new(&name, rows, cols);
        case.clear_frame(ticks);
        case.reset(ticks);
        let pixels =
            dot_matrix_font::render_page(rows, cols, indices, page).map_err(|e| e.to_string())?;
        for (row, pattern) in pixels.iter().enumerate() {
            case.write_row(row, pattern, ticks);
        }
        // 扫描一整圈：上升沿依次选中 row1..row_{rows-1} 再回到 row0，刷新全部显示锁存。
        // Scan a full ring so every display latch refreshes before the final state.
        for _ in 0..rows {
            case.step(&[("clk[0]", true)], ticks);
            case.step(&[("clk[0]", false)], ticks);
        }
        out.push(json!({ "name": case.name, "steps": case.steps }));
    }
    Ok(out)
}

/// 在标准时序 spec 基础上追加以内置 64 字符 8×8 字库渲染的文本页用例。
///
/// 未传文本时继续使用 [`build_spec_with_origin`]，保证已验收 spec 逐字节不变；
/// 文本页只写显存/读状态，不改变板卡几何。`4×4` 或非法字符返回错误。
///
/// Append text-page cases rendered with the built-in 64-character 8×8 font to
/// the standard timing spec. Without text callers keep using
/// [`build_spec_with_origin`] so accepted specs stay byte-identical; text cases
/// only exercise the write bus and never change board geometry. Returns an
/// error for 4×4 panels or unsupported characters.
pub fn build_text_spec_with_origin(
    matrix: &DotMatrix,
    schem_path: &Path,
    origin: [i64; 3],
    text: &str,
) -> Result<Value, String> {
    let rows = matrix.rows;
    let cols = matrix.cols;
    let indices = encode_text_for_panel(rows, cols, text)?;
    let ticks = ticks_for(rows);
    let mut spec = build_spec_with_origin(matrix, schem_path, origin);
    let extra = text_cases(rows, cols, &indices, text, ticks)?;
    if let Some(cases) = spec.get_mut("cases").and_then(Value::as_array_mut) {
        cases.extend(extra);
    }
    let cells = dot_matrix_font::glyphs_per_page(rows, cols).unwrap_or(0);
    let pages = dot_matrix_font::page_count(rows, cols, indices.len()).unwrap_or(0);
    let canonical: String = text.chars().map(|ch| ch.to_ascii_uppercase()).collect();
    if let Some(object) = spec.as_object_mut() {
        object.insert(
            "font".to_string(),
            json!({
                "name": FONT_NAME,
                "chars": GLYPH_COUNT,
                "glyph": [GLYPH_ROWS, GLYPH_COLS],
                "indexBits": INDEX_BITS,
                "text": canonical,
                "encoded": indices,
                "cellsPerPage": cells,
                "pageCount": pages,
            }),
        );
    }
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_text_for_panel_validates_size_text_and_charset() {
        assert!(encode_text_for_panel(4, 4, "R").is_err());
        assert!(encode_text_for_panel(8, 8, "").is_err());
        let too_long = "A".repeat(MAX_TEXT_CHARS + 1);
        assert!(encode_text_for_panel(8, 8, &too_long).is_err());
        assert_eq!(encode_text_for_panel(8, 8, "rf").unwrap(), vec![0x32, 0x26]);
        assert_eq!(encode_text_for_panel(16, 16, "RF-8").unwrap().len(), 4);
        assert!(encode_text_for_panel(8, 8, "R中").is_err());
    }

    #[test]
    fn text_cases_for_8x8_page_through_all_glyphs() {
        let indices = encode_text_for_panel(8, 8, "HI").unwrap();
        let cases = text_cases(8, 8, &indices, "HI", 400).unwrap();
        assert_eq!(cases.len(), 2);
        assert_eq!(cases[0]["name"], "font page 1/2 \"H\"");
        assert_eq!(cases[1]["name"], "font page 2/2 \"I\"");
        // 清屏 4 + 8*3 + 8*2 = 44，复位 4，写 8 行 24，扫描 8 个周期 16，共 88 步。
        assert_eq!(cases[0]["steps"].as_array().unwrap().len(), 88);
        assert_eq!(cases[1]["steps"].as_array().unwrap().len(), 88);
        let steps = cases[0]["steps"].as_array().unwrap();
        let last = steps.last().unwrap();
        assert_eq!(last["expect"]["pixel_r0_c1"], true);
        assert_eq!(last["expect"]["pixel_r0_c5"], true);
        assert_eq!(last["expect"]["pixel_r0_c0"], false);
        assert_eq!(last["expect"]["pixel_r0_c2"], false);
        assert_eq!(last["expect"]["pixel_r7_c1"], false);
        // 第 2 页是 'I'：第 0 行中间 3 列亮。
        let last_i = cases[1]["steps"].as_array().unwrap().last().unwrap();
        assert_eq!(last_i["expect"]["pixel_r0_c2"], true);
        assert_eq!(last_i["expect"]["pixel_r0_c3"], true);
        assert_eq!(last_i["expect"]["pixel_r0_c4"], true);
        assert_eq!(last_i["expect"]["pixel_r0_c1"], false);
    }

    #[test]
    fn text_cases_for_16x16_use_a_2x2_glyph_grid() {
        let indices = encode_text_for_panel(16, 16, "RF").unwrap();
        let cases = text_cases(16, 16, &indices, "RF", 400).unwrap();
        assert_eq!(cases.len(), 1);
        assert_eq!(cases[0]["name"], "font page 1/1 \"RF\"");
        // 清屏 4 + 16*3 + 16*2 = 84，复位 4，写 16 行 48，扫描 16 个周期 32，共 168 步。
        assert_eq!(cases[0]["steps"].as_array().unwrap().len(), 168);
        let last = cases[0]["steps"].as_array().unwrap().last().unwrap();
        // 左上是 'R'，右上是 'F'，下半页留空。
        assert_eq!(last["expect"]["pixel_r0_c1"], true);
        assert_eq!(last["expect"]["pixel_r0_c5"], false);
        assert_eq!(last["expect"]["pixel_r0_c9"], true);
        assert_eq!(last["expect"]["pixel_r0_c13"], true);
        assert_eq!(last["expect"]["pixel_r8_c1"], false);
        assert_eq!(last["expect"]["pixel_r15_c13"], false);
    }
}
