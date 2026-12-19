//! 真实标准单元模板与最小电路组合。
//!
//! 模板只使用**原版语义**下可工作的结构。关键约束：红石线只能*弱*充能它指向
//! 的方块，而墙火把只有在依附方块被**强**充能（中继器指向方块、红石线压在方块
//! 顶上）时才会熄灭。因此每个「输入 → 石头 → 墙火把」的反相级前面都串一个
//! 中继器，由中继器把输入方块强充能。
//!
//! MCHPRS 会把弱充能也当作强充能，所以旧模板在 harness 里能过、在原版里不能。
//! 这些模板以原版 1.20.4 的真值表为准。
//!
//! 每个模板只描述单元本体，不含拉杆/灯等测试夹具。端口是逻辑平面（`y=1`）上
//! 已经存在的红石线格，路由器可以把自己的网络接到端口上。

use std::collections::HashSet;

use super::route::{place_route, route_path_with, RouteOptions};
use super::{BlockPos, Dir4, PhysicalBlock, PhysicalGrid, Shape};

/// 一个可复用的单元模板，坐标相对单元左下角，全部在 `y=1`。
#[derive(Debug, Clone)]
pub struct CellTemplate {
    pub id: &'static str,
    pub width: u32,
    pub depth: u32,
    /// 输入端口：名称 + 相对 `(x, z)` 的红石线格。
    pub inputs: &'static [(&'static str, (u32, u32))],
    /// 输出端口：相对 `(x, z)` 的红石线格。
    pub output: (u32, u32),
    blocks: Vec<(u32, u32, PhysicalBlock)>,
}

/// 模板放到主网格后的实例。
#[derive(Debug, Clone)]
pub struct CellInstance {
    pub name: &'static str,
    pub inputs: Vec<(&'static str, (u32, u32))>,
    pub output: (u32, u32),
    /// 占位包围盒 `(x0, z0, x1, z1)`，右上开区间。
    pub bbox: (u32, u32, u32, u32),
    /// 「敏感邻格」：紧挨着会被**强充能**的方块（中继器指向的石头、红石块、
    /// 红石火把）的格子。
    ///
    /// 这些方块在某个输入组合下会把功率直接注入相邻红石线。原版里这是
    /// 单格强充能，不是红石线之间的连通，所以路由器按「连通性」建模时看不到
    /// 它。`add4` 的 `y1` 网络就是被别的单元反相石顺带点亮的：看上去布通、
    /// 审计也全绿，但输出恒为 1。布线时必须把这些格子留空。
    pub sensitive: Vec<(u32, u32)>,
}

impl CellInstance {
    /// 单元占位内的全部水平格，用于阻止布线穿模。
    pub fn blocked_cells(&self) -> impl Iterator<Item = (u32, u32)> + '_ {
        let (x0, z0, x1, z1) = self.bbox;
        (z0..z1).flat_map(move |z| (x0..x1).map(move |x| (x, z)))
    }

    pub fn input(&self, name: &str) -> (u32, u32) {
        self.inputs
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, p)| *p)
            .unwrap_or_else(|| panic!("cell {} has no input {name}", self.name))
    }

    /// 输入端口正东一格的中继器位置。
    pub fn input_repeater(&self, name: &str) -> (u32, u32) {
        let (x, z) = self.input(name);
        (x + 1, z)
    }
}

impl CellTemplate {
    fn dust() -> PhysicalBlock {
        PhysicalBlock::Dust {
            east: Shape::None,
            north: Shape::None,
            south: Shape::None,
            west: Shape::None,
        }
    }

    /// 输入侧中继器：输入在西、输出在东。
    ///
    /// 原版里中继器 `facing` 是「由输出侧指向输入侧」，所以这里写 `West`。
    fn input_repeater() -> PhysicalBlock {
        PhysicalBlock::Repeater {
            delay: 1,
            facing: Dir4::West,
            locked: false,
            powered: false,
        }
    }

    fn torch() -> PhysicalBlock {
        PhysicalBlock::RedstoneWallTorch {
            facing: Dir4::East,
            lit: true,
        }
    }

    /// 同层墙火把非门。输入 `a`，输出 `y = NOT a`。
    ///
    /// 输入线 → 中继器 → 石头（强充能）→ 墙火把 → 输出线。
    pub fn not_wall() -> Self {
        use PhysicalBlock::*;
        Self {
            id: "not",
            width: 5,
            depth: 1,
            inputs: &[("a", (0, 0))],
            output: (4, 0),
            blocks: vec![
                (0, 0, Self::dust()),
                (1, 0, Self::input_repeater()),
                (2, 0, Stone),
                (3, 0, Self::torch()),
                (4, 0, Self::dust()),
            ],
        }
    }

