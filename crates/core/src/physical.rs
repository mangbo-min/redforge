//! 真实红石物理布线模型。
//!
//! 抽象的 [`crate::layout::Layout`] 用「每条网络独占一层 + 竖直玻璃柱」表示走线，
//! 那只是可视化：红石线不能悬空，也不能竖直叠放。本模块用 MCHPRS harness 验证过的
//! 原语构造**原版合法**的方块结构：
//!
//! * 红石线（dust）必须坐在实心方块上；
//! * 换层用非反相的「红石线阶梯」：
//!   `低线(y) → 实心块(y) → 高线(y+1)`，信号双向可传；
//! * 两条同层网络交叉时，上面那条走两阶桥：
//!   `y=1` 上桥、`y=2` 支撑、`y=3` 跨越，再下桥；下面那条保持 `y=1`；
//! * 墙火把挂在实心方块的侧面，火把的 `facing` 指向**远离**附着方块的方向。
//!
//! 阶梯与桥梁由 harness 的 `stair_up` / `bridge` 两个 spec 验证：
//! 非反相、无串扰、下方网络照常工作。设计取舍见 `docs/adr/0005-physical-routing.md`。
//!
//! 坐标约定：本模块的 `y` 是竖直方向，`(x, z)` 是水平面，和 `.schem` 的
//! Width/Height/Length 直接对应。

use std::collections::{BTreeMap, BTreeSet};

use crate::export::{
    litematic_bytes, sponge_bytes, BlockState, ExportError, ExportOptions, VoxelGrid,
};

pub mod adder;
pub mod build;
pub mod cells;
pub mod dot_matrix;
pub mod dot_matrix_font;
pub mod dot_matrix_spec;
pub mod route;
pub mod sim;

/// 物理方块坐标；`y` 竖直向上。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockPos {
    pub x: u32,
    pub y: u32,
    pub z: u32,
}

impl BlockPos {
    pub const fn new(x: u32, y: u32, z: u32) -> Self {
        Self { x, y, z }
    }
}

/// 水平四向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir4 {
    North,
    South,
    East,
    West,
}

impl Dir4 {
    /// 水平位移；north 为 `-z`，与 Minecraft 一致。
    pub const fn delta(self) -> (i32, i32) {
        match self {
            Dir4::North => (0, -1),
            Dir4::South => (0, 1),
            Dir4::East => (1, 0),
            Dir4::West => (-1, 0),
        }
    }

    pub const fn opposite(self) -> Dir4 {
        match self {
            Dir4::North => Dir4::South,
            Dir4::South => Dir4::North,
            Dir4::East => Dir4::West,
            Dir4::West => Dir4::East,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Dir4::North => "north",
            Dir4::South => "south",
            Dir4::East => "east",
            Dir4::West => "west",
        }
    }
}

/// 红石线在某个水平方向上的连接形状。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// 不连接。
    None,
    /// 同层相邻红石线。
    Side,
    /// 向上连接到高一层的红石线。
    Up,
}

impl Shape {
    pub const fn as_str(self) -> &'static str {
        match self {
            Shape::None => "none",
            Shape::Side => "side",
            Shape::Up => "up",
        }
    }
}

/// 一个具体的方块状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhysicalBlock {
    Stone,
    Dust {
        east: Shape,
        north: Shape,
        south: Shape,
        west: Shape,
    },
    Repeater {
        delay: u8,
        /// MC 的定义：从输出侧指向输入侧。
        facing: Dir4,
        locked: bool,
        powered: bool,
    },
    Lever {
        powered: bool,
    },
    RedstoneTorch {
        lit: bool,
    },
    RedstoneWallTorch {
        /// 指向远离附着方块的方向。
        facing: Dir4,
        lit: bool,
    },
    RedstoneLamp {
        lit: bool,
    },
    RedstoneBlock,
}

impl PhysicalBlock {
    /// 红石线能否坐在这个方块上，或这个方块能否充当阶梯里的实心块。
    pub fn is_solid(&self) -> bool {
        matches!(
            self,
            PhysicalBlock::Stone
                | PhysicalBlock::RedstoneBlock
                | PhysicalBlock::RedstoneLamp { .. }
        )
    }

