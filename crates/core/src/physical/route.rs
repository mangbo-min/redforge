//! 带两阶桥的物理布线搜索（M3-b）。
//!
//! 搜索空间是 `(x, z, level)`：
//!
//! * `level = 0`：逻辑平面，红石线在 `y=1`，地板在 `y=0`；
//! * `level = 1`：红石线在 `y=2`，支撑石头在 `y=1`；
//! * `level = 2`：红石线在 `y=3`，支撑石头在 `y=2`。
//!
//! 同一层可以水平走；换层只能移动到相邻格并升高/降低一层，几何正好是
//! harness 验证过的阶梯：
//!
//! * 上升：`A(level L) → B(level L+1)`，B 的下方放石头、上方放红石线；
//! * 下降：`X(level L+1) → Y(level L)`，Y 放红石线，连接靠 X 的支撑石头。
//!
//! 跨越其他网络至少要到 `level = 2`，因为 `level = 1` 的支撑石头会和逻辑平面
//! 上相邻的红石线形成 `up` 连接，造成串扰。搜索因此额外禁止支撑石头与**其他
//! 网络**的同层红石线相邻。

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

use super::{BlockPos, PhysicalBlock, PhysicalGrid, Shape};

/// 支持的最高层：`y=3` 的两阶桥。
pub const MAX_LEVEL: u8 = 2;
/// 换层比水平移动贵一点，避免无意义的桥。
const LEVEL_COST: u32 = 2;

/// 路径上的一格红石线。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteNode {
    pub x: u32,
    pub z: u32,
    pub level: u8,
}

impl RouteNode {
    pub const fn new(x: u32, z: u32, level: u8) -> Self {
        Self { x, z, level }
    }

    /// 红石线所在的 `y`。
    pub const fn dust_y(self) -> u32 {
        self.level as u32 + 1
    }

    /// 支撑石头所在的 `y`；`level = 0` 时是地板。
    pub const fn support_y(self) -> u32 {
        self.level as u32
    }
}

/// 搜索边界，以及「属于本网络」和「整列不可走」的格。
#[derive(Debug, Clone, Copy)]
pub struct RouteOptions<'a> {
    pub width: u32,
    pub depth: u32,
    /// 已属于当前网络的水平格（端口、已布好的树）。允许路径接入。
    pub own: &'a HashSet<(u32, u32)>,
    /// 整列不可走（单元占位）。`own` 中的端口在逻辑平面例外。
    pub blocked: &'a HashSet<(u32, u32)>,
}

/// 在空网格上从 `start` 搜到 `goal`，返回含两端点的路径。
pub fn route_path(
    grid: &PhysicalGrid,
    width: u32,
    depth: u32,
    start: (u32, u32),
    goal: (u32, u32),
) -> Option<Vec<RouteNode>> {
    let own = HashSet::new();
    let blocked = HashSet::new();
    route_path_with(
        grid,
        &RouteOptions {
            width,
            depth,
            own: &own,
            blocked: &blocked,
        },
        start,
        goal,
    )
}

