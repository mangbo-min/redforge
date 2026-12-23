//! `.litematic` / `.schem` 导出：把布局结果转成方块网格并写入结构文件。
//!
//! 当前是 **结构可视化导出**：标准单元用彩色混凝土示意，布线用按层着色的
//! 染色玻璃示意，中继器用中继器方块标记。它保证文件格式合法、可在 Litematica /
//! WorldEdit 中加载查看，但单元内部尚未实现真实红石电路，因此不等同于可运行电路。
//!
//! 格式决策见 `docs/adr/0004-export.md`。

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::write::GzEncoder;
use flate2::Compression;
use std::io::Write;

use crate::layout::{Axis, Layout, PlacementKind, Point};
use crate::nbt::{self, Tag};

/// 1.20.1 的 DataVersion；1.20.x 均可加载。
pub const DATA_VERSION_1_20: i32 = 3465;
/// Litematica 结构格式版本（当前主线）。
pub const LITEMATIC_VERSION: i32 = 6;
pub const LITEMATIC_SUBVERSION: i32 = 1;

/// 导出选项。
#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub name: String,
    pub author: String,
    pub description: String,
    pub data_version: i32,
    /// 固定写入的时间戳（毫秒）；`None` 表示使用当前时间。测试用于保证可复现。
    pub time_millis: Option<i64>,
}

impl ExportOptions {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            author: "RedForge".into(),
            description: "由 RedForge 生成的结构示意图".into(),
            data_version: DATA_VERSION_1_20,
            time_millis: None,
        }
    }
}

/// 导出错误。
#[derive(Debug, Clone, PartialEq)]
pub enum ExportError {
    /// 布局自校验未通过，拒绝导出。
    InvalidLayout(usize),
    /// 布局尺寸超出可编码范围。
    TooLarge,
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::InvalidLayout(n) => {
                write!(f, "布局存在 {n} 个几何错误，拒绝导出")
            }
            ExportError::TooLarge => write!(f, "结构尺寸超出导出范围"),
        }
    }
}

impl std::error::Error for ExportError {}

/// 一个方块状态：方块 ID 加有序属性。
///
/// 物理布线模块（[`crate::physical`]）也用它生成真实方块，所以对 crate 内可见。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct BlockState {
    name: String,
    props: Vec<(String, String)>,
}

impl BlockState {
    pub(crate) fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            props: Vec::new(),
        }
    }

    pub(crate) fn with(name: &str, props: &[(&str, &str)]) -> Self {
        Self {
            name: name.to_string(),
            props: props
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect(),
        }
    }

    fn to_nbt(&self) -> Tag {
        let mut items = vec![("Name".to_string(), Tag::String(self.name.clone()))];
        if !self.props.is_empty() {
            let props = self
                .props
                .iter()
                .map(|(k, v)| (k.clone(), Tag::String(v.clone())));
            items.push(("Properties".to_string(), Tag::compound(props)));
        }
        Tag::compound(items)
    }

    /// Sponge v3 的方块状态字符串，如 `minecraft:repeater[delay=1,facing=east]`。
    fn key(&self) -> String {
        if self.props.is_empty() {
            return self.name.clone();
        }
        let props: Vec<String> = self.props.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("{}[{}]", self.name, props.join(","))
    }
}

/// 体素网格，坐标顺序为 Litematica 约定：x 最快，其次 z，最后 y（竖直）。
pub(crate) struct VoxelGrid {
    sx: u32,
    sy: u32,
    sz: u32,
    palette: Vec<BlockState>,
    ids: HashMap<BlockState, u16>,
    data: Vec<u16>,
}

impl VoxelGrid {
    pub(crate) fn new(sx: u32, sy: u32, sz: u32) -> Self {
        let mut grid = Self {
            sx,
            sy,
            sz,
            palette: Vec::new(),
            ids: HashMap::new(),
            data: vec![0; (sx * sy * sz) as usize],
        };
        // 0 号永远是空气。
        grid.id(BlockState::new("minecraft:air"));
        grid
    }

    fn id(&mut self, state: BlockState) -> u16 {
        if let Some(id) = self.ids.get(&state) {
            return *id;
        }
        let id = self.palette.len() as u16;
        self.palette.push(state.clone());
        self.ids.insert(state, id);
        id
    }

    fn index(&self, x: u32, y: u32, z: u32) -> usize {
        ((y * self.sz + z) * self.sx + x) as usize
    }

    pub(crate) fn set(&mut self, x: u32, y: u32, z: u32, state: BlockState) {
        if x >= self.sx || y >= self.sy || z >= self.sz {
            return;
        }
        let id = self.id(state);
        let i = self.index(x, y, z);
        self.data[i] = id;
    }