    fn to_state(self) -> BlockState {
        match self {
            PhysicalBlock::Stone => BlockState::new("minecraft:stone"),
            PhysicalBlock::Dust {
                east,
                north,
                south,
                west,
            } => BlockState::with(
                "minecraft:redstone_wire",
                &[
                    ("east", east.as_str()),
                    ("north", north.as_str()),
                    ("power", "0"),
                    ("south", south.as_str()),
                    ("west", west.as_str()),
                ],
            ),
            PhysicalBlock::Repeater {
                delay,
                facing,
                locked,
                powered,
            } => {
                let delay = delay.to_string();
                BlockState::with(
                    "minecraft:repeater",
                    &[
                        ("delay", &delay),
                        ("facing", facing.as_str()),
                        ("locked", if locked { "true" } else { "false" }),
                        ("powered", if powered { "true" } else { "false" }),
                    ],
                )
            }
            PhysicalBlock::Lever { powered } => BlockState::with(
                "minecraft:lever",
                &[
                    ("face", "floor"),
                    ("facing", "north"),
                    ("powered", if powered { "true" } else { "false" }),
                ],
            ),
            PhysicalBlock::RedstoneTorch { lit } => BlockState::with(
                "minecraft:redstone_torch",
                &[("lit", if lit { "true" } else { "false" })],
            ),
            PhysicalBlock::RedstoneWallTorch { facing, lit } => BlockState::with(
                "minecraft:redstone_wall_torch",
                &[
                    ("facing", facing.as_str()),
                    ("lit", if lit { "true" } else { "false" }),
                ],
            ),
            PhysicalBlock::RedstoneLamp { lit } => BlockState::with(
                "minecraft:redstone_lamp",
                &[("lit", if lit { "true" } else { "false" })],
            ),
            PhysicalBlock::RedstoneBlock => BlockState::new("minecraft:redstone_block"),
        }
    }
}

/// 物理结构自检错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhysicalError {
    /// 红石线下方没有实心方块，原版会直接掉落。
    FloatingDust(BlockPos),
    /// 写死的连接形状与邻居不符。
    WrongDustShape {
        pos: BlockPos,
        expected: [Shape; 4],
        actual: [Shape; 4],
    },
    /// 中继器 / 红石灯下方没有支撑。
    Unsupported { pos: BlockPos, block: &'static str },
    /// 墙火把背后没有附着方块。
    DetachedWallTorch { pos: BlockPos, facing: Dir4 },
    /// 红石线紧挨着会被强充能的方块。
    ///
    /// 中继器指向的石头、红石块会把功率直接注入相邻红石线；这不是红石线之间
    /// 的连通，路由器按连通性建模时发现不了。`add4` 的 `y1` 网络曾被别的单元
    /// 反相石点亮，导致输出恒 1。
    CoupledDust { pos: BlockPos, source: BlockPos },
    /// 两台中继器处在互相锁定的位置。
    ///
    /// 原版里侧向指过来的一台中继器会把另一台**锁住**：被锁的中继器输出冻结，
    /// 不再跟随输入。这不是任何「连线错误」，只算电平的求值器也看不到，但七段
    /// 译码器板就是这样整块算错的（16 个用例只过了 10 个）。
    LockedRepeater { pos: BlockPos, other: BlockPos },
}

/// 稠密查找缓存：布线时 A* 会做海量 `get`，退化的 BTreeMap 查询是主要热点。
/// 容量按需翻倍；板面过大时退回 `Disabled`，继续用稀疏表，语义不变。
#[derive(Debug, Clone, Default)]
enum DenseLookup {
    #[default]
    Empty,
    Cells {
        cap: [u32; 3],
        cells: Vec<Option<PhysicalBlock>>,
    },
    Disabled,
}

/// 稀疏方块表。构建期用 `BTreeMap`，并带一份稠密查找缓存加速布线；导出时
/// 转成稠密体素网格。
#[derive(Debug, Clone, Default)]
pub struct PhysicalGrid {
    blocks: BTreeMap<BlockPos, PhysicalBlock>,
    size: [u32; 3],
    dense: DenseLookup,
}

impl PhysicalGrid {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn size(&self) -> [u32; 3] {
        self.size
    }

    pub fn get(&self, pos: BlockPos) -> Option<&PhysicalBlock> {
        match &self.dense {
            DenseLookup::Cells { cap, cells } => {
                if pos.x >= cap[0] || pos.y >= cap[1] || pos.z >= cap[2] {
                    return None;
                }
                let idx = pos.x as usize
                    + cap[0] as usize * (pos.z as usize + cap[2] as usize * pos.y as usize);
                cells[idx].as_ref()
            }
            DenseLookup::Empty => None,
            DenseLookup::Disabled => self.blocks.get(&pos),
        }
    }

    pub fn blocks(&self) -> impl Iterator<Item = (&BlockPos, &PhysicalBlock)> {
        self.blocks.iter()
    }

