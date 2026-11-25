//! 模板化分层布局与规则布线（M2-c）。
//!
//! 设计取舍见 `docs/adr/0003-layout.md`：
//! * 单元按拓扑层级分行摆放，同层从左到右排列，间距固定；
//! * 每条网络先独占一层（层号 = 网络序号），从高层往低层布，竖列不会撞上低层走线；
//! * 每层内用二维 A* 避障：障碍只是他网在该层的方块，搜路空间从三维降到二维；
//! * 布完后贪心层压缩，把整条网络下移到能完整容纳的最低层，回收堆叠高度；
//! * 直线段每 15 格插入一个中继器（红石信号每 15 格衰减一次）。
//!
//! MVP 布局是平面摆放，单元 `footprint` 的 z 分量只在导出阶段使用。
//! 布线层从 z=1 开始。
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::bitblast::{BitDesign, BitDriver, BitOp};
use crate::cells::Library;
use crate::diag::{DiagBag, Span};
use crate::map::MappedDesign;

/// 三维整数坐标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Point {
    pub x: u32,
    pub y: u32,
    pub z: u32,
}

impl Point {
    pub fn new(x: u32, y: u32, z: u32) -> Self {
        Point { x, y, z }
    }
}

impl std::fmt::Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "({}, {}, {})", self.x, self.y, self.z)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub fn as_str(self) -> &'static str {
        match self {
            Axis::X => "x",
            Axis::Y => "y",
            Axis::Z => "z",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacementKind {
    /// 标准单元实例。
    Cell,
    /// 模块输入端口（每个位一个）。
    Input,
    /// 模块输出端口（每个位一个）。
    Output,
    /// 常量源，携带该位常量值。
    Constant(bool),
}

#[derive(Debug, Clone)]
pub struct Pin {
    pub port: String,
    pub point: Point,
    pub bit: usize,
}

#[derive(Debug, Clone)]
pub struct Placement {
    pub kind: PlacementKind,
    /// 单元 ID；端口与常量使用 `port_in` / `port_out` / `const`。
    pub cell: String,
    pub name: String,
    pub pos: Point,
    pub footprint: [u32; 3],
    pub output_pin: Point,
    pub input_pins: Vec<Pin>,
    /// 该放置所驱动的位编号。
    pub bit: usize,
}

#[derive(Debug, Clone)]
pub struct Wire {
    pub net: usize,
    pub from: Point,
    pub to: Point,
    pub axis: Axis,
}

impl Wire {
    pub fn length(&self) -> u32 {
        match self.axis {
            Axis::X => self.to.x - self.from.x,
            Axis::Y => self.to.y - self.from.y,
            Axis::Z => self.to.z - self.from.z,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Repeater {
    pub net: usize,
    pub pos: Point,
    pub axis: Axis,
}

#[derive(Debug, Clone)]
pub struct NetRoute {
    pub id: usize,
    pub driver: Point,
    pub sinks: Vec<Point>,
    /// 布线所在层（z），0 表示无需布线。
    pub layer: u32,
    pub wires: Vec<Wire>,
    pub repeaters: Vec<Repeater>,
    /// 曼哈顿长度，单位方块。
    pub length: u32,
    /// 中继器带来的延迟，单位 redstone tick。
    pub delay: u32,
}

#[derive(Debug, Clone, Default)]
pub struct LayoutStats {
    pub size: [u32; 3],
    pub cell_count: usize,
    pub net_count: usize,
    pub wire_blocks: u64,
    pub repeater_count: usize,
    pub max_net_length: u32,
    pub wire_delay: u32,
    pub layers: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    /// 两个放置占用同一个方块。
    Overlap(Point),
    /// 不同网络占用同一个布线方块。
    WireConflict { pos: Point, nets: (usize, usize) },
    /// 引脚落在单元占位内部。
    PinInsideCell { cell: String, pin: Point },
    /// 网络缺少驱动源。
    MissingDriver { bit: usize },
    /// 引脚没有被任何网络覆盖。
    UnroutedSink { bit: usize, pin: Point },
    /// 三维网格中找不到可用的布线路径。
    Unroutable { bit: usize, pin: Point },
}

#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub name: String,
    pub placements: Vec<Placement>,
    pub nets: Vec<NetRoute>,
    pub stats: LayoutStats,
    /// 构建阶段发现的问题（几何问题由 [`Layout::verify`] 另行检查）。
    pub errors: Vec<LayoutError>,
}

impl Layout {
    /// 几何自检：占位重叠、布线冲突、引脚未连接。
    pub fn verify(&self) -> Vec<LayoutError> {
        let mut errors = self.errors.clone();

        // 1. z=0 平面上的占位占用（MVP 平面布局）。
        let mut occupied: HashMap<Point, String> = HashMap::new();
        for p in &self.placements {
            for dx in 0..p.footprint[0] {
                for dy in 0..p.footprint[1] {
                    let q = Point::new(p.pos.x + dx, p.pos.y + dy, p.pos.z);
                    if occupied.insert(q, p.name.clone()).is_some() {
                        errors.push(LayoutError::Overlap(q));
                    }
                }
            }
        }

        // 2. 引脚不得落在任何单元占位内部（自身除外）。
        for p in &self.placements {
            let pins = p
                .input_pins
                .iter()
                .map(|pin| pin.point)
                .chain(std::iter::once(p.output_pin));
            for pin in pins {
                if let Some(owner) = occupied.get(&pin) {
                    if owner != &p.name {
                        errors.push(LayoutError::PinInsideCell {
                            cell: owner.clone(),
                            pin,
                        });
                    }
                }
            }
        }

        // 3. 布线占用：不同网络不得共享方块。
        let mut wire_owner: HashMap<Point, usize> = HashMap::new();
        for net in &self.nets {
            for w in &net.wires {
                for q in expand_wire(w) {
                    if let Some(prev) = wire_owner.insert(q, net.id) {
                        if prev != net.id {
                            errors.push(LayoutError::WireConflict {
                                pos: q,
                                nets: (prev, net.id),
                            });
                        }
                    }
                }
            }
            for r in &net.repeaters {
                if let Some(prev) = wire_owner.insert(r.pos, net.id) {
                    if prev != net.id {
                        errors.push(LayoutError::WireConflict {
                            pos: r.pos,
                            nets: (prev, net.id),
                        });
                    }
                }
            }
        }

        // 4. 每个输入引脚都必须被某条网络覆盖。
        let mut sink_points: HashSet<Point> = HashSet::new();
        for net in &self.nets {
            sink_points.extend(net.sinks.iter().copied());
        }
        for p in &self.placements {
            for pin in &p.input_pins {
                if !sink_points.contains(&pin.point) {
                    errors.push(LayoutError::UnroutedSink {
                        bit: pin.bit,
                        pin: pin.point,
                    });
                }
            }
        }

        errors
    }

    pub fn placement(&self, name: &str) -> Option<&Placement> {
        self.placements.iter().find(|p| p.name == name)
    }
}

fn expand_wire(w: &Wire) -> Vec<Point> {
    let mut out = Vec::new();
    match w.axis {
        Axis::X => {
            for x in w.from.x..=w.to.x {
                out.push(Point::new(x, w.from.y, w.from.z));
            }
        }
        Axis::Y => {
            for y in w.from.y..=w.to.y {
                out.push(Point::new(w.from.x, y, w.from.z));
            }
        }
        Axis::Z => {
            for z in w.from.z..=w.to.z {
                out.push(Point::new(w.from.x, w.from.y, z));
            }
        }
    }
    out
}

/// 追加一条轴对齐线段，并按每 15 格插入中继器。
fn push_seg(net: &mut NetRoute, from: Point, to: Point, axis: Axis) {
    let (from, to) = match axis {
        Axis::X if from.x <= to.x => (from, to),
        Axis::X => (to, from),
        Axis::Y if from.y <= to.y => (from, to),
        Axis::Y => (to, from),
        Axis::Z if from.z <= to.z => (from, to),
        Axis::Z => (to, from),
    };
    let len = match axis {
        Axis::X => to.x - from.x,
        Axis::Y => to.y - from.y,
        Axis::Z => to.z - from.z,
    };
    if len == 0 {
        return;
    }
    net.length += len;
    if axis != Axis::Z {
        let mut d = REPEATER_PITCH;
        while d < len {
            let pos = match axis {
                Axis::X => Point::new(from.x + d, from.y, from.z),
                _ => Point::new(from.x, from.y + d, from.z),
            };
            net.repeaters.push(Repeater {
                net: net.id,
                pos,
                axis,
            });
            d += REPEATER_PITCH;
        }
    }
    net.wires.push(Wire {
        net: net.id,
        from,
        to,
        axis,
    });
}

/// 两个相邻方格之间的轴向。
fn axis_of(a: Point, b: Point) -> Axis {
    if a.x != b.x {
        Axis::X
    } else if a.y != b.y {
        Axis::Y
    } else {
        Axis::Z
    }
}

/// 把一条方格路径转成线段（同轴连续格合并），并按 15 格插中继器。
fn emit_path(net: &mut NetRoute, path: &[Point]) {
    if path.len() < 2 {
        return;
    }
    let mut run_start = path[0];
    let mut run_axis = axis_of(path[0], path[1]);
    for k in 1..path.len() {
        let a = axis_of(path[k - 1], path[k]);
        if a != run_axis {
            push_seg(net, run_start, path[k - 1], run_axis);
            run_start = path[k - 1];
            run_axis = a;
        }
    }
    push_seg(net, run_start, path[path.len() - 1], run_axis);
}

/// 三维占用表的下标。
fn owner_idx(gw: u32, gh: u32, p: Point) -> usize {
    (((p.z - 1) * gh + p.y) * gw + p.x) as usize
}

/// 单层平面布线的上下文：网格尺寸、层号、占用表与当前网络编号。
struct PlaneRouter<'a> {
    gw: u32,
    gh: u32,
    z: u32,
    owner: &'a [u16],
    id: u16,
}

impl PlaneRouter<'_> {
    /// 在层 `z` 的平面内做 A*，目标是与该网络已布走线相连的任意方格。
    /// 平面内的障碍是他网在该层的方块（平面走线或换层竖线）。
    fn route(&self, start: Point, tree: &HashSet<usize>, hint: Point) -> Option<Vec<Point>> {
        let (gw, gh, z) = (self.gw, self.gh, self.z);
        let n = (gw * gh) as usize;
        let s = (start.y * gw + start.x) as usize;
        let mut dist = vec![u32::MAX; n];
        let mut prev = vec![u32::MAX; n];
        let mut heap = std::collections::BinaryHeap::new();
        dist[s] = 0;
        heap.push(std::cmp::Reverse((manhattan2(start, hint), 0u32, s as u32)));

        while let Some(std::cmp::Reverse((_f, g, cur))) = heap.pop() {
            let cur = cur as usize;
            if g > dist[cur] {
                continue;
            }
            if tree.contains(&cur) {
                let mut path = Vec::new();
                let mut c = cur;
                loop {
                    let p = Point::new((c as u32) % gw, (c as u32) / gw, z);
                    path.push(p);
                    if c == s {
                        break;
                    }
                    let q = prev[c];
                    if q == u32::MAX {
                        return None;
                    }
                    c = q as usize;
                }
                path.reverse();
                return Some(path);
            }
            let (x, y) = ((cur as u32) % gw, (cur as u32) / gw);
            let mut nbs = [None; 4];
            nbs[0] = x.checked_add(1).map(|nx| (nx, y));
            nbs[1] = y.checked_add(1).map(|ny| (x, ny));
            nbs[2] = x.checked_sub(1).map(|nx| (nx, y));
            nbs[3] = y.checked_sub(1).map(|ny| (x, ny));
            for (nx, ny) in nbs.into_iter().flatten() {
                if nx >= gw || ny >= gh {
                    continue;
                }
                let cell = Point::new(nx, ny, z);
                let o = self.owner[owner_idx(gw, gh, cell)];
                if o != 0 && o != self.id {
                    continue;
                }
                let ni = (ny * gw + nx) as usize;
                let ng = g + 1;
                if ng < dist[ni] {
                    dist[ni] = ng;
                    prev[ni] = cur as u32;
                    let h = manhattan2(cell, hint);
                    heap.push(std::cmp::Reverse((ng + h, ng, ni as u32)));
                }
            }
        }
        None
    }
}

fn manhattan2(a: Point, b: Point) -> u32 {
    a.x.abs_diff(b.x) + a.y.abs_diff(b.y)
}

/// 把一条网络的引脚竖列与平面路径登记为占用。
fn commit_footprint(
    owner: &mut [u16],
    gw: u32,
    gh: u32,
    id: u16,
    pins: &[Point],
    paths: &[Vec<Point>],
    z: u32,
) {
    for p in pins {
        for t in 1..=z {
            owner[owner_idx(gw, gh, Point::new(p.x, p.y, t))] = id;
        }
    }
    for path in paths {
        for q in path {
            owner[owner_idx(gw, gh, Point::new(q.x, q.y, z))] = id;
        }
    }
}

/// 释放一条网络已登记的占用（只清自己的方格）。
fn clear_footprint(
    owner: &mut [u16],
    gw: u32,
    gh: u32,
    id: u16,
    pins: &[Point],
    paths: &[Vec<Point>],
    z: u32,
) {
    for p in pins {
        for t in 1..=z {
            let i = owner_idx(gw, gh, Point::new(p.x, p.y, t));
            if owner[i] == id {
                owner[i] = 0;
            }
        }
    }
    for path in paths {
        for q in path {
            let i = owner_idx(gw, gh, Point::new(q.x, q.y, z));
            if owner[i] == id {
                owner[i] = 0;
            }
        }
    }
}

/// 计算每个位节点的组合层级：输入/常量/DFF 输出记 0。
fn levels_of(design: &BitDesign) -> Vec<u32> {
    let mut memo: Vec<Option<u32>> = vec![None; design.bits.len()];
    let mut visiting = vec![false; design.bits.len()];
    for i in 0..design.bits.len() {
        level_of(design, i, &mut memo, &mut visiting);
    }
    memo.into_iter().map(|v| v.unwrap_or(0)).collect()
}

fn level_of(
    design: &BitDesign,
    id: usize,
    memo: &mut Vec<Option<u32>>,
    visiting: &mut Vec<bool>,
) -> u32 {
    if let Some(v) = memo[id] {
        return v;
    }
    if visiting[id] {
        return 0;
    }
    visiting[id] = true;
    let level = match design.bits[id].driver {
        BitDriver::Input | BitDriver::Const(_) => 0,
        BitDriver::Gate(gi) => {
            let g = &design.gates[gi];
            if g.op == BitOp::Dff {
                0
            } else {
                g.args
                    .iter()
                    .map(|a| level_of(design, *a, memo, visiting) + 1)
                    .max()
                    .unwrap_or(1)
            }
        }
    };
    visiting[id] = false;
    memo[id] = Some(level);
    level
}

const LEFT_MARGIN: u32 = 16;
const CELL_GAP: u32 = 4;
/// 每 15 格红石信号衰减一次，必须插入中继器。
const REPEATER_PITCH: u32 = 15;
/// 布线网格的绕行余量（格）。
const ROUTE_MARGIN: u32 = 6;

/// 执行布局与布线。
pub fn layout(
    design: &BitDesign,
    mapped: &MappedDesign,
    lib: &Library,
    _bag: &mut DiagBag,
) -> Layout {
    let levels = levels_of(design);
    let mut errors: Vec<LayoutError> = Vec::new();

    // 按层级分组，保持实例原始顺序以稳定复现。
    let mut by_level: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, inst) in mapped.instances.iter().enumerate() {
        by_level
            .entry(levels.get(inst.output).copied().unwrap_or(0))
            .or_default()
            .push(i);
    }

    let max_inputs = mapped
        .instances
        .iter()
        .map(|i| i.inputs.len())
        .max()
        .unwrap_or(1) as u32;
    let max_fh = mapped
        .instances
        .iter()
        .filter_map(|i| lib.cells.iter().find(|c| c.id == i.cell))
        .map(|c| c.footprint[1])
        .max()
        .unwrap_or(1)
        .max(1);
    let pin_band = max_fh.max(max_inputs).max(3);
    let row_height = pin_band + 4;

    let mut placements: Vec<Placement> = Vec::new();
    let mut sources: HashMap<usize, Point> = HashMap::new();
    let mut sinks: HashMap<usize, Vec<Point>> = HashMap::new();
    let mut max_cell_right = LEFT_MARGIN;

    for (level, indices) in &by_level {
        let y = level * row_height;
        let mut x = LEFT_MARGIN;
        for &idx in indices {
            let inst = &mapped.instances[idx];
            let cell = match lib.cells.iter().find(|c| c.id == inst.cell) {
                Some(c) => c,
                None => {
                    errors.push(LayoutError::MissingDriver { bit: inst.output });
                    continue;
                }
            };
            let [fw, fh, fz] = cell.footprint;
            let pos = Point::new(x, y, 0);
            let mut pins = Vec::new();
            for (i, (port, bit)) in inst.inputs.iter().enumerate() {
                let point = Point::new(x - 1, y + i as u32, 0);
                pins.push(Pin {
                    port: port.clone(),
                    point,
                    bit: *bit,
                });
                sinks.entry(*bit).or_default().push(point);
            }
            let output_pin = Point::new(x + fw, y + fh / 2, 0);
            placements.push(Placement {
                kind: PlacementKind::Cell,
                cell: inst.cell.clone(),
                name: inst.name.clone(),
                pos,
                footprint: [fw, fh, fz],
                output_pin,
                input_pins: pins,
                bit: inst.output,
            });
            sources.insert(inst.output, output_pin);
            max_cell_right = max_cell_right.max(x + fw);
            x += fw + CELL_GAP;
        }
    }

    // 输入端口：左侧一列，每个输入位一个引脚。
    let mut port_index = 0u32;
    for (name, bits) in &mapped.inputs {
        for &bit in bits {
            let pos = Point::new(0, 2 + port_index * 2, 0);
            placements.push(Placement {
                kind: PlacementKind::Input,
                cell: "port_in".to_string(),
                name: format!("in_{}_{}", name, bit),
                pos,
                footprint: [1, 1, 1],
                output_pin: pos,
                input_pins: Vec::new(),
                bit,
            });
            sources.insert(bit, pos);
            port_index += 1;
        }
    }

    // 输出端口：右侧一列。
    let right_x = max_cell_right + 8;
    let mut out_pin_y = 0u32;
    for (name, bits) in &mapped.outputs {
        for &bit in bits {
            let pos = Point::new(right_x, 2 + out_pin_y * 2, 0);
            placements.push(Placement {
                kind: PlacementKind::Output,
                cell: "port_out".to_string(),
                name: format!("out_{}_{}", name, bit),
                pos,
                footprint: [1, 1, 1],
                output_pin: pos,
                input_pins: vec![Pin {
                    port: "in".to_string(),
                    point: pos,
                    bit,
                }],
                bit,
            });
            sinks.entry(bit).or_default().push(pos);
            out_pin_y += 1;
        }
    }

    // 常量源：单独放在最下方一行。
    let mut const_bits: Vec<usize> = sinks
        .keys()
        .copied()
        .filter(|bit| {
            !sources.contains_key(bit)
                && matches!(
                    design.bits.get(*bit).map(|b| &b.driver),
                    Some(BitDriver::Const(_))
                )
        })
        .collect();
    const_bits.sort_unstable();
    let bottom = by_level.keys().next_back().copied().unwrap_or(0) * row_height;
    let const_y = bottom.max(out_pin_y * 2) + 10;
    for (k, bit) in const_bits.iter().enumerate() {
        let value = matches!(
            design.bits.get(*bit).map(|b| &b.driver),
            Some(BitDriver::Const(true))
        );
        let pos = Point::new(2 + k as u32 * 2, const_y, 0);
        placements.push(Placement {
            kind: PlacementKind::Constant(value),
            cell: "const".to_string(),
            name: format!("const_{}", bit),
            pos,
            footprint: [1, 1, 1],
            output_pin: pos,
            input_pins: Vec::new(),
            bit: *bit,
        });
        sources.insert(*bit, pos);
    }

    // 建立网络：源 → 全部汇点。
    let mut bit_list: Vec<usize> = sinks.keys().copied().collect();
    bit_list.sort_unstable();

    // 布线网格边界：覆盖全部引脚与单元，并留出绕行余量。
    let mut max_x = 1u32;
    let mut max_y = 1u32;
    for p in &placements {
        max_x = max_x.max(p.pos.x + p.footprint[0]);
        max_y = max_y.max(p.pos.y + p.footprint[1]);
        max_y = max_y.max(p.output_pin.y);
        for pin in &p.input_pins {
            max_x = max_x.max(pin.point.x);
            max_y = max_y.max(pin.point.y);
        }
    }
    let gw = max_x + ROUTE_MARGIN;
    let gh = max_y + ROUTE_MARGIN;

    let mut plans: Vec<(usize, Point, Vec<Point>)> = Vec::new();
    let mut nets: Vec<NetRoute> = Vec::new();
    for (id, &bit) in bit_list.iter().enumerate() {
        let source = match sources.get(&bit).copied() {
            Some(p) => p,
            None => {
                errors.push(LayoutError::MissingDriver { bit });
                continue;
            }
        };
        let mut sink_points = sinks.get(&bit).cloned().unwrap_or_default();
        sink_points.sort_unstable();
        sink_points.dedup();
        plans.push((id, source, sink_points.clone()));
        nets.push(NetRoute {
            id,
            driver: source,
            sinks: sink_points,
            layer: 0,
            wires: Vec::new(),
            repeaters: Vec::new(),
            length: 0,
            delay: 0,
        });
    }

    let n = plans.len();
    // 先让每条网络独占一层（层号 = 序号 + 1），从高往低布：布线时低层还没有
    // 任何走线，竖列不会撞上平面走线；平面内只需绕开高层网络的竖列。
    let mut owner = vec![0u16; gw as usize * gh as usize * n.max(1)];
    let mut routed: Vec<Vec<Vec<Point>>> = vec![Vec::new(); n];
    let mut net_z: Vec<u32> = vec![0; n];
    for id in (0..n).rev() {
        let (_, source, sink_points) = &plans[id];
        let source = *source;
        let sink_points = sink_points.clone();
        let z = (id + 1) as u32;
        let id16 = (id + 1) as u16;
        let mut tree: HashSet<usize> = HashSet::new();
        tree.insert((source.y * gw + source.x) as usize);
        let mut paths: Vec<Vec<Point>> = Vec::new();
        let mut ok = true;
        for sink in sink_points.iter().copied() {
            if sink == source {
                continue;
            }
            let router = PlaneRouter {
                gw,
                gh,
                z,
                owner: &owner,
                id: id16,
            };
            match router.route(sink, &tree, source) {
                Some(mut path) => {
                    path.insert(0, Point::new(sink.x, sink.y, z));
                    for q in &path {
                        tree.insert((q.y * gw + q.x) as usize);
                    }
                    paths.push(path);
                }
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if !ok {
            errors.push(LayoutError::Unroutable {
                bit: bit_list[id],
                pin: source,
            });
            continue;
        }
        if paths.is_empty() {
            continue;
        }
        let pins: Vec<Point> = std::iter::once(source)
            .chain(sink_points.iter().copied())
            .collect();
        commit_footprint(&mut owner, gw, gh, id16, &pins, &paths, z);
        net_z[id] = z;
        routed[id] = paths;
    }

    // 层压缩：把每条网络整体下移到能完整容纳的最低层，尽量共享层。
    for id in 0..n {
        let old = net_z[id];
        if old <= 1 {
            continue;
        }
        let id16 = (id + 1) as u16;
        let (_, source, sink_points) = &plans[id];
        let pins: Vec<Point> = std::iter::once(*source)
            .chain(sink_points.iter().copied())
            .collect();
        'cand: for cand in 1..old {
            for p in &pins {
                for t in 1..=cand {
                    let i = owner_idx(gw, gh, Point::new(p.x, p.y, t));
                    if owner[i] != 0 && owner[i] != id16 {
                        continue 'cand;
                    }
                }
            }
            for path in &routed[id] {
                for q in path {
                    let i = owner_idx(gw, gh, Point::new(q.x, q.y, cand));
                    if owner[i] != 0 && owner[i] != id16 {
                        continue 'cand;
                    }
                }
            }
            clear_footprint(&mut owner, gw, gh, id16, &pins, &routed[id], old);
            commit_footprint(&mut owner, gw, gh, id16, &pins, &routed[id], cand);
            net_z[id] = cand;
            break;
        }
    }

    // 按最终层号生成线段与中继器。
    for id in 0..n {
        let z = net_z[id];
        let net = &mut nets[id];
        if z == 0 {
            continue;
        }
        let source = net.driver;
        push_seg(net, source, Point::new(source.x, source.y, z), Axis::Z);
        let paths = std::mem::take(&mut routed[id]);
        for path in paths {
            let sink = path[0];
            let mut full = Vec::with_capacity(path.len() + 1);
            full.push(Point::new(sink.x, sink.y, 0));
            full.extend(path.iter().map(|q| Point::new(q.x, q.y, z)));
            emit_path(net, &full);
        }
    }

    for net in nets.iter_mut() {
        net.layer = net
            .wires
            .iter()
            .map(|w| w.from.z.max(w.to.z))
            .max()
            .unwrap_or(0);
        net.repeaters.sort_by_key(|r| r.pos);
        net.repeaters.dedup_by_key(|r| r.pos);
        net.delay = net.repeaters.len() as u32;
    }

    let mut layout = Layout {
        name: mapped.name.clone(),
        placements,
        nets,
        stats: LayoutStats::default(),
        errors,
    };
    layout.stats = compute_stats(&layout);
    layout
}

fn compute_stats(layout: &Layout) -> LayoutStats {
    let mut max_x = 1u32;
    let mut max_y = 1u32;
    let mut max_z = 1u32;
    let mut cell_count = 0usize;

    for p in &layout.placements {
        max_x = max_x.max(p.pos.x + p.footprint[0]);
        max_y = max_y.max(p.pos.y + p.footprint[1]);
        max_z = max_z.max(p.pos.z + p.footprint[2]);
        if p.kind == PlacementKind::Cell {
            cell_count += 1;
        }
    }

    let mut wire_blocks = 0u64;
    let mut repeater_count = 0usize;
    let mut max_net_length = 0u32;
    let mut wire_delay = 0u32;
    let mut max_layer = 0u32;

    for net in &layout.nets {
        wire_blocks += u64::from(net.length);
        repeater_count += net.repeaters.len();
        max_net_length = max_net_length.max(net.length);
        wire_delay += net.delay;
        max_layer = max_layer.max(net.layer);
        for w in &net.wires {
            max_x = max_x.max(w.from.x.max(w.to.x) + 1);
            max_y = max_y.max(w.from.y.max(w.to.y) + 1);
            max_z = max_z.max(w.from.z.max(w.to.z) + 1);
        }
        for r in &net.repeaters {
            max_x = max_x.max(r.pos.x + 1);
            max_y = max_y.max(r.pos.y + 1);
            max_z = max_z.max(r.pos.z + 1);
        }
    }

    LayoutStats {
        size: [max_x.max(1), max_y.max(1), max_z.max(1)],
        cell_count,
        net_count: layout.nets.len(),
        wire_blocks,
        repeater_count,
        max_net_length,
        wire_delay,
        layers: max_layer,
    }
}

/// 把布局错误上报为诊断（E5xxx）。
pub fn report_layout_errors(layout: &Layout, bag: &mut DiagBag) {
    for e in layout.verify() {
        let span = Span::synthetic();
        match e {
            LayoutError::Overlap(p) => {
                bag.error("E5101", span, format!("占位重叠：{} 被两个放置占用", p))
            }
            LayoutError::WireConflict { pos, nets } => bag.error(
                "E5004",
                span,
                format!("布线冲突：{} 被网络 {} 与 {} 同时占用", pos, nets.0, nets.1),
            ),
            LayoutError::PinInsideCell { cell, pin } => bag.error(
                "E5102",
                span,
                format!("引脚落在单元 `{}` 的占位内：{}", cell, pin),
            ),
            LayoutError::MissingDriver { bit } => {
                bag.error("E5103", span, format!("位 #{} 没有驱动源，无法布线", bit))
            }
            LayoutError::UnroutedSink { bit, pin } => bag.error(
                "E5004",
                span,
                format!("位 #{} 的引脚 {} 未被布线覆盖", bit, pin),
            ),
            LayoutError::Unroutable { bit, pin } => bag.error(
                "E5005",
                span,
                format!("位 #{} 的引脚 {} 找不到可用布线路径", bit, pin),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeaters_are_inserted_every_15_blocks() {
        let mut net = NetRoute {
            id: 0,
            driver: Point::new(0, 0, 1),
            sinks: Vec::new(),
            layer: 1,
            wires: Vec::new(),
            repeaters: Vec::new(),
            length: 0,
            delay: 0,
        };
        push_seg(&mut net, Point::new(0, 0, 1), Point::new(40, 0, 1), Axis::X);
        assert_eq!(net.length, 40);
        assert_eq!(net.repeaters.len(), 2);
        assert_eq!(net.repeaters[0].pos, Point::new(15, 0, 1));
        assert_eq!(net.repeaters[1].pos, Point::new(30, 0, 1));
        assert_eq!(net.repeaters[0].axis, Axis::X);
    }

    #[test]
    fn emit_path_groups_collinear_runs() {
        let mut net = NetRoute {
            id: 0,
            driver: Point::new(0, 0, 1),
            sinks: Vec::new(),
            layer: 1,
            wires: Vec::new(),
            repeaters: Vec::new(),
            length: 0,
            delay: 0,
        };
        // 先沿 +x 走 3 格，再沿 +y 走 2 格，再沿 +z 走 1 格。
        let path = [
            Point::new(0, 0, 1),
            Point::new(1, 0, 1),
            Point::new(2, 0, 1),
            Point::new(3, 0, 1),
            Point::new(3, 1, 1),
            Point::new(3, 2, 1),
            Point::new(3, 2, 2),
        ];
        emit_path(&mut net, &path);
        assert_eq!(net.wires.len(), 3);
        assert_eq!(net.wires[0].axis, Axis::X);
        assert_eq!(net.wires[0].length(), 3);
        assert_eq!(net.wires[1].axis, Axis::Y);
        assert_eq!(net.wires[1].length(), 2);
        assert_eq!(net.wires[2].axis, Axis::Z);
        assert_eq!(net.wires[2].length(), 1);
        assert_eq!(net.length, 6);
    }

    #[test]
    fn plane_router_never_reuses_cells_across_nets() {
        let (gw, gh) = (20u32, 20u32);
        let mut owner = vec![0u16; (gw * gh) as usize];

        // 第一个网络：横穿整行。
        let mut tree = HashSet::new();
        tree.insert(2 * gw as usize + 18);
        let path = PlaneRouter {
            gw,
            gh,
            z: 1,
            owner: &owner,
            id: 1,
        }
        .route(Point::new(2, 2, 1), &tree, Point::new(18, 2, 1))
        .expect("path");
        for q in &path {
            owner[owner_idx(gw, gh, *q)] = 1;
        }

        // 第二个网络必须绕开第一个网络占用的方格。
        let mut tree2 = HashSet::new();
        tree2.insert(18 * gw as usize + 2);
        let path2 = PlaneRouter {
            gw,
            gh,
            z: 1,
            owner: &owner,
            id: 2,
        }
        .route(Point::new(18, 18, 1), &tree2, Point::new(2, 18, 1))
        .expect("path2");
        for q in &path2 {
            assert_ne!(owner[owner_idx(gw, gh, *q)], 1, "复用了他网方格 {q}");
        }
    }
}