/// 连接已有端口/网络的版本：`own` 中的格可以在逻辑平面接入，
/// `blocked` 中的列（单元占位）除 `own` 端口外不能走。
pub fn route_path_with(
    grid: &PhysicalGrid,
    opts: &RouteOptions<'_>,
    start: (u32, u32),
    goal: (u32, u32),
) -> Option<Vec<RouteNode>> {
    let (width, depth) = (opts.width, opts.depth);
    if width == 0 || depth == 0 || start == goal {
        return None;
    }
    let state_count = width as usize * depth as usize * (MAX_LEVEL as usize + 1);
    let index = |x: u32, z: u32, level: u8| -> usize {
        ((z as usize * width as usize) + x as usize) * (MAX_LEVEL as usize + 1) + level as usize
    };

    let start_idx = index(start.0, start.1, 0);
    let goal_idx = index(goal.0, goal.1, 0);
    // 端口本身可能紧贴同一单元内部的红石线（例如 NAND 的合并列），这属于
    // 单元内部网络，不应该在端口检查里被当成「外来线」。真正的外来线由 BFS
    // 的逐步 `is_free` 检查挡住。
    if !is_cell_available(grid, opts, start.0, start.1, 0)
        || !is_cell_available(grid, opts, goal.0, goal.1, 0)
    {
        return None;
    }

    let mut dist = vec![u32::MAX; state_count];
    let mut prev = vec![usize::MAX; state_count];
    let mut heap = BinaryHeap::new();
    dist[start_idx] = 0;
    heap.push(Reverse((manhattan(start, goal), 0u32, start_idx)));

    while let Some(Reverse((_f, g, cur))) = heap.pop() {
        if g > dist[cur] {
            continue;
        }
        if cur == goal_idx {
            return Some(reconstruct(&prev, start_idx, goal_idx, width));
        }
        let (x, z, level) = decode(cur, width);
        for (nx, nz) in neighbors(x, z, width, depth) {
            let mut relax = |next_level: u8, extra: u32| {
                if next_level > MAX_LEVEL {
                    return;
                }
                if !is_free(grid, opts, nx, nz, next_level) {
                    return;
                }
                if plan_used(&prev, start_idx, cur, nx, nz, width) {
                    return;
                }
                let ni = index(nx, nz, next_level);
                let ng = g + extra;
                if ng < dist[ni] {
                    dist[ni] = ng;
                    prev[ni] = cur;
                    let h = manhattan((nx, nz), goal);
                    heap.push(Reverse((ng + h, ng, ni)));
                }
            };
            relax(level, 1);
            if level < MAX_LEVEL {
                relax(level + 1, LEVEL_COST);
            }
            if level > 0 {
                relax(level - 1, LEVEL_COST);
            }
        }
    }
    None
}

/// 把路径物化成真实方块：每格红石线 + `level > 0` 时的支撑石头。
///
/// 调用方负责在需要时补上拉杆、灯等端口方块，最后统一
/// [`PhysicalGrid::refresh_dust_shapes`]。
pub fn place_route(grid: &mut PhysicalGrid, path: &[RouteNode]) {
    for node in path {
        if node.level > 0 {
            let support = BlockPos::new(node.x, node.support_y(), node.z);
            if grid.get(support).is_none() {
                grid.set(support, PhysicalBlock::Stone);
            }
        }
        let dust = BlockPos::new(node.x, node.dust_y(), node.z);
        if grid.get(dust).is_none() {
            grid.set(
                dust,
                PhysicalBlock::Dust {
                    east: Shape::None,
                    north: Shape::None,
                    south: Shape::None,
                    west: Shape::None,
                },
            );
        }
    }
}

/// 从同一个驱动点布到多个汇点，形成一棵真正的树。
///
/// 每条新分支都在前一条分支物化之后再搜索，因此可以沿已有树干走、在任意
/// 树干格分叉，而不会和已有路径在桥层重叠。返回每条分支的路径（方向都是
/// 驱动点 → 汇点），`start` 必须至少在 `opts.own` 里。
///
/// 失败时不修改 `grid`。
pub fn route_tree(
    grid: &mut PhysicalGrid,
    opts: &RouteOptions<'_>,
    start: (u32, u32),
    goals: &[(u32, u32)],
) -> Option<Vec<Vec<RouteNode>>> {
    let mut working = grid.clone();
    let mut net: HashSet<(u32, u32)> = opts.own.clone();
    net.insert(start);
    let mut paths = Vec::with_capacity(goals.len());
    for &goal in goals {
        let sub = RouteOptions {
            width: opts.width,
            depth: opts.depth,
            own: &net,
            blocked: opts.blocked,
        };
        let path = route_path_with(&working, &sub, start, goal)?;
        place_route(&mut working, &path);
        for node in &path {
            net.insert((node.x, node.z));
        }
        paths.push(path);
    }
    *grid = working;
    Some(paths)
}

/// 红石线在信号耗尽前最多连续走多少格。
///
/// 原版红石线最多传 15 格，但端口东侧的火把需要端口本身仍然有电（功率至少
/// 1），所以最后一段必须留出余量。取 10 既保证每个接收端附近都有中继器，
/// 又不会让长线插入过多中继器。
pub const MAX_DUST_RUN: usize = 10;

