//! 1 位全加器：9 个真实 NAND 单元 + 多网络物理布线（M3-b）。
//!
//! 逻辑：
//!
//! ```text
//! n1 = NAND(a, b)
//! n2 = NAND(a, n1)
//! n3 = NAND(b, n1)
//! s1 = NAND(n2, n3)            // s1 = a XOR b
//! n4 = NAND(s1, cin)
//! n5 = NAND(s1, n4)
//! n6 = NAND(cin, n4)
//! sum  = NAND(n5, n6)          // sum = a XOR b XOR cin
//! cout = NAND(n1, n4)          // cout = a*b + s1*cin
//! ```
//!
//! 每个 NAND 是 `physical::cells::CellTemplate::nand()`，宽 11、深 5。单元按
//! 逻辑层次从左到右摆放，单元之间留出布线通道；输入网络和单元输出网络分别用
//! `route_tree` 布线，长线自动插入中继器。

use std::collections::HashSet;

use super::cells::{CellInstance, CellTemplate};
use super::route::{insert_tree_repeaters, route_tree, RouteOptions};
use super::{BlockPos, PhysicalBlock, PhysicalGrid, Shape};

/// 演示板尺寸。
pub const WIDTH: u32 = 225;
pub const DEPTH: u32 = 85;

/// 一个已放置的 NAND 单元及其绝对端口坐标。
#[derive(Debug, Clone)]
struct Gate {
    cell: CellInstance,
}

impl Gate {
    fn input(&self, name: &str) -> (u32, u32) {
        self.cell.input(name)
    }

    fn output(&self) -> (u32, u32) {
        self.cell.output
    }
}

fn stamp_gate(grid: &mut PhysicalGrid, origin: (u32, u32)) -> Gate {
    Gate {
        cell: CellTemplate::nand().stamp(grid, origin),
    }
}

/// 单元输入端口的接入格：端口正西一格。
///
/// 所有接入格在布线开始前就放好红石线，这样其他网络不能贴着它经过，每个
/// 输入端口都保留至少一个可接入方向。
fn stub(port: (u32, u32)) -> (u32, u32) {
    (port.0 - 1, port.1)
}

fn dust() -> PhysicalBlock {
    PhysicalBlock::Dust {
        east: Shape::None,
        north: Shape::None,
        south: Shape::None,
        west: Shape::None,
    }
}

/// 布一条网络：`source` 是驱动点，`sinks` 是各输入端口。
///
/// 原版（以及 MCHPRS）里红石线只把信号送进它所「正对」的方块：从西边推进
/// 端口的线能给端口东侧的火把支撑石供电，从南/北推进则不行。因此这里不直接
/// 把线接到端口，而是接到端口正西的**接入格**（stub），再由 stub 沿东西轴
/// 推进端口。端口的南北两侧在 `full_adder_demo` 里已被设为不可走，保证端口
/// 只保留西侧一个连接方向。
fn route_net(
    grid: &mut PhysicalGrid,
    blocked: &HashSet<(u32, u32)>,
    source: (u32, u32),
    sinks: &[(u32, u32)],
) {
    let mut own = HashSet::new();
    own.insert(source);
    let mut goals = Vec::with_capacity(sinks.len());
    for &sink in sinks {
        // 端口本身也放进 `own`：它紧邻 stub，若不标为本网络，搜索会被这格
        // 「外来红石线」挡住。端口南北两侧和单元内部都已不可走，所以端口
        // 不会被路径当作转弯通道。
        own.insert(sink);
        let approach = stub(sink);
        own.insert(approach);
        goals.push(approach);
    }
    let owned: HashSet<(u32, u32, u8)> = own.iter().map(|&(x, z)| (x, z, 0)).collect();
    let opts = RouteOptions {
        width: WIDTH,
        depth: DEPTH,
        own: &own,
        owned: &owned,
        blocked,
        row_penalty: &[],
        jitter: 0,
        soft: None,
    };
    let paths = route_tree(grid, &opts, source, &goals)
        .unwrap_or_else(|| panic!("failed to route net from {source:?} to {sinks:?}"));
    insert_tree_repeaters(grid, &paths);
}