    fn ensure_dense(&mut self, pos: BlockPos) {
        let needs = match &self.dense {
            DenseLookup::Disabled => false,
            DenseLookup::Empty => true,
            DenseLookup::Cells { cap, .. } => pos.x >= cap[0] || pos.y >= cap[1] || pos.z >= cap[2],
        };
        if !needs {
            return;
        }
        let (old_cap, old_cells) = match std::mem::replace(&mut self.dense, DenseLookup::Empty) {
            DenseLookup::Cells { cap, cells } => (cap, cells),
            _ => ([0, 0, 0], Vec::new()),
        };
        let grow = |need: u32, old: u32| -> u32 {
            let mut c = old.max(1);
            while c <= need {
                c = c.saturating_mul(2);
            }
            c
        };
        let cap = [
            grow(pos.x, old_cap[0]),
            grow(pos.y, old_cap[1]),
            grow(pos.z, old_cap[2]),
        ];
        let volume = (cap[0] as usize)
            .checked_mul(cap[1] as usize)
            .and_then(|v| v.checked_mul(cap[2] as usize));
        let Some(volume) = volume else {
            self.dense = DenseLookup::Disabled;
            return;
        };
        // 上限约 16M 格（~128 MB）；超过就用稀疏表，避免大板把内存吃光。
        if volume > 16_000_000 {
            self.dense = DenseLookup::Disabled;
            return;
        }
        let mut cells = vec![None; volume];
        let new_idx = |x: u32, y: u32, z: u32| -> usize {
            x as usize + cap[0] as usize * (z as usize + cap[2] as usize * y as usize)
        };
        if old_cells.is_empty() {
            for (p, b) in &self.blocks {
                cells[new_idx(p.x, p.y, p.z)] = Some(*b);
            }
        } else {
            for y in 0..old_cap[1] {
                for z in 0..old_cap[2] {
                    for x in 0..old_cap[0] {
                        let oi = x as usize
                            + old_cap[0] as usize * (z as usize + old_cap[2] as usize * y as usize);
                        if let Some(b) = old_cells[oi] {
                            cells[new_idx(x, y, z)] = Some(b);
                        }
                    }
                }
            }
        }
        self.dense = DenseLookup::Cells { cap, cells };
    }

    /// 写入方块；同格覆盖。几何正确性由 [`Self::verify`] 负责。
    pub fn set(&mut self, pos: BlockPos, block: PhysicalBlock) {
        self.size[0] = self.size[0].max(pos.x + 1);
        self.size[1] = self.size[1].max(pos.y + 1);
        self.size[2] = self.size[2].max(pos.z + 1);
        self.ensure_dense(pos);
        if let DenseLookup::Cells { cap, cells } = &mut self.dense {
            let idx = pos.x as usize
                + cap[0] as usize * (pos.z as usize + cap[2] as usize * pos.y as usize);
            cells[idx] = Some(block);
        }
        self.blocks.insert(pos, block);
    }

    /// 删除一格方块（尺寸不回缩）。
    pub fn remove(&mut self, pos: BlockPos) -> Option<PhysicalBlock> {
        if let DenseLookup::Cells { cap, cells } = &mut self.dense {
            if pos.x < cap[0] && pos.y < cap[1] && pos.z < cap[2] {
                let idx = pos.x as usize
                    + cap[0] as usize * (pos.z as usize + cap[2] as usize * pos.y as usize);
                cells[idx] = None;
            }
        }
        self.blocks.remove(&pos)
    }

    /// 铺一层石头地板（`y` 给定），覆盖 `width × depth`。
    pub fn fill_floor(&mut self, y: u32, width: u32, depth: u32) {
        for x in 0..width {
            for z in 0..depth {
                self.set(BlockPos::new(x, y, z), PhysicalBlock::Stone);
            }
        }
    }

    /// 只在逻辑平面已有方块的正下方补石头，避免导出整块大地板。
    ///
    /// 布线时可以没有地板，完成后再调用一次；`verify()` 仍然会检查每一格
    /// 红石线是否真的有支撑。
    pub fn support_floor(&mut self) {
        let columns: Vec<_> = self
            .blocks
            .keys()
            .filter(|p| p.y == 1)
            .map(|p| (p.x, p.z))
            .collect();
        for (x, z) in columns {
            let floor = BlockPos::new(x, 0, z);
            if self.get(floor).is_none() {
                self.set(floor, PhysicalBlock::Stone);
            }
        }
    }

    fn neighbor(&self, pos: BlockPos, dir: Dir4) -> Option<BlockPos> {
        let (dx, dz) = dir.delta();
        let x = pos.x as i64 + dx as i64;
        let z = pos.z as i64 + dz as i64;
        if x < 0 || z < 0 {
            return None;
        }
        Some(BlockPos::new(x as u32, pos.y, z as u32))
    }