/// 在一条已经物化的路径上按 `MAX_DUST_RUN` 插入中继器。
///
/// 只在同一层的笔直、前后都有邻居的格上替换，方向由路径顺序决定：路径是
/// 驱动点 → 汇点，因此输入侧是 `path[i - 1]`，`facing` 指向输入侧（与原版
/// 「从输出侧指向输入侧」一致）。已经存在的中继器会计入间距，不会被重复
/// 覆盖。与路径垂直方向相邻的红石线说明这里有分叉，那里不插中继器，否则会
/// 切断侧向分支。返回新插入的中继器数量。
pub fn insert_repeaters(grid: &mut PhysicalGrid, path: &[RouteNode]) -> usize {
    let mut inserted = 0;
    let mut since_last = 0usize;
    for i in 1..path.len() {
        since_last += 1;
        let node = path[i];
        let dust = BlockPos::new(node.x, node.dust_y(), node.z);
        if matches!(grid.get(dust), Some(PhysicalBlock::Repeater { .. })) {
            since_last = 0;
            continue;
        }
        if since_last < MAX_DUST_RUN || i + 1 >= path.len() {
            continue;
        }
        let prev = path[i - 1];
        let next = path[i + 1];
        // 中继器可以放在任意一层：桥层的每格红石线下方都已经有支撑石头。
        // 只要求前后都在同一层，保证这是一段水平直线（楼梯处不插）。
        if prev.level != node.level || next.level != node.level {
            continue;
        }
        let incoming = (node.x as i64 - prev.x as i64, node.z as i64 - prev.z as i64);
        let outgoing = (next.x as i64 - node.x as i64, next.z as i64 - node.z as i64);
        if incoming.0 != outgoing.0
            || incoming.1 != outgoing.1
            || incoming.0.abs() + incoming.1.abs() != 1
        {
            continue;
        }
        if !matches!(grid.get(dust), Some(PhysicalBlock::Dust { .. })) {
            continue;
        }
        if side_branch(grid, node, incoming) {
            continue;
        }
        let facing = direction(-incoming.0 as i32, -incoming.1 as i32);
        grid.set(
            dust,
            PhysicalBlock::Repeater {
                delay: 1,
                facing,
                locked: false,
                powered: false,
            },
        );
        since_last = 0;
        inserted += 1;
    }
    inserted
}

/// 顺序对多条分支插入中继器；树干上的中继器会被后续分支识别并计入间距。
pub fn insert_tree_repeaters(grid: &mut PhysicalGrid, paths: &[Vec<RouteNode>]) -> usize {
    paths.iter().map(|path| insert_repeaters(grid, path)).sum()
}

/// 路径在 `node` 处是否有垂直方向的红石线分支。
fn side_branch(grid: &PhysicalGrid, node: RouteNode, incoming: (i64, i64)) -> bool {
    let perpendicular = (-incoming.1, incoming.0);
    for sign in [-1i64, 1] {
        let nx = node.x as i64 + sign * perpendicular.0;
        let nz = node.z as i64 + sign * perpendicular.1;
        if nx < 0 || nz < 0 {
            continue;
        }
        if matches!(
            grid.get(BlockPos::new(nx as u32, node.dust_y(), nz as u32)),
            Some(PhysicalBlock::Dust { .. })
        ) {
            return true;
        }
    }
    false
}

fn direction(dx: i32, dz: i32) -> super::Dir4 {
    match (dx, dz) {
        (1, 0) => super::Dir4::East,
        (-1, 0) => super::Dir4::West,
        (0, 1) => super::Dir4::South,
        (0, -1) => super::Dir4::North,
        _ => unreachable!("direction must be a unit axis step"),
    }
}