    /// 同层 2 输入 AND。端口 `a`、`b`，输出 `y = a AND b`。
    pub fn and_cell() -> Self {
        use PhysicalBlock::*;
        Self {
            id: "and2",
            width: 9,
            depth: 3,
            inputs: &[("a", (0, 0)), ("b", (0, 2))],
            output: (8, 1),
            blocks: vec![
                // 两条输入支路：dust → 中继器 → 石头 → 墙火把（反相）。
                (0, 0, Self::dust()),
                (1, 0, Self::input_repeater()),
                (2, 0, Stone),
                (3, 0, Self::torch()),
                (0, 2, Self::dust()),
                (1, 2, Self::input_repeater()),
                (2, 2, Stone),
                (3, 2, Self::torch()),
                // 反相后的两路在 x=4 合并（OR）。
                (4, 0, Self::dust()),
                (4, 1, Self::dust()),
                (4, 2, Self::dust()),
                // 合并信号经中继器整形，再进末级反相器。
                (5, 1, Self::input_repeater()),
                (6, 1, Stone),
                (7, 1, Self::torch()),
                (8, 1, Self::dust()),
            ],
        }
    }

    /// 同层 2 输入 NAND。
    ///
    /// 两路输入各经「中继器 + 墙火把」反相，反相结果在 x=4 合并：
    /// `NOT a OR NOT b = NAND(a, b)`。合并列本身就是输出，端口在 `(5, 2)`。
    ///
    /// 端口 `a`、`b` 在左侧相隔 4 格，给两条输入网络留出布线通道。
    pub fn nand() -> Self {
        use PhysicalBlock::*;
        Self {
            id: "nand2",
            width: 6,
            depth: 5,
            inputs: &[("a", (0, 0)), ("b", (0, 4))],
            output: (5, 2),
            blocks: vec![
                // 两个输入各自反相。
                (0, 0, Self::dust()),
                (1, 0, Self::input_repeater()),
                (2, 0, Stone),
                (3, 0, Self::torch()),
                (0, 4, Self::dust()),
                (1, 4, Self::input_repeater()),
                (2, 4, Stone),
                (3, 4, Self::torch()),
                // 反相信号沿 x=4 合并（OR），即 NAND。
                (4, 0, Self::dust()),
                (4, 1, Self::dust()),
                (4, 2, Self::dust()),
                (4, 3, Self::dust()),
                (4, 4, Self::dust()),
                // 输出端口单独一格，方便路由器接入。
                (5, 2, Self::dust()),
            ],
        }
    }

    /// 把模板写进主网格（`y=1`），返回带绝对坐标的实例。
    pub fn stamp(&self, grid: &mut PhysicalGrid, origin: (u32, u32)) -> CellInstance {
        for (dx, dz, block) in &self.blocks {
            grid.set(
                BlockPos::new(origin.0 + dx, 1, origin.1 + dz),
                block.clone(),
            );
        }
        let inputs = self
            .inputs
            .iter()
            .map(|(name, (x, z))| (*name, (origin.0 + x, origin.1 + z)))
            .collect();
        let sensitive = self
            .sensitive_cells()
            .into_iter()
            .filter_map(|(x, z)| {
                let x = origin.0 as i64 + x as i64;
                let z = origin.1 as i64 + z as i64;
                (x >= 0 && z >= 0).then_some((x as u32, z as u32))
            })
            .collect();
        CellInstance {
            name: self.id,
            inputs,
            output: (origin.0 + self.output.0, origin.1 + self.output.1),
            bbox: (
                origin.0,
                origin.1,
                origin.0 + self.width,
                origin.1 + self.depth,
            ),
            sensitive,
        }
    }