    fn dust_at(&self, pos: BlockPos) -> bool {
        matches!(self.blocks.get(&pos), Some(PhysicalBlock::Dust { .. }))
    }

    fn solid_at(&self, pos: BlockPos) -> bool {
        self.blocks.get(&pos).is_some_and(PhysicalBlock::is_solid)
    }

    /// 该方块是否会向相邻红石线**直接注入功率**。
    ///
    /// 红石块本身是强充能源；石头被中继器的输出面指向时会被强充能。红石火把
    /// 也直接点亮相邻红石线，但它与单元自己的输出线本来就可能相邻，因此这里
    /// 只检查石头与红石块，避免把模板的故意连接当成错误。
    fn strong_power_source(&self, pos: BlockPos) -> bool {
        match self.blocks.get(&pos) {
            Some(PhysicalBlock::RedstoneBlock) => true,
            Some(PhysicalBlock::Stone) => [Dir4::North, Dir4::South, Dir4::East, Dir4::West]
                .into_iter()
                .any(|dir| {
                    let Some(repeater) = self.neighbor(pos, dir) else {
                        return false;
                    };
                    matches!(
                        self.blocks.get(&repeater),
                        Some(PhysicalBlock::Repeater { facing, .. })
                            if facing.delta() == dir.delta()
                    )
                }),
            _ => false,
        }
    }

    /// 红石线是否朝 `dir` 方向与相邻方块建立「侧面」连接。
    ///
    /// 原版 `RedStoneWireBlock#getConnection` 的规则：
    ///
    /// * 相邻红石线：连接；
    /// * 中继器 / 比较器：只沿它们的朝向轴连接（背面进、正面出），侧面不连；
    /// * 拉杆、红石火把、墙火把、红石灯、红石块等：连接。
    ///
    /// 形状只影响红石线的外观与线对线的连接；但导出时必须写出真实形状，
    /// 否则粘贴后（尤其是 MCHPRS）可能沿用错误状态。
    fn connects_sideways(&self, next: BlockPos, dir: Dir4) -> bool {
        match self.blocks.get(&next) {
            Some(PhysicalBlock::Dust { .. })
            | Some(PhysicalBlock::Lever { .. })
            | Some(PhysicalBlock::RedstoneTorch { .. })
            | Some(PhysicalBlock::RedstoneWallTorch { .. })
            | Some(PhysicalBlock::RedstoneLamp { .. })
            | Some(PhysicalBlock::RedstoneBlock) => true,
            Some(PhysicalBlock::Repeater { facing, .. }) => {
                let (fdx, fdz) = facing.delta();
                let (dx, dz) = dir.delta();
                // 中继器的朝向轴与线的方向平行时才连接（背/正面）。
                (fdx != 0 && dx != 0) || (fdz != 0 && dz != 0)
            }
            _ => false,
        }
    }

    /// 按邻居推导一格红石线应有的四向形状。
    fn expected_shapes(&self, pos: BlockPos) -> [Shape; 4] {
        use Dir4::*;
        let mut out = [Shape::None; 4];
        for (slot, dir) in [East, North, South, West].into_iter().enumerate() {
            let Some(next) = self.neighbor(pos, dir) else {
                continue;
            };
            if self.connects_sideways(next, dir) {
                out[slot] = Shape::Side;
                continue;
            }
            // 上升一阶：本层实心块 + 其正上方红石线。
            let above = BlockPos::new(next.x, next.y + 1, next.z);
            if self.solid_at(next) && self.dust_at(above) {
                out[slot] = Shape::Up;
            }
        }
        out
    }

    /// 重算所有红石线的连接形状。MCHPRS / 原版都会保留粘贴进来的形状
    /// 直到邻居更新，因此必须写出真实形状。
    pub fn refresh_dust_shapes(&mut self) {
        let dust: Vec<BlockPos> = self
            .blocks
            .iter()
            .filter_map(|(pos, block)| matches!(block, PhysicalBlock::Dust { .. }).then_some(*pos))
            .collect();
        for pos in dust {
            let [east, north, south, west] = self.expected_shapes(pos);
            self.set(
                pos,
                PhysicalBlock::Dust {
                    east,
                    north,
                    south,
                    west,
                },
            );
        }
    }

    /// 结构自检：支撑、附着、形状。
    pub fn verify(&self) -> Vec<PhysicalError> {
        self.verify_with_allowed_locks(&BTreeSet::new())
    }