    fn is_empty(&self, x: u32, y: u32, z: u32) -> bool {
        self.data[self.index(x, y, z)] == 0
    }

    fn set_if_empty(&mut self, x: u32, y: u32, z: u32, state: BlockState) {
        if self.is_empty(x, y, z) {
            self.set(x, y, z, state);
        }
    }

    fn volume(&self) -> usize {
        self.data.len()
    }

    fn non_air(&self) -> usize {
        self.data.iter().filter(|&&v| v != 0).count()
    }

    /// 按 Litematica 的位宽规则打包：bits = max(2, ceil(log2(palette)))，跨 long 紧排。
    fn packed_states(&self) -> (u8, Vec<i64>) {
        let bits = if self.palette.len() <= 1 {
            2
        } else {
            let needed = 64 - ((self.palette.len() as u64 - 1).leading_zeros() as u8);
            needed.max(2)
        };
        let total_bits = self.data.len() * bits as usize;
        let mut longs = vec![0u64; total_bits.div_ceil(64)];
        for (i, &value) in self.data.iter().enumerate() {
            let start = i * bits as usize;
            let slot = start / 64;
            let offset = start % 64;
            let v = value as u64;
            longs[slot] |= v << offset;
            if offset + bits as usize > 64 {
                longs[slot + 1] |= v >> (64 - offset);
            }
        }
        (bits, longs.into_iter().map(|v| v as i64).collect())
    }
}

fn cell_block(cell: &str, kind: &PlacementKind) -> BlockState {
    let name = match kind {
        PlacementKind::Input => "minecraft:lime_concrete",
        PlacementKind::Output => "minecraft:green_concrete",
        PlacementKind::Constant(true) => "minecraft:redstone_block",
        PlacementKind::Constant(false) => "minecraft:black_concrete",
        PlacementKind::Cell => match cell {
            "rs_not" => "minecraft:white_concrete",
            "rs_buf" => "minecraft:light_gray_concrete",
            "rs_and2" => "minecraft:red_concrete",
            "rs_or2" => "minecraft:blue_concrete",
            "rs_xor2" => "minecraft:orange_concrete",
            "rs_nand2" => "minecraft:magenta_concrete",
            "rs_nor2" => "minecraft:cyan_concrete",
            "rs_mux2" => "minecraft:yellow_concrete",
            "rs_dff" => "minecraft:purple_concrete",
            _ => "minecraft:pink_concrete",
        },
    };
    BlockState::new(name)
}

const LAYER_GLASS: [&str; 16] = [
    "minecraft:white_stained_glass",
    "minecraft:orange_stained_glass",
    "minecraft:magenta_stained_glass",
    "minecraft:light_blue_stained_glass",
    "minecraft:yellow_stained_glass",
    "minecraft:lime_stained_glass",
    "minecraft:pink_stained_glass",
    "minecraft:gray_stained_glass",
    "minecraft:light_gray_stained_glass",
    "minecraft:cyan_stained_glass",
    "minecraft:purple_stained_glass",
    "minecraft:blue_stained_glass",
    "minecraft:brown_stained_glass",
    "minecraft:green_stained_glass",
    "minecraft:red_stained_glass",
    "minecraft:black_stained_glass",
];

fn wire_block(layer: u32) -> BlockState {
    let idx = layer as usize % LAYER_GLASS.len();
    BlockState::new(LAYER_GLASS[idx])
}

/// 把布局映射为体素网格。坐标变换：布局 `(x, y, z)` → 结构 `(x, z + 1, y)`，
/// 在最底层加一层石头作为视觉基板（stone 比 smooth_stone 的工具兼容性更广）。
fn build_grid(layout: &Layout) -> VoxelGrid {
    let sx = layout.stats.size[0].max(1) + 1;
    let sz = layout.stats.size[1].max(1) + 1;
    let sy = layout.stats.size[2].max(1) + 2;
    let mut grid = VoxelGrid::new(sx, sy, sz);

    let floor = BlockState::new("minecraft:stone");
    for x in 0..sx {
        for z in 0..sz {
            grid.set(x, 0, z, floor.clone());
        }
    }

    for p in &layout.placements {
        let state = cell_block(&p.cell, &p.kind);
        let y0 = p.pos.z + 1;
        for dx in 0..p.footprint[0] {
            for dz in 0..p.footprint[1] {
                for dy in 0..p.footprint[2] {
                    grid.set(p.pos.x + dx, y0 + dy, p.pos.y + dz, state.clone());
                }
            }
        }
    }

    // 线段：按网络所在层着色；竖直段自然形成一列玻璃。
    for net in &layout.nets {
        let state = wire_block(net.layer);
        for wire in &net.wires {
            for point in line_points(wire.from, wire.to) {
                grid.set_if_empty(point.x, point.z + 1, point.y, state.clone());
            }
        }
        for r in &net.repeaters {
            // 中继器必须覆盖同位置的线网方块，否则会永远被 set_if_empty 挡掉。
            grid.set(
                r.pos.x,
                r.pos.z + 1,
                r.pos.y,
                BlockState::with(
                    "minecraft:repeater",
                    &[
                        ("delay", "1"),
                        ("facing", facing(&r.axis)),
                        ("locked", "false"),
                        ("powered", "false"),
                    ],
                ),
            );
        }
    }

    grid
}