/// 用路由器生成 harness 里 `bridge` 的等价电路。
///
/// 下层是沿 X 的直红石线，上层从 `(8, 2)` 布到 `(8, 16)`，必须跨过下层。
/// 生成后可以交给 MCHPRS 验证，证明路由器产出的不是示意图。
pub fn routed_bridge_demo() -> PhysicalGrid {
    use PhysicalBlock::*;

    let mut grid = PhysicalGrid::new();
    grid.fill_floor(0, 20, 20);

    // 已存在的下层网络 L。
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
    grid.refresh_dust_shapes();

    // 新网络 U：由路由器生成跨越段。
    let path = route_path(&grid, 20, 20, (8, 2), (8, 16)).expect("demo route must succeed");
    place_route(&mut grid, &path);
    grid.set(BlockPos::new(8, 1, 1), Lever { powered: false });
    grid.set(BlockPos::new(8, 1, 17), RedstoneLamp { lit: false });

    grid.refresh_dust_shapes();
    grid
}

/// 一条超过信号射程的直线：路由器布线后插入中继器。
///
/// 拉杆在 `(1,1,4)`，灯在 `(37,1,4)`，中间 35 格红石线，至少需要两个中继器。
pub fn long_line_demo() -> PhysicalGrid {
    use PhysicalBlock::*;

    let mut grid = PhysicalGrid::new();
    grid.fill_floor(0, 40, 8);
    grid.set(BlockPos::new(1, 1, 4), Lever { powered: false });
    grid.set(BlockPos::new(37, 1, 4), RedstoneLamp { lit: false });

    let path = route_path(&grid, 40, 8, (2, 4), (36, 4)).expect("long line route");
    place_route(&mut grid, &path);
    insert_repeaters(&mut grid, &path);

    grid.refresh_dust_shapes();
    grid
}

/// 一个驱动点带两个汇点的扇出树，两个末端各接一盏灯。
///
/// 分支长度控制在 15 格以内，因此这里专门验证多汇点拓扑，不掺入中继器。
pub fn fanout_demo() -> PhysicalGrid {
    use PhysicalBlock::*;

    let mut grid = PhysicalGrid::new();
    grid.fill_floor(0, 30, 18);
    grid.set(BlockPos::new(1, 1, 9), Lever { powered: false });
    grid.set(BlockPos::new(11, 1, 4), RedstoneLamp { lit: false });
    grid.set(BlockPos::new(10, 1, 15), RedstoneLamp { lit: false });

    let own = HashSet::new();
    let blocked = HashSet::new();
    let opts = RouteOptions {
        width: 30,
        depth: 18,
        own: &own,
        blocked: &blocked,
    };
    let paths =
        route_tree(&mut grid, &opts, (2, 9), &[(10, 4), (10, 14)]).expect("fanout tree must route");
    assert_eq!(paths.len(), 2);

    grid.refresh_dust_shapes();
    grid
}

fn decode(state: usize, width: u32) -> (u32, u32, u8) {
    let level = (state % (MAX_LEVEL as usize + 1)) as u8;
    let plan = state / (MAX_LEVEL as usize + 1);
    let x = (plan % width as usize) as u32;
    let z = (plan / width as usize) as u32;
    (x, z, level)
}

fn neighbors(x: u32, z: u32, width: u32, depth: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(4);
    if x + 1 < width {
        out.push((x + 1, z));
    }
    if z + 1 < depth {
        out.push((x, z + 1));
    }
    if x > 0 {
        out.push((x - 1, z));
    }
    if z > 0 {
        out.push((x, z - 1));
    }
    out
}

fn manhattan(a: (u32, u32), b: (u32, u32)) -> u32 {
    a.0.abs_diff(b.0) + a.1.abs_diff(b.1)
}

/// 某层某格能否放红石线（含支撑与串扰检查）。
fn is_free(grid: &PhysicalGrid, opts: &RouteOptions<'_>, x: u32, z: u32, level: u8) -> bool {
    if !is_cell_available(grid, opts, x, z, level) {
        return false;
    }
    let (width, depth) = (opts.width, opts.depth);
    let dust_y = level as u32 + 1;
    // 同层红石线直接相邻即短路；自己网络的格不算。
    for (nx, nz) in neighbors(x, z, width, depth) {
        if opts.own.contains(&(nx, nz)) {
            continue;
        }
        let adjacent = BlockPos::new(nx, dust_y, nz);
        if matches!(grid.get(adjacent), Some(PhysicalBlock::Dust { .. })) {
            return false;
        }
    }
    true
}