    /// 计算模板内「敏感邻格」的相对坐标。
    ///
    /// 判定规则：
    /// * 中继器的**输出面**指向的石头会被强充能；
    /// * 红石块本身就是强充能源；
    /// * 红石火把会点亮相邻红石线（同层四邻与正上方）。
    ///
    /// 这些方块的四邻格（以及火把/石头上方格）如果在本模板里本来是空的，
    /// 就不允许任何网络的红石线落进去。模板自己占用的格（例如火把东侧的输出
    /// 红石线）不算敏感格，否则单元自己都接不上。
    fn sensitive_cells(&self) -> Vec<(i32, i32)> {
        use PhysicalBlock::*;
        let occupied: HashSet<(u32, u32)> = self.blocks.iter().map(|(x, z, _)| (*x, *z)).collect();
        let mut out = Vec::new();
        for (x, z, block) in &self.blocks {
            let source = match block {
                // 中继器只强充能它输出面（`facing` 指向）的方块。
                Stone => [Dir4::North, Dir4::South, Dir4::East, Dir4::West]
                    .into_iter()
                    .any(|dir| {
                        let (dx, dz) = dir.delta();
                        let rx = *x as i64 + dx as i64;
                        let rz = *z as i64 + dz as i64;
                        if rx < 0 || rz < 0 {
                            return false;
                        }
                        let (rx, rz) = (rx as u32, rz as u32);
                        self.blocks.iter().any(|(bx, bz, b)| {
                            *bx == rx
                                && *bz == rz
                                && matches!(b, Repeater { facing, .. } if facing.delta() == (dx, dz))
                        })
                    }),
                RedstoneTorch { .. } | RedstoneWallTorch { .. } | RedstoneBlock => true,
                _ => false,
            };
            if !source {
                continue;
            }
            for (dx, dz) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1)] {
                let nx = *x as i64 + dx;
                let nz = *z as i64 + dz;
                // 相对坐标允许为负：单元顶边的火把/石头，其北邻格在包围盒外，
                // 正好是布线最容易误踩的位置。
                if nx >= 0 && nz >= 0 && occupied.contains(&(nx as u32, nz as u32)) {
                    continue;
                }
                out.push((nx as i32, nz as i32));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// 最小组合电路：`Y = NOT(A AND B)`（NAND）。
///
/// AND 单元的输出经路由器接到 NOT 单元的输入；两个输入和最终输出各加一个
/// 测试夹具（拉杆/灯）。
pub fn nand_demo() -> PhysicalGrid {
    use PhysicalBlock::*;

    let mut grid = PhysicalGrid::new();
    grid.fill_floor(0, 40, 24);

    let and = CellTemplate::and_cell().stamp(&mut grid, (10, 10));
    let not = CellTemplate::not_wall().stamp(&mut grid, (24, 11));

    // 测试夹具：两个输入拉杆、一个输出灯。
    grid.set(BlockPos::new(9, 1, 10), Lever { powered: false });
    grid.set(BlockPos::new(9, 1, 12), Lever { powered: false });
    grid.set(BlockPos::new(29, 1, 11), RedstoneLamp { lit: false });

    // 单元间网络：AND 输出 → NOT 输入。两端都是已存在的红石线端口。
    let mut own = HashSet::new();
    own.insert(and.output);
    own.insert(not.input("a"));
    let mut blocked = HashSet::new();
    blocked.extend(and.blocked_cells());
    blocked.extend(and.sensitive.iter().copied());
    blocked.extend(not.blocked_cells());
    blocked.extend(not.sensitive.iter().copied());

    let owned: HashSet<(u32, u32, u8)> = own.iter().map(|&(x, z)| (x, z, 0)).collect();
    let opts = RouteOptions {
        width: 40,
        depth: 24,
        own: &own,
        owned: &owned,
        blocked: &blocked,
        row_penalty: &[],
        jitter: 0,
        soft: None,
    };
    let path = route_path_with(&grid, &opts, and.output, not.input("a"))
        .expect("NAND inter-cell route must succeed");
    place_route(&mut grid, &path);

    grid.refresh_dust_shapes();
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_are_physically_valid_on_their_own() {
        for template in [
            CellTemplate::not_wall(),
            CellTemplate::and_cell(),
            CellTemplate::nand(),
        ] {
            let mut grid = PhysicalGrid::new();
            grid.fill_floor(0, template.width + 2, template.depth + 2);
            template.stamp(&mut grid, (1, 1));
            grid.refresh_dust_shapes();
            let errors = grid.verify();
            assert!(errors.is_empty(), "template {}: {errors:?}", template.id);
        }
    }

    #[test]
    fn nand_demo_is_physically_valid() {
        let grid = nand_demo();
        let errors = grid.verify();
        assert!(errors.is_empty(), "{errors:?}");
        // 单元间确实有路由生成的红石线。
        assert!(matches!(
            grid.get(BlockPos::new(20, 1, 11)),
            Some(PhysicalBlock::Dust { .. })
        ));
    }

    #[test]
    fn nand_template_has_wide_ports_and_two_torches() {
        let template = CellTemplate::nand();
        assert_eq!(template.width, 6);
        assert_eq!(template.depth, 5);
        assert_eq!(template.inputs, &[("a", (0, 0)), ("b", (0, 4))]);
        assert_eq!(template.output, (5, 2));

        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, template.width + 2, template.depth + 2);
        template.stamp(&mut grid, (1, 1));
        let torches = grid
            .blocks()
            .filter(|(_, b)| matches!(b, PhysicalBlock::RedstoneWallTorch { .. }))
            .count();
        assert_eq!(torches, 2);
    }

    #[test]
    fn nand_sensitive_cells_cover_the_power_sources() {
        let template = CellTemplate::nand();
        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, template.width + 2, template.depth + 2);
        let cell = template.stamp(&mut grid, (10, 10));
        // 石头 a 在 (12,10)，火把 a 在 (13,10)；石头 b 在 (12,14)，火把 b 在 (13,14)。
        for expected in [(12, 9), (13, 9), (12, 15), (13, 15)] {
            assert!(
                cell.sensitive.contains(&expected),
                "missing sensitive cell {expected:?}: {:?}",
                cell.sensitive
            );
        }
        // 模板自己占用的输出红石线不能被封死。
        assert!(!cell.sensitive.contains(&(14, 10)));
        assert!(!cell.sensitive.contains(&(15, 12)));
    }

    #[test]
    fn and_cell_port_coordinates() {
        let template = CellTemplate::and_cell();
        assert_eq!(template.inputs, &[("a", (0, 0)), ("b", (0, 2))]);
        assert_eq!(template.output, (8, 1));
        assert_eq!(template.width, 9);
        assert_eq!(template.depth, 3);
    }
}