    /// 与 [`Self::verify`] 相同，但放行 `allowed` 中刻意使用侧向锁定作为存储
    /// 单元的中继器（点阵屏的显存/显示锁存阵列）。其余位置一旦出现锁定对
    /// 仍然报错，避免布线意外锁死中继器被这里掩盖。
    pub fn verify_with_allowed_locks(&self, allowed: &BTreeSet<BlockPos>) -> Vec<PhysicalError> {
        let mut errors = Vec::new();
        for (pos, block) in &self.blocks {
            match block {
                PhysicalBlock::Dust {
                    east,
                    north,
                    south,
                    west,
                } => {
                    let below = BlockPos::new(pos.x, pos.y.saturating_sub(1), pos.z);
                    if pos.y == 0 || !self.solid_at(below) {
                        errors.push(PhysicalError::FloatingDust(*pos));
                    }
                    let actual = [*east, *north, *south, *west];
                    let expected = self.expected_shapes(*pos);
                    if actual != expected {
                        errors.push(PhysicalError::WrongDustShape {
                            pos: *pos,
                            expected,
                            actual,
                        });
                    }
                    for (dx, dy, dz) in [
                        (1i64, 0i64, 0i64),
                        (-1, 0, 0),
                        (0, 1, 0),
                        (0, -1, 0),
                        (0, 0, 1),
                        (0, 0, -1),
                    ] {
                        let nx = pos.x as i64 + dx;
                        let ny = pos.y as i64 + dy;
                        let nz = pos.z as i64 + dz;
                        if nx < 0 || ny < 0 || nz < 0 {
                            continue;
                        }
                        let source = BlockPos::new(nx as u32, ny as u32, nz as u32);
                        if self.strong_power_source(source) {
                            errors.push(PhysicalError::CoupledDust { pos: *pos, source });
                        }
                    }
                }
                PhysicalBlock::Repeater { facing, .. } => {
                    let below = BlockPos::new(pos.x, pos.y.saturating_sub(1), pos.z);
                    if pos.y == 0 || !self.solid_at(below) {
                        errors.push(PhysicalError::Unsupported {
                            pos: *pos,
                            block: "repeater",
                        });
                    }
                    for dir in [Dir4::North, Dir4::South, Dir4::East, Dir4::West] {
                        let (dx, dz) = dir.delta();
                        let nx = pos.x as i64 + dx as i64;
                        let nz = pos.z as i64 + dz as i64;
                        if nx < 0 || nz < 0 {
                            continue;
                        }
                        let other_pos = BlockPos::new(nx as u32, pos.y, nz as u32);
                        if let Some(PhysicalBlock::Repeater {
                            facing: other_facing,
                            ..
                        }) = self.get(other_pos)
                        {
                            if repeaters_lock(*pos, *facing, other_pos, *other_facing)
                                && !allowed.contains(pos)
                            {
                                errors.push(PhysicalError::LockedRepeater {
                                    pos: *pos,
                                    other: other_pos,
                                });
                            }
                        }
                    }
                }
                PhysicalBlock::RedstoneLamp { .. } => {
                    let below = BlockPos::new(pos.x, pos.y.saturating_sub(1), pos.z);
                    if pos.y == 0 || !self.solid_at(below) {
                        errors.push(PhysicalError::Unsupported {
                            pos: *pos,
                            block: "redstone_lamp",
                        });
                    }
                }
                PhysicalBlock::RedstoneTorch { .. } => {
                    let below = BlockPos::new(pos.x, pos.y.saturating_sub(1), pos.z);
                    if pos.y == 0 || !self.solid_at(below) {
                        errors.push(PhysicalError::Unsupported {
                            pos: *pos,
                            block: "redstone_torch",
                        });
                    }
                }
                PhysicalBlock::RedstoneWallTorch { facing, .. } => {
                    // `facing` 指向背离墙面的方向：火把在石块东面时 facing=east，
                    // 所以依附的石块在火把的 `opposite()` 方向。
                    let (dx, dz) = facing.opposite().delta();
                    let wall_x = pos.x as i64 + dx as i64;
                    let wall_z = pos.z as i64 + dz as i64;
                    let attached = (wall_x >= 0 && wall_z >= 0)
                        .then(|| BlockPos::new(wall_x as u32, pos.y, wall_z as u32));
                    if !attached.is_some_and(|p| self.solid_at(p)) {
                        errors.push(PhysicalError::DetachedWallTorch {
                            pos: *pos,
                            facing: *facing,
                        });
                    }
                }
                PhysicalBlock::Stone
                | PhysicalBlock::Lever { .. }
                | PhysicalBlock::RedstoneBlock => {}
            }
        }
        errors
    }