/// 不考虑「相邻同层红石线」的可用性检查。
///
/// 端口本身允许紧贴同一单元内部的红石线（例如合并列），所以起终点先用这个
/// 更宽松的版本检查；路径中间的每一步仍然走 [`is_free`]。
fn is_cell_available(
    grid: &PhysicalGrid,
    opts: &RouteOptions<'_>,
    x: u32,
    z: u32,
    level: u8,
) -> bool {
    let (width, depth) = (opts.width, opts.depth);
    if x >= width || z >= depth || level > MAX_LEVEL {
        return false;
    }
    let cell = (x, z);
    let is_own = opts.own.contains(&cell);
    if opts.blocked.contains(&cell) && !(is_own && level == 0) {
        return false;
    }
    let dust_y = level as u32 + 1;
    let support_y = level as u32;
    let dust = BlockPos::new(x, dust_y, z);
    if grid.get(dust).is_some() && !(is_own && level == 0) {
        return false;
    }
    // 地板可以在布线完成后用 `PhysicalGrid::support_floor()` 统一补，
    // 因此搜索阶段不要求 y=0 已有石头；最终 `verify()` 仍会兜底。
    if level > 0 {
        // 桥面不能从红石灯正上方经过：桥的支撑石（y=2）被上层红石线弱充能后
        // 会把正下方的红石灯点亮，造成输出恒为 1。原版实测如此。
        if matches!(
            grid.get(BlockPos::new(x, 1, z)),
            Some(PhysicalBlock::RedstoneLamp { .. })
        ) {
            return false;
        }
        let support = BlockPos::new(x, support_y, z);
        if grid.get(support).is_some() {
            return false;
        }
        // 支撑石头不能与**其他网络**同层红石线相邻，否则会形成 `up` 连接。
        for (nx, nz) in neighbors(x, z, width, depth) {
            if opts.own.contains(&(nx, nz)) {
                continue;
            }
            let adjacent = BlockPos::new(nx, support_y, nz);
            if matches!(grid.get(adjacent), Some(PhysicalBlock::Dust { .. })) {
                return false;
            }
        }
    }
    true
}

/// 路径不允许在同一 `(x, z)` 上出现两次（不同高度也不行），
/// 否则支撑石头与红石线会互相覆盖。
fn plan_used(prev: &[usize], start: usize, mut cur: usize, x: u32, z: u32, width: u32) -> bool {
    loop {
        let (cx, cz, _) = decode(cur, width);
        if cx == x && cz == z {
            return true;
        }
        if cur == start {
            return false;
        }
        let p = prev[cur];
        if p == usize::MAX {
            return false;
        }
        cur = p;
    }
}

