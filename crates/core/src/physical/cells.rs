//! 真实标准单元模板与最小电路组合。
//!
//! 模板直接使用 harness 验证过的结构：
//!
//! * `not_wall`：同层墙火把非门，输入/输出都在逻辑平面；
//! * `and_cell`：同层 AND，内部有反相器、合并线、中继器和末级反相器。
//!
//! 每个模板只描述单元本体，不含拉杆/灯等测试夹具。端口是逻辑平面上已经存在的
//! 红石线格，路由器可以把自己的网络接到端口上。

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

    /// 同层墙火把非门。输入 `a`，输出 `y = NOT a`。
    pub fn not_wall() -> Self {
        use PhysicalBlock::*;
        Self {
            id: "not",
            width: 4,
            depth: 1,
            inputs: &[("a", (0, 0))],
            output: (3, 0),
            blocks: vec![
                (0, 0, Self::dust()),
                (1, 0, Stone),
                (
                    2,
                    0,
                    RedstoneWallTorch {
                        facing: Dir4::East,
                        lit: true,
                    },
                ),
                (3, 0, Self::dust()),
            ],
        }
    }

    /// 同层 2 输入 AND。端口 `a`、`b`，输出 `y = a AND b`。
    pub fn and_cell() -> Self {
        use PhysicalBlock::*;
        let torch = RedstoneWallTorch {
            facing: Dir4::East,
            lit: true,
        };
        Self {
            id: "and2",
            width: 8,
            depth: 3,
            inputs: &[("a", (0, 0)), ("b", (0, 2))],
            output: (7, 1),
            blocks: vec![
                // 两条输入支路：dust → 石头 → 墙火把（反相）。
                (0, 0, Self::dust()),
                (1, 0, Stone),
                (2, 0, torch.clone()),
                (0, 2, Self::dust()),
                (1, 2, Stone),
                (2, 2, torch.clone()),
                // 反相后的两路在 x=3 合并。
                (3, 0, Self::dust()),
                (3, 1, Self::dust()),
                (3, 2, Self::dust()),
                // 合并信号经中继器整形，再进末级反相器。
                (
                    4,
                    1,
                    Repeater {
                        delay: 1,
                        // MC 语义：从输出侧指向输入侧。输入在西、输出在东 → west。
                        facing: Dir4::West,
                        locked: false,
                        powered: false,
                    },
                ),
                (5, 1, Stone),
                (6, 1, torch.clone()),
                (7, 1, Self::dust()),
            ],
        }
    }

    /// 同层 2 输入 NAND：AND 单元输出直接并入墙火把非门。
    ///
    /// 端口 `a`、`b` 在左侧，输出 `y = NOT(a AND b)` 在右侧，宽度 11。
    /// 两个输入相隔 4 格（而不是 `and_cell` 的 2 格），给两条独立的输入
    /// 网络留出布线通道，避免端口前的导线互相挤占。
    pub fn nand() -> Self {
        use PhysicalBlock::*;
        let torch = RedstoneWallTorch {
            facing: Dir4::East,
            lit: true,
        };
        Self {
            id: "nand2",
            width: 11,
            depth: 5,
            inputs: &[("a", (0, 0)), ("b", (0, 4))],
            output: (10, 2),
            blocks: vec![
                // 两个输入各自反相。
                (0, 0, Self::dust()),
                (1, 0, Stone),
                (2, 0, torch.clone()),
                (0, 4, Self::dust()),
                (1, 4, Stone),
                (2, 4, torch.clone()),
                // 反相信号沿 x=3 合并（OR）。
                (3, 0, Self::dust()),
                (3, 1, Self::dust()),
                (3, 2, Self::dust()),
                (3, 3, Self::dust()),
                (3, 4, Self::dust()),
                // 合并后整形，再反相得到 AND 输出。
                (
                    4,
                    2,
                    Repeater {
                        delay: 1,
                        facing: Dir4::West,
                        locked: false,
                        powered: false,
                    },
                ),
                (5, 2, Stone),
                (6, 2, torch.clone()),
                (7, 2, Self::dust()),
                // 再一级墙火把非门，得到 NAND。
                (8, 2, Stone),
                (9, 2, torch),
                (10, 2, Self::dust()),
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
        }
    }
}

/// 最小组合电路：`Y = NOT(A AND B)`（NAND）。
///
/// AND 单元的输出经路由器接到 NOT 单元的输入；两个输入和最终输出各加一个
/// 测试夹具（拉杆/灯）。这也是路由器第一次连接真实单元端口。
pub fn nand_demo() -> PhysicalGrid {
    use PhysicalBlock::*;

    let mut grid = PhysicalGrid::new();
    grid.fill_floor(0, 32, 20);

    let and = CellTemplate::and_cell().stamp(&mut grid, (10, 10));
    let not = CellTemplate::not_wall().stamp(&mut grid, (24, 10));

    // 测试夹具：两个输入拉杆、一个输出灯。
    grid.set(BlockPos::new(9, 1, 10), Lever { powered: false });
    grid.set(BlockPos::new(9, 1, 12), Lever { powered: false });
    grid.set(BlockPos::new(28, 1, 10), RedstoneLamp { lit: false });

    // 单元间网络：AND 输出 → NOT 输入。两端都是已存在的红石线端口。
    let mut own = HashSet::new();
    own.insert(and.output);
    own.insert(not.input("a"));
    let mut blocked = HashSet::new();
    blocked.extend(and.blocked_cells());
    blocked.extend(not.blocked_cells());

    let opts = RouteOptions {
        width: 32,
        depth: 20,
        own: &own,
        blocked: &blocked,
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
        for template in [CellTemplate::not_wall(), CellTemplate::and_cell()] {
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
            grid.get(BlockPos::new(23, 1, 10)),
            Some(PhysicalBlock::Dust { .. })
        ));
    }

    #[test]
    fn nand_template_is_valid_and_has_wide_ports() {
        let template = CellTemplate::nand();
        assert_eq!(template.width, 11);
        assert_eq!(template.depth, 5);
        assert_eq!(template.inputs, &[("a", (0, 0)), ("b", (0, 4))]);
        assert_eq!(template.output, (10, 2));

        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, template.width + 2, template.depth + 2);
        template.stamp(&mut grid, (1, 1));
        grid.refresh_dust_shapes();
        let errors = grid.verify();
        assert!(errors.is_empty(), "nand template: {errors:?}");
    }

    #[test]
    fn and_cell_port_coordinates() {
        let template = CellTemplate::and_cell();
        assert_eq!(template.inputs, &[("a", (0, 0)), ("b", (0, 2))]);
        assert_eq!(template.output, (7, 1));
        assert_eq!(template.width, 8);
        assert_eq!(template.depth, 3);
    }
}