    /// 在 `pos` 以 `facing`（输入侧）摆一台中继器，会不会和相邻中继器互相锁定。
    ///
    /// 布线器在落子前要问一次：原版里侧向指过来的中继器会冻结对方输出，纯连通
    /// 性校验查不出来。这里把它变成硬约束。
    pub fn repeater_lock_conflict(&self, pos: BlockPos, facing: Dir4) -> bool {
        for dir in [Dir4::North, Dir4::South, Dir4::East, Dir4::West] {
            let (dx, dz) = dir.delta();
            let nx = pos.x as i64 + dx as i64;
            let nz = pos.z as i64 + dz as i64;
            if nx < 0 || nz < 0 {
                continue;
            }
            let other = BlockPos::new(nx as u32, pos.y, nz as u32);
            if let Some(PhysicalBlock::Repeater {
                facing: other_facing,
                ..
            }) = self.get(other)
            {
                if repeaters_lock(pos, facing, other, *other_facing) {
                    return true;
                }
            }
        }
        false
    }

    /// 导出为 Litematica `.litematic` 字节流。
    /// Export this physical board as Litematica `.litematic` bytes.
    pub fn to_litematic(&self, opts: &ExportOptions) -> Result<Vec<u8>, ExportError> {
        let voxel = self.to_voxel();
        litematic_bytes(&voxel, opts)
    }

    /// 导出为 Sponge v3 `.schem` 字节流。
    /// Export this physical board as Sponge v3 `.schem` bytes.
    pub fn to_sponge(&self, opts: &ExportOptions) -> Result<Vec<u8>, ExportError> {
        let voxel = self.to_voxel();
        sponge_bytes(&voxel, opts)
    }

    fn to_voxel(&self) -> VoxelGrid {
        let mut voxel = VoxelGrid::new(
            self.size[0].max(1),
            self.size[1].max(1),
            self.size[2].max(1),
        );
        for (pos, block) in &self.blocks {
            voxel.set(pos.x, pos.y, pos.z, block.to_state());
        }
        voxel
    }
}

/// 中继器的输出格：`facing` 是输入侧，输出在反方向。
fn repeater_output(pos: BlockPos, facing: Dir4) -> Option<BlockPos> {
    let (dx, dz) = facing.delta();
    let x = pos.x as i64 - dx as i64;
    let z = pos.z as i64 - dz as i64;
    (x >= 0 && z >= 0).then(|| BlockPos::new(x as u32, pos.y, z as u32))
}

/// 两台相邻中继器是否处在「互相锁定」的位置。
///
/// 原版规则：A 的输出正对 B 的侧面，且两者轴向垂直时，B 被 A 锁定。
fn repeaters_lock(a: BlockPos, fa: Dir4, b: BlockPos, fb: Dir4) -> bool {
    let (ax, az) = fa.delta();
    let (bx, bz) = fb.delta();
    if ax * bx + az * bz != 0 {
        // 同轴的中继器首尾相接只是串联，不会锁定。
        return false;
    }
    repeater_output(a, fa) == Some(b) || repeater_output(b, fb) == Some(a)
}