fn reconstruct(prev: &[usize], start: usize, goal: usize, width: u32) -> Vec<RouteNode> {
    let mut path = Vec::new();
    let mut cur = goal;
    loop {
        let (x, z, level) = decode(cur, width);
        path.push(RouteNode::new(x, z, level));
        if cur == start {
            break;
        }
        let p = prev[cur];
        if p == usize::MAX {
            break;
        }
        cur = p;
    }
    path.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 已经布好的一条直红石线，沿 X 走在 z=10。
    fn board_with_straight_line() -> PhysicalGrid {
        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, 20, 20);
        grid.set(
            BlockPos::new(1, 1, 10),
            PhysicalBlock::Lever { powered: false },
        );
        for x in 2..=10 {
            grid.set(
                BlockPos::new(x, 1, 10),
                PhysicalBlock::Dust {
                    east: Shape::None,
                    north: Shape::None,
                    south: Shape::None,
                    west: Shape::None,
                },
            );
        }
        grid.set(
            BlockPos::new(11, 1, 10),
            PhysicalBlock::RedstoneLamp { lit: false },
        );
        grid.refresh_dust_shapes();
        grid
    }

    #[test]
    fn crosses_an_existing_line_at_level_two() {
        let grid = board_with_straight_line();
        let path = route_path(&grid, 20, 20, (8, 2), (8, 16)).expect("route");
        assert!(path.iter().any(|n| n.level == 2), "must climb to cross");
        assert_eq!(path.first(), Some(&RouteNode::new(8, 2, 0)));
        assert_eq!(path.last(), Some(&RouteNode::new(8, 16, 0)));
        // 跨越点在 z=10，必须在 y=3。
        let cross = path.iter().find(|n| n.z == 10).expect("crossing node");
        assert_eq!(cross.level, 2);

        let mut grid = grid;
        place_route(&mut grid, &path);
        grid.set(
            BlockPos::new(8, 1, 1),
            PhysicalBlock::Lever { powered: false },
        );
        grid.set(
            BlockPos::new(8, 1, 17),
            PhysicalBlock::RedstoneLamp { lit: false },
        );
        grid.refresh_dust_shapes();
        assert_eq!(grid.verify(), Vec::new());
    }

    #[test]
    fn existing_line_gets_no_up_connection_to_the_bridge() {
        let mut grid = board_with_straight_line();
        let path = route_path(&grid, 20, 20, (8, 2), (8, 16)).expect("route");
        place_route(&mut grid, &path);
        grid.set(
            BlockPos::new(8, 1, 1),
            PhysicalBlock::Lever { powered: false },
        );
        grid.set(
            BlockPos::new(8, 1, 17),
            PhysicalBlock::RedstoneLamp { lit: false },
        );
        grid.refresh_dust_shapes();

        // z=10 那一格正上方是 y=2 的支撑石头（桥的支撑），不是 y=1 的阶梯，
        // 所以沿 X 的线只能有 east/west 的 side。
        match grid.get(BlockPos::new(8, 1, 10)) {
            Some(PhysicalBlock::Dust {
                east,
                north,
                south,
                west,
            }) => {
                assert_eq!(
                    (*east, *north, *south, *west),
                    (Shape::Side, Shape::None, Shape::None, Shape::Side)
                );
            }
            other => panic!("expected dust at the crossing, got {other:?}"),
        }
    }

    #[test]
    fn routed_bridge_demo_is_valid() {
        let grid = routed_bridge_demo();
        assert_eq!(grid.verify(), Vec::new());
        // 跨越点上方是桥的支撑石头，说明确实走到了 y=3。
        assert!(matches!(
            grid.get(BlockPos::new(8, 2, 10)),
            Some(PhysicalBlock::Stone)
        ));
    }

    #[test]
    fn long_line_gets_repeaters_and_verifies() {
        let grid = long_line_demo();
        assert_eq!(grid.verify(), Vec::new());
        let repeaters = grid
            .blocks()
            .filter(|(_, b)| matches!(b, PhysicalBlock::Repeater { .. }))
            .count();
        assert!(
            repeaters >= 2,
            "expected at least two repeaters, got {repeaters}"
        );
        // 每个中继器都朝向输入侧（路径由西向东，facing=west）。
        for (pos, block) in grid.blocks() {
            if let PhysicalBlock::Repeater { facing, .. } = block {
                assert_eq!(*facing, super::super::Dir4::West, "at {pos:?}");
            }
        }
    }

    #[test]
    fn fanout_tree_is_valid_and_shares_a_trunk() {
        let grid = fanout_demo();
        assert_eq!(grid.verify(), Vec::new());
        // 两条分支在源附近共用一个格，形成 T 形口。
        let trunk = BlockPos::new(4, 1, 9);
        assert!(matches!(grid.get(trunk), Some(PhysicalBlock::Dust { .. })));
    }

    #[test]
    fn route_avoids_unrelated_obstacles() {
        let mut grid = board_with_straight_line();
        // 在 x=6..10、z=6 放一堵三层高的墙，把所有换层都挡住，迫使路线绕行。
        for x in 6..=10 {
            for y in 1..=3 {
                grid.set(BlockPos::new(x, y, 6), PhysicalBlock::Stone);
            }
        }
        let path = route_path(&grid, 20, 20, (8, 2), (8, 16)).expect("route");
        assert!(
            path.iter().all(|n| !(n.z == 6 && (6..=10).contains(&n.x))),
            "should not step on the wall cells"
        );
        assert!(
            path.iter().any(|n| n.x != 8),
            "should detour around the wall"
        );
    }
}