/// 生成 1 位全加器。三路输入、两路灯输出都由 harness 驱动。
pub fn full_adder_demo() -> PhysicalGrid {
    use PhysicalBlock::*;

    let mut grid = PhysicalGrid::new();

    let n1 = stamp_gate(&mut grid, (5, 30));
    let n2 = stamp_gate(&mut grid, (45, 12));
    let n3 = stamp_gate(&mut grid, (45, 48));
    let s1 = stamp_gate(&mut grid, (85, 30));
    let n4 = stamp_gate(&mut grid, (125, 30));
    let n5 = stamp_gate(&mut grid, (165, 12));
    let n6 = stamp_gate(&mut grid, (165, 48));
    let sum = stamp_gate(&mut grid, (205, 30));
    let cout = stamp_gate(&mut grid, (85, 70));

    let gates = [&n1, &n2, &n3, &s1, &n4, &n5, &n6, &sum, &cout];
    let mut blocked = HashSet::new();
    for gate in gates {
        blocked.extend(gate.cell.blocked_cells());
        blocked.extend(gate.cell.sensitive.iter().copied());
    }
    // 端口只允许从西侧接入：把端口南北两侧也设为不可走，避免路由把线贴到
    // 端口上，让端口有了南北方向的连接而无法把信号送进东侧的火把。
    for gate in gates {
        for (_, (px, pz)) in &gate.cell.inputs {
            let (px, pz) = (*px, *pz);
            if pz > 0 {
                blocked.insert((px, pz - 1));
            }
            if pz + 1 < DEPTH {
                blocked.insert((px, pz + 1));
            }
        }
    }

    // 所有单元输入端口先放一格接入引线，保证端口走廊不会被别的网络占用。
    for gate in gates {
        for (_, port) in &gate.cell.inputs {
            let s = stub(*port);
            grid.set(BlockPos::new(s.0, 1, s.1), dust());
        }
    }

    // 输入夹具：拉杆紧贴源红石线；源红石线就是三棵输入树的根。
    let a_src = (2, 30);
    let b_src = (2, 48);
    let cin_src = (120, 60);
    grid.set(BlockPos::new(1, 1, 30), Lever { powered: false });
    grid.set(BlockPos::new(1, 1, 48), Lever { powered: false });
    grid.set(BlockPos::new(119, 1, 60), Lever { powered: false });
    for src in [a_src, b_src, cin_src] {
        grid.set(BlockPos::new(src.0, 1, src.1), dust());
    }

    // 输出灯：紧贴单元输出端口（红石线只沿指向驱动机构）。
    let (sx, sz) = sum.output();
    let (cx, cz) = cout.output();
    grid.set(BlockPos::new(sx + 1, 1, sz), RedstoneLamp { lit: false });
    grid.set(BlockPos::new(cx + 1, 1, cz), RedstoneLamp { lit: false });

    // 输入网络。
    route_net(&mut grid, &blocked, a_src, &[n1.input("a"), n2.input("a")]);
    route_net(&mut grid, &blocked, b_src, &[n1.input("b"), n3.input("a")]);
    route_net(
        &mut grid,
        &blocked,
        cin_src,
        &[n4.input("b"), n6.input("a")],
    );

    // 单元之间的网络。先布端口附近的短连接，再布 n1 的大扇出，
    // 避免长线提前占掉 s1 等单元前面的端口走廊。
    route_net(&mut grid, &blocked, n2.output(), &[s1.input("a")]);
    route_net(&mut grid, &blocked, n3.output(), &[s1.input("b")]);
    route_net(
        &mut grid,
        &blocked,
        n1.output(),
        &[n2.input("b"), n3.input("b"), cout.input("a")],
    );
    route_net(
        &mut grid,
        &blocked,
        s1.output(),
        &[n4.input("a"), n5.input("a")],
    );
    route_net(
        &mut grid,
        &blocked,
        n4.output(),
        &[n5.input("b"), n6.input("b"), cout.input("b")],
    );
    route_net(&mut grid, &blocked, n5.output(), &[sum.input("a")]);
    route_net(&mut grid, &blocked, n6.output(), &[sum.input("b")]);

    grid.support_floor();
    grid.refresh_dust_shapes();
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_adder_is_physically_valid() {
        let grid = full_adder_demo();
        let errors = grid.verify();
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn no_bridge_crosses_above_output_lamps() {
        let grid = full_adder_demo();
        for (pos, block) in grid.blocks() {
            if !matches!(block, PhysicalBlock::RedstoneLamp { .. }) {
                continue;
            }
            for y in [pos.y + 1, pos.y + 2] {
                assert!(
                    grid.get(BlockPos::new(pos.x, y, pos.z)).is_none(),
                    "lamp at {pos:?} has a block at y={y} above it (weak power would light it)"
                );
            }
        }
    }

    #[test]
    fn full_adder_uses_nine_nand_cells() {
        let grid = full_adder_demo();
        let torches = grid
            .blocks()
            .filter(|(_, b)| matches!(b, PhysicalBlock::RedstoneWallTorch { .. }))
            .count();
        // 每个 NAND = 两个输入反相器（NOT a OR NOT b），共 2 个墙火把。
        assert_eq!(torches, 9 * 2);
    }
}