/// 用物理原语搭出 harness 里验证过的桥接电路。
///
/// 下层网络沿 X 直走；上层网络爬两阶、跨过下层、再下两阶。
/// 另外放一格孤立红石线，用来验证没有串扰。
pub fn bridge_demo() -> PhysicalGrid {
    use PhysicalBlock::*;

    let mut grid = PhysicalGrid::new();
    grid.fill_floor(0, 20, 20);

    // 下层网络 L：沿 X 的红石线，z=10。
    grid.set(BlockPos::new(1, 1, 10), Lever { powered: false });
    for x in 2..=10 {
        grid.set(
            BlockPos::new(x, 1, 10),
            Dust {
                east: Shape::None,
                north: Shape::None,
                south: Shape::None,
                west: Shape::None,
            },
        );
    }
    grid.set(BlockPos::new(11, 1, 10), RedstoneLamp { lit: false });

    // 上层网络 U：沿 +z 爬两阶，在 y=3 跨越，再下两阶。
    grid.set(BlockPos::new(8, 1, 2), Lever { powered: false });
    grid.set(
        BlockPos::new(8, 1, 3),
        Dust {
            east: Shape::None,
            north: Shape::None,
            south: Shape::None,
            west: Shape::None,
        },
    );
    grid.set(BlockPos::new(8, 1, 4), Stone);
    grid.set(
        BlockPos::new(8, 2, 4),
        Dust {
            east: Shape::None,
            north: Shape::None,
            south: Shape::None,
            west: Shape::None,
        },
    );
    grid.set(BlockPos::new(8, 2, 5), Stone);
    for z in 5..=14 {
        grid.set(
            BlockPos::new(8, 3, z),
            Dust {
                east: Shape::None,
                north: Shape::None,
                south: Shape::None,
                west: Shape::None,
            },
        );
        grid.set(BlockPos::new(8, 2, z), Stone);
    }
    grid.set(
        BlockPos::new(8, 2, 15),
        Dust {
            east: Shape::None,
            north: Shape::None,
            south: Shape::None,
            west: Shape::None,
        },
    );
    grid.set(BlockPos::new(8, 1, 15), Stone);
    grid.set(
        BlockPos::new(8, 1, 16),
        Dust {
            east: Shape::None,
            north: Shape::None,
            south: Shape::None,
            west: Shape::None,
        },
    );
    grid.set(BlockPos::new(8, 1, 17), RedstoneLamp { lit: false });

    // 下层网络上方的一格孤立红石线：不得被串扰。
    grid.set(BlockPos::new(5, 2, 10), Stone);
    grid.set(
        BlockPos::new(5, 3, 10),
        Dust {
            east: Shape::None,
            north: Shape::None,
            south: Shape::None,
            west: Shape::None,
        },
    );

    grid.refresh_dust_shapes();
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dust(grid: &PhysicalGrid, x: u32, y: u32, z: u32) -> (Shape, Shape, Shape, Shape) {
        match grid.get(BlockPos::new(x, y, z)) {
            Some(PhysicalBlock::Dust {
                east,
                north,
                south,
                west,
            }) => (*east, *north, *south, *west),
            other => panic!("expected dust at ({x},{y},{z}), got {other:?}"),
        }
    }

    #[test]
    fn bridge_demo_is_physically_valid() {
        let grid = bridge_demo();
        assert_eq!(grid.verify(), Vec::new());
    }

    #[test]
    fn bridge_demo_has_the_validated_shapes() {
        let grid = bridge_demo();
        // 上桥第一阶：低线朝南接高一层的线；北侧拉杆建立侧面连接。
        assert_eq!(
            dust(&grid, 8, 1, 3),
            (Shape::None, Shape::Side, Shape::Up, Shape::None)
        );
        // 上桥第二阶。
        assert_eq!(
            dust(&grid, 8, 2, 4),
            (Shape::None, Shape::None, Shape::Up, Shape::None)
        );
        // 跨段在 z=10 与下层正交，只有南北两侧是同层线。
        assert_eq!(
            dust(&grid, 8, 3, 10),
            (Shape::None, Shape::Side, Shape::Side, Shape::None)
        );
        // 下桥第一阶：朝北接高一层的线。
        assert_eq!(
            dust(&grid, 8, 2, 15),
            (Shape::None, Shape::Up, Shape::None, Shape::None)
        );
        // 下桥第二阶：朝北接高一层的线；南侧红石灯建立侧面连接。
        assert_eq!(
            dust(&grid, 8, 1, 16),
            (Shape::None, Shape::Up, Shape::Side, Shape::None)
        );
    }

    #[test]
    fn isolated_dust_has_no_connections() {
        let grid = bridge_demo();
        assert_eq!(
            dust(&grid, 5, 3, 10),
            (Shape::None, Shape::None, Shape::None, Shape::None)
        );
    }

    #[test]
    fn floating_dust_is_rejected() {
        let mut grid = bridge_demo();
        // 抽掉一格地板，线上方的红石线失去支撑。
        grid.remove(BlockPos::new(7, 0, 10));
        assert!(grid
            .verify()
            .contains(&PhysicalError::FloatingDust(BlockPos::new(7, 1, 10))));
    }

    #[test]
    fn wrong_dust_shape_is_rejected() {
        let mut grid = bridge_demo();
        grid.set(
            BlockPos::new(8, 1, 3),
            PhysicalBlock::Dust {
                east: Shape::None,
                north: Shape::None,
                south: Shape::None,
                west: Shape::None,
            },
        );
        assert!(grid
            .verify()
            .iter()
            .any(|e| matches!(e, PhysicalError::WrongDustShape { pos, .. } if *pos == BlockPos::new(8, 1, 3))));
    }

    #[test]
    fn wall_torch_attaches_to_the_block_behind_it() {
        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, 6, 4);
        // 石块在火把西侧，火把 facing=east 背离石块 —— 与原版墙火把一致。
        grid.set(BlockPos::new(1, 1, 1), PhysicalBlock::Stone);
        grid.set(
            BlockPos::new(2, 1, 1),
            PhysicalBlock::RedstoneWallTorch {
                facing: Dir4::East,
                lit: true,
            },
        );
        assert_eq!(grid.verify(), Vec::new());

        // 把石块挪到火把东侧，火把就悬空了。
        grid.remove(BlockPos::new(1, 1, 1));
        grid.set(BlockPos::new(3, 1, 1), PhysicalBlock::Stone);
        assert!(grid.verify().iter().any(|e| matches!(
            e,
            PhysicalError::DetachedWallTorch { pos, .. } if *pos == BlockPos::new(2, 1, 1)
        )));
    }

    #[test]
    fn dust_next_to_a_strongly_powered_stone_is_rejected() {
        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, 8, 6);
        // 中继器 facing=West：输入在西、输出在东，强充能东侧石头。
        grid.set(
            BlockPos::new(2, 1, 2),
            PhysicalBlock::Repeater {
                delay: 1,
                facing: Dir4::West,
                locked: false,
                powered: false,
            },
        );
        grid.set(BlockPos::new(3, 1, 2), PhysicalBlock::Stone);
        grid.set(
            BlockPos::new(3, 1, 3),
            PhysicalBlock::Dust {
                east: Shape::None,
                north: Shape::None,
                south: Shape::None,
                west: Shape::None,
            },
        );
        grid.refresh_dust_shapes();
        assert!(grid.verify().iter().any(|e| matches!(
            e,
            PhysicalError::CoupledDust { pos, source }
                if *pos == BlockPos::new(3, 1, 3) && *source == BlockPos::new(3, 1, 2)
        )));
    }

    #[test]
    fn a_repeater_pointing_into_another_ones_side_is_a_lock() {
        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, 6, 6);
        // A 在 (2,1,2)，输入在西 → 输出朝东。
        grid.set(
            BlockPos::new(2, 1, 2),
            PhysicalBlock::Repeater {
                delay: 1,
                facing: Dir4::West,
                locked: false,
                powered: false,
            },
        );
        // B 在 (2,1,1)，输入在北 → 输出朝南，正对 A 的侧面。
        grid.set(
            BlockPos::new(2, 1, 1),
            PhysicalBlock::Repeater {
                delay: 1,
                facing: Dir4::North,
                locked: false,
                powered: false,
            },
        );
        assert!(grid.verify().iter().any(|e| matches!(
            e,
            PhysicalError::LockedRepeater { pos, other }
                if *pos == BlockPos::new(2, 1, 2) && *other == BlockPos::new(2, 1, 1)
        )));
        // 布线器落子前必须能问出同样的答案。
        assert!(grid.repeater_lock_conflict(BlockPos::new(2, 1, 1), Dir4::North));
        assert!(!grid.repeater_lock_conflict(BlockPos::new(4, 1, 2), Dir4::West));
        // 只有显式放行的锁定对才被忽略（点阵屏存储阵列用）。
        let allowed: BTreeSet<BlockPos> = [BlockPos::new(2, 1, 2), BlockPos::new(2, 1, 1)]
            .into_iter()
            .collect();
        assert!(!grid
            .verify_with_allowed_locks(&allowed)
            .iter()
            .any(|e| matches!(e, PhysicalError::LockedRepeater { .. })));
        let wrong: BTreeSet<BlockPos> = [BlockPos::new(3, 1, 2)].into_iter().collect();
        assert!(grid
            .verify_with_allowed_locks(&wrong)
            .iter()
            .any(|e| matches!(e, PhysicalError::LockedRepeater { .. })));
    }

    #[test]
    fn repeaters_in_series_do_not_lock_each_other() {
        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, 8, 4);
        for x in 2..=4 {
            grid.set(
                BlockPos::new(x, 1, 2),
                PhysicalBlock::Repeater {
                    delay: 1,
                    facing: Dir4::West,
                    locked: false,
                    powered: false,
                },
            );
        }
        assert_eq!(grid.verify(), Vec::new());
    }

    #[test]
    fn bridge_demo_exports_sponge() {
        let grid = bridge_demo();
        let opts = ExportOptions::new("harness_bridge_rust");
        let bytes = grid.to_sponge(&opts).expect("export");
        assert!(bytes.len() > 100);
    }

    #[test]
    fn bridge_demo_exports_litematic() {
        use std::io::Read;

        let grid = bridge_demo();
        let opts = ExportOptions::new("harness_bridge_rust");
        let bytes = grid.to_litematic(&opts).expect("export litematic");
        assert_eq!(&bytes[..2], &[0x1f, 0x8b], "不是 gzip 流");
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .read_to_end(&mut raw)
            .expect("gunzip");
        let (root_name, root) = crate::nbt::from_bytes(&raw).expect("parse nbt");
        assert_eq!(root_name, "");
        let crate::nbt::Tag::Compound(items) = root else {
            panic!("根不是 compound");
        };
        assert!(items
            .iter()
            .any(|(name, tag)| name == "Regions" && matches!(tag, crate::nbt::Tag::Compound(_))));
    }
}