fn facing(axis: &Axis) -> &'static str {
    match axis {
        Axis::X => "east",
        Axis::Y => "south",
        // 中继器不支持竖直朝向；竖直走线不会生成中继器，这里仅作兜底。
        Axis::Z => "east",
    }
}

/// 沿一条轴对齐线段枚举全部整数格点（含两端）。
fn line_points(from: Point, to: Point) -> Vec<Point> {
    let mut out = Vec::new();
    let mut p = from;
    loop {
        out.push(p);
        if p == to {
            break;
        }
        if p.x != to.x {
            p.x = if p.x < to.x { p.x + 1 } else { p.x - 1 };
        } else if p.y != to.y {
            p.y = if p.y < to.y { p.y + 1 } else { p.y - 1 };
        } else if p.z != to.z {
            p.z = if p.z < to.z { p.z + 1 } else { p.z - 1 };
        } else {
            break;
        }
    }
    out
}

/// 生成 `.litematic` 文件的 gzip 字节流。
/// Generate gzip-compressed `.litematic` bytes from a logical layout.
pub fn export_litematic(layout: &Layout, opts: &ExportOptions) -> Result<Vec<u8>, ExportError> {
    let grid = prepare(layout)?;
    litematic_bytes(&grid, opts)
}

/// 把一个已经构造好的体素网格写成 Litematica `.litematic` 字节流。
///
/// 与 [`sponge_bytes`] 一样，物理布线模块可以直接传入真实方块网格。
/// Encode an already-built voxel grid as Litematica bytes; physical boards can
/// use this directly without going through the abstract logical layout.
pub(crate) fn litematic_bytes(
    grid: &VoxelGrid,
    opts: &ExportOptions,
) -> Result<Vec<u8>, ExportError> {
    if grid.sx > i32::MAX as u32 || grid.sy > i32::MAX as u32 || grid.sz > i32::MAX as u32 {
        return Err(ExportError::TooLarge);
    }

    let (bits, states) = grid.packed_states();
    debug_assert!((2..=32).contains(&bits));

    let now = timestamp(opts);

    let palette: Vec<Tag> = grid.palette.iter().map(BlockState::to_nbt).collect();
    let region = Tag::compound([
        ("Position", Tag::vec3(0, 0, 0)),
        (
            "Size",
            Tag::vec3(grid.sx as i32, grid.sy as i32, grid.sz as i32),
        ),
        ("BlockStatePalette", Tag::List(palette)),
        ("BlockStates", Tag::LongArray(states)),
        ("Entities", Tag::List(Vec::new())),
        ("TileEntities", Tag::List(Vec::new())),
        ("PendingBlockTicks", Tag::List(Vec::new())),
        ("PendingFluidTicks", Tag::List(Vec::new())),
    ]);

    let metadata = Tag::compound([
        ("Name", Tag::String(opts.name.clone())),
        ("Author", Tag::String(opts.author.clone())),
        ("Description", Tag::String(opts.description.clone())),
        ("RegionCount", Tag::Int(1)),
        ("TotalVolume", Tag::Int(grid.volume() as i32)),
        ("TotalBlocks", Tag::Int(grid.non_air() as i32)),
        (
            "EnclosingSize",
            Tag::vec3(grid.sx as i32, grid.sy as i32, grid.sz as i32),
        ),
        ("TimeCreated", Tag::Long(now)),
        ("TimeModified", Tag::Long(now)),
        (
            "Software",
            Tag::String(format!("RedForge {}", env!("CARGO_PKG_VERSION"))),
        ),
    ]);

    let root = Tag::compound([
        ("MinecraftDataVersion", Tag::Int(opts.data_version)),
        ("Version", Tag::Int(LITEMATIC_VERSION)),
        ("SubVersion", Tag::Int(LITEMATIC_SUBVERSION)),
        ("Metadata", metadata),
        ("Regions", Tag::compound([("main", region)])),
    ]);

    let raw = nbt::to_bytes("", &root);
    gzip(&raw)
}

/// 生成 Sponge Schematic v3（`.schem`）的 gzip 字节流。
pub fn export_sponge(layout: &Layout, opts: &ExportOptions) -> Result<Vec<u8>, ExportError> {
    let grid = prepare(layout)?;
    sponge_bytes(&grid, opts)
}

/// 把一个已经构造好的体素网格写成 Sponge v3 字节流。
///
/// 物理布线模块直接产出方块网格，不需要经过抽象的 [`Layout`]。
pub(crate) fn sponge_bytes(grid: &VoxelGrid, opts: &ExportOptions) -> Result<Vec<u8>, ExportError> {
    if grid.sx > u16::MAX as u32 || grid.sy > u16::MAX as u32 || grid.sz > u16::MAX as u32 {
        return Err(ExportError::TooLarge);
    }

    let now = timestamp(opts);

    // Sponge v3 的调色板是「方块状态字符串 → 整数」，索引顺序与我们的 grid 一致。
    let palette = Tag::compound(
        grid.palette
            .iter()
            .enumerate()
            .map(|(id, state)| (state.key(), Tag::Int(id as i32))),
    );

    // Data 是 varint 流，坐标为 x + z * Width + y * Width * Length，
    // 与 VoxelGrid 的内部索引完全一致。
    let mut data = Vec::with_capacity(grid.data.len());
    for &id in &grid.data {
        write_varint(id as u32, &mut data);
    }

    let blocks = Tag::compound([
        ("Palette", palette),
        ("Data", Tag::ByteArray(data)),
        ("BlockEntities", Tag::List(Vec::new())),
    ]);

    let metadata = Tag::compound([
        ("Name", Tag::String(opts.name.clone())),
        ("Author", Tag::String(opts.author.clone())),
        ("Description", Tag::String(opts.description.clone())),
        ("Date", Tag::Long(now)),
        (
            "Software",
            Tag::String(format!("RedForge {}", env!("CARGO_PKG_VERSION"))),
        ),
    ]);

    let schematic = Tag::compound([
        ("Version", Tag::Int(3)),
        ("DataVersion", Tag::Int(opts.data_version)),
        ("Metadata", metadata),
        ("Width", Tag::Short(grid.sx as i16)),
        ("Height", Tag::Short(grid.sy as i16)),
        ("Length", Tag::Short(grid.sz as i16)),
        ("Offset", Tag::IntArray(vec![0, 0, 0])),
        ("Blocks", blocks),
        ("Entities", Tag::List(Vec::new())),
    ]);

    let raw = nbt::to_bytes("", &Tag::compound([("Schematic", schematic)]));
    gzip(&raw)
}

fn prepare(layout: &Layout) -> Result<VoxelGrid, ExportError> {
    let errors = layout.verify();
    if !errors.is_empty() {
        return Err(ExportError::InvalidLayout(errors.len()));
    }
    Ok(build_grid(layout))
}

fn timestamp(opts: &ExportOptions) -> i64 {
    opts.time_millis.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    })
}

fn gzip(raw: &[u8]) -> Result<Vec<u8>, ExportError> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(raw).map_err(|_| ExportError::TooLarge)?;
    enc.finish().map_err(|_| ExportError::TooLarge)
}

fn write_varint(mut value: u32, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packing_puts_entries_in_order() {
        let mut grid = VoxelGrid::new(2, 1, 2);
        grid.set(0, 0, 0, BlockState::new("a"));
        grid.set(1, 0, 0, BlockState::new("b"));
        grid.set(0, 0, 1, BlockState::new("c"));
        grid.set(1, 0, 1, BlockState::new("d"));
        let (bits, longs) = grid.packed_states();
        assert_eq!(bits, 3);
        assert_eq!(longs.len(), 1);
        // 索引顺序 (y, z, x)：air=0, a=1, b=2, c=3, d=4
        // → 从低位起依次写入 1, 2, 3, 4
        assert_eq!(longs[0] as u64, 1 | (2 << 3) | (3 << 6) | (4 << 9));
    }

    #[test]
    fn line_points_are_inclusive_and_axis_aligned() {
        let pts = line_points(Point::new(1, 2, 3), Point::new(4, 2, 3));
        assert_eq!(pts.len(), 4);
        assert_eq!(pts[0], Point::new(1, 2, 3));
        assert_eq!(pts[3], Point::new(4, 2, 3));
    }

    #[test]
    fn cell_blocks_are_distinct_per_kind() {
        assert_ne!(
            cell_block("rs_and2", &PlacementKind::Cell),
            cell_block("rs_or2", &PlacementKind::Cell)
        );
    }
}
