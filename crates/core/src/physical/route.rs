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
    /// 已承载本网络红石线的具体层格 `(x, z, level)`。
    ///
    /// `own` 不带高度：一条网络先用高架桥跨过别的网络时，桥下方的 `(x, z)`
    /// 也会进入 `own`，但那一格底下的红石线是别的网络的。若只按 `own` 判断
    /// 可复用，后续分支就会在逻辑平面直接踩到别人的线上，造成短路。因此复用
    /// 必须单独看「这一层确实属于本网络」的格。
    pub owned: &'a HashSet<(u32, u32, u8)>,
    /// 整列不可走（单元占位）。`own` 中的端口在逻辑平面例外。
    pub blocked: &'a HashSet<(u32, u32)>,
    /// 额外步进代价：`(z0, z1, cost)`，闭区间。用于把长线推离单元附近。
    pub row_penalty: &'a [(u32, u32, u32)],
    /// 路径扰动种子。非零时给每个格子加一点确定性小代价，让同一条网络在
    /// 不同尝试里选不同的等长路径，避免每次都被同一条“最贴边”的线堵死。
    pub jitter: u32,
}

impl RouteOptions<'_> {
    fn step_penalty(&self, x: u32, z: u32) -> u32 {
        let base: u32 = self
            .row_penalty
            .iter()
            .filter(|(lo, hi, _)| (*lo..=*hi).contains(&z))
            .map(|(_, _, cost)| *cost)
            .sum();
        if self.jitter == 0 {
            return base;
        }
        base + path_jitter(x, z, self.jitter)
    }
}

/// 便宜的确定性扰动，只影响等长路径的选择。
fn path_jitter(x: u32, z: u32, seed: u32) -> u32 {
    let mut h = x
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(z.wrapping_mul(0x85EB_CA77))
        .wrapping_add(seed.wrapping_mul(0xC2B2_AE3D));
    h ^= h >> 15;
    h = h.wrapping_mul(0x2545_F491);
    h ^= h >> 13;
    h & 3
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
    let owned = HashSet::new();
    let blocked = HashSet::new();
    route_path_with(
        grid,
        &RouteOptions {
            width,
            depth,
            own: &own,
            owned: &owned,
            blocked: &blocked,
            row_penalty: &[],
            jitter: 0,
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
    // 失败时 A* 会把整个状态空间翻一遍；大板上再乘上多轮重试会变成分钟级。
    // 给单条路由一个与状态数成比例的预算，超过就当作不可达，让外层换布局配置。
    let max_expansions = state_count.saturating_mul(4).max(200_000);
    let mut expansions = 0usize;

    while let Some(Reverse((_f, g, cur))) = heap.pop() {
        expansions += 1;
        if expansions > max_expansions {
            return None;
        }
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
                if next_level != level && !level_step_ok(grid, (x, z, level), (nx, nz, next_level))
                {
                    return;
                }
                if !is_free(grid, opts, nx, nz, next_level) {
                    return;
                }
                if plan_used(&prev, start_idx, cur, nx, nz, width) {
                    return;
                }
                let ni = index(nx, nz, next_level);
                let ng = g + extra + opts.step_penalty(nx, nz);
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
    route_tree_checked(grid, opts, start, goals).ok()
}

/// [`route_tree`] 的可诊断版本：失败时返回第一个布不通的汇点。
pub fn route_tree_checked(
    grid: &mut PhysicalGrid,
    opts: &RouteOptions<'_>,
    start: (u32, u32),
    goals: &[(u32, u32)],
) -> Result<Vec<Vec<RouteNode>>, (u32, u32)> {
    let mut working = grid.clone();
    let mut net: HashSet<(u32, u32)> = opts.own.clone();
    net.insert(start);
    let mut owned: HashSet<(u32, u32, u8)> = opts.owned.clone();
    owned.insert((start.0, start.1, 0));
    let mut paths = Vec::with_capacity(goals.len());
    for &goal in goals {
        let sub = RouteOptions {
            width: opts.width,
            depth: opts.depth,
            own: &net,
            owned: &owned,
            blocked: opts.blocked,
            row_penalty: opts.row_penalty,
            jitter: opts.jitter,
        };
        let path = route_path_with(&working, &sub, start, goal).ok_or(goal)?;
        place_route(&mut working, &path);
        for node in &path {
            net.insert((node.x, node.z));
            owned.insert((node.x, node.z, node.level));
        }
        paths.push(path);
    }
    *grid = working;
    Ok(paths)
}

/// 在一条已经物化的路径上插入中继器，保证信号不会在途中衰减到 0。
///
/// 路径起点假定是满功率 15（拉杆，或 [`build`](super::build) 在单元输出上
/// 预置的中继器）。每走一格衰减 1，中继器把下一格重新拉回 15。扫描以「满
/// 功率格」为基准，超过预算就回退到最近一个可以放中继器的直线格补上——
/// 即使路线连续拐弯，也不会因为「拐角不能放中继器」而错过补给点。汇点前
/// 至少保留 2 点功率：汇点格还要再驱动单元输入端口那一格红石线。
///
/// 返回新插入的中继器数量。
pub fn insert_repeaters(grid: &mut PhysicalGrid, path: &[RouteNode]) -> usize {
    /// 从满功率格到下一个中继器/汇点的最远距离。15 点功率足够走 14 格，
    /// 但给拐角和汇点端口留出余量。
    const MAX_DUST_RUN: u32 = 10;
    let mut inserted = 0;
    if path.len() < 3 {
        return 0;
    }
    // `full` 是最近一个满功率红石线格的路径下标：起点，或某个中继器的
    // 输出侧。`cursor` 是当前检查到的格。
    let mut full = 0usize;
    let mut cursor = 1usize;
    while cursor < path.len() {
        let dust = BlockPos::new(path[cursor].x, path[cursor].dust_y(), path[cursor].z);
        if matches!(grid.get(dust), Some(PhysicalBlock::Repeater { .. })) {
            // 已有中继器（同网络的其他分支先放过）：它把信号补满。
            full = cursor + 1;
            cursor += 1;
            continue;
        }
        if cursor.saturating_sub(full) as u32 <= MAX_DUST_RUN {
            cursor += 1;
            continue;
        }
        // 功率快用完了：在 `(full, cursor]` 内回退寻找最近的可插入点。
        // 汇点格（最后一个）不能替换成中继器，否则就接不到灯/端口了。
        let hi = cursor.min(path.len() - 2);
        let mut chosen = None;
        if hi > full {
            for j in (full + 1..=hi).rev() {
                if can_insert_repeater(grid, path, j) {
                    chosen = Some(j);
                    break;
                }
            }
        }
        let Some(j) = chosen else {
            // 这一段没有直线格（极端阶梯路线）。继续向前找第一个可用格，
            // 尽力保住信号；最终仍由 harness 裁决。
            let mut j = hi + 1;
            while j < path.len() - 1 && !can_insert_repeater(grid, path, j) {
                j += 1;
            }
            if j >= path.len() - 1 {
                break;
            }
            place_repeater(grid, path, j);
            inserted += 1;
            full = j + 1;
            cursor += 1;
            continue;
        };
        place_repeater(grid, path, j);
        inserted += 1;
        full = j + 1;
        // 回退插入后，`cursor` 处的功率由新中继器重新计算，下一轮再判断。
    }
    inserted
}

/// `path[i]` 是否适合放中继器：必须是直线、同一层、当前还是红石线，
/// 且没有垂直方向的分支（否则中继器会切断侧向支路）。
fn can_insert_repeater(grid: &PhysicalGrid, path: &[RouteNode], i: usize) -> bool {
    if i == 0 || i + 1 >= path.len() {
        return false;
    }
    let node = path[i];
    let prev = path[i - 1];
    let next = path[i + 1];
    if prev.level != node.level || next.level != node.level {
        return false;
    }
    let incoming = (node.x as i64 - prev.x as i64, node.z as i64 - prev.z as i64);
    let outgoing = (next.x as i64 - node.x as i64, next.z as i64 - node.z as i64);
    if incoming.0 != outgoing.0
        || incoming.1 != outgoing.1
        || incoming.0.abs() + incoming.1.abs() != 1
    {
        return false;
    }
    let dust = BlockPos::new(node.x, node.dust_y(), node.z);
    if !matches!(grid.get(dust), Some(PhysicalBlock::Dust { .. })) {
        return false;
    }
    // 中继器不能被隔壁的中继器锁定：原版会冻结它的输出，整条网络就停在
    // 上一拍的电平上。七段译码器板就是被这个坑到 10/16 的。
    let facing = direction(-incoming.0 as i32, -incoming.1 as i32);
    if grid.repeater_lock_conflict(dust, facing) {
        return false;
    }
    !side_branch(grid, node, incoming)
}

fn place_repeater(grid: &mut PhysicalGrid, path: &[RouteNode], i: usize) {
    let node = path[i];
    let prev = path[i - 1];
    let incoming = (node.x as i64 - prev.x as i64, node.z as i64 - prev.z as i64);
    let facing = direction(-incoming.0 as i32, -incoming.1 as i32);
    grid.set(
        BlockPos::new(node.x, node.dust_y(), node.z),
        PhysicalBlock::Repeater {
            delay: 1,
            facing,
            locked: false,
            powered: false,
        },
    );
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
    let owned = HashSet::new();
    let blocked = HashSet::new();
    let opts = RouteOptions {
        width: 30,
        depth: 18,
        own: &own,
        owned: &owned,
        blocked: &blocked,
        row_penalty: &[],
        jitter: 0,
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

/// 换层（相邻层）时的阶梯连通性检查。
///
/// 原版里上下相邻的红石线通过「低处线 + 高处线的支撑石」斜向连接，并且要求
/// **低处线的正上方是空气**。如果低处线头顶压着实心方块，斜向连接不成立。
///
/// 路由器原先只检查了高处线的支撑石，没检查低处线头顶。多目标树在共享干线上
/// 分叉时，可能先为一条支路放支撑石、再从同一格下降到另一条支路，形成看起来
/// 连通、实际断路的「V」形（M4 的 `register1` 就是这样丢掉复位信号的）。
fn level_step_ok(grid: &PhysicalGrid, from: (u32, u32, u8), to: (u32, u32, u8)) -> bool {
    let lower = if to.2 == from.2 + 1 {
        from
    } else if from.2 == to.2 + 1 {
        to
    } else {
        return false;
    };
    // 低处线的红石线在 `level + 1`，正上方是 `level + 2`。
    let above = BlockPos::new(lower.0, lower.2 as u32 + 2, lower.1);
    !matches!(
        grid.get(above),
        Some(PhysicalBlock::Stone) | Some(PhysicalBlock::RedstoneLamp { .. })
    )
}

/// 在 `(x, z)` 放 `level` 层的支撑石，会不会把正下方红石线的斜向上台阶盖断。
///
/// 原版里下层红石线要斜向上连到高一层的线，要求下层线**头顶是空气**。高架线
/// 的支撑石正好落在下层线头顶时，这条台阶就断了。长网络先布的一条支路可能
/// 已经用台阶下到逻辑平面，随后同一网络的高架支路把支撑石压在上面，看上去
/// 布通、实际丢信号（add3 的 `Gate(4)` 就是这样丢掉一个汇点）。
fn support_severs_step(grid: &PhysicalGrid, x: u32, z: u32, level: u8) -> bool {
    if level < 2 {
        return false;
    }
    let support_y = level as u32;
    let covered = BlockPos::new(x, support_y - 1, z);
    if !matches!(grid.get(covered), Some(PhysicalBlock::Dust { .. })) {
        return false;
    }
    let [width, _, depth] = grid.size();
    neighbors(x, z, width, depth).into_iter().any(|(nx, nz)| {
        matches!(
            grid.get(BlockPos::new(nx, support_y, nz)),
            Some(PhysicalBlock::Dust { .. })
        )
    })
}

/// 某层某格能否放红石线（含支撑与串扰检查）。
fn is_free(grid: &PhysicalGrid, opts: &RouteOptions<'_>, x: u32, z: u32, level: u8) -> bool {
    if !is_cell_available(grid, opts, x, z, level) {
        return false;
    }
    let (width, depth) = (opts.width, opts.depth);
    let dust_y = level as u32 + 1;
    // 同层红石线直接相邻即短路；自己网络**这一层**的格不算。
    //
    // 注意这里必须用带高度的 `owned` 而不是二维的 `own`：`own` 里可能只有
    // 同一 `(x, z)` 列上另一层属于本网络的格（例如汇点端口在 level 0），
    // 而相邻列在更高层可能压着别的网络。按二维 `own` 跳过会把这种高架线
    // 当成自家线，造成上下层串扰。
    for (nx, nz) in neighbors(x, z, width, depth) {
        let adjacent = BlockPos::new(nx, dust_y, nz);
        if matches!(grid.get(adjacent), Some(PhysicalBlock::Dust { .. }))
            && !opts.owned.contains(&(nx, nz, level))
        {
            return false;
        }
        // 相邻格有一层高的红石线（桥面）时，本格红石线会通过它下方的支撑
        // 石头形成「向上」连接，等于把两条网络短路。只有该桥面确实属于
        // 本网络的 `level + 1` 层时才允许。
        if dust_y < 3
            && matches!(
                grid.get(BlockPos::new(nx, dust_y + 1, nz)),
                Some(PhysicalBlock::Dust { .. })
            )
            && !opts.owned.contains(&(nx, nz, level + 1))
        {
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
    // 只允许复用「这一层确实属于本网络」的红石线；高架桥跨过的列在别的层，
    // 不能被当成逻辑平面的自家线。复用自家桥段时，支撑石头本来就在，跳过下面
    // 的「支撑必须为空」检查，否则第二条分支无法汇入同一条桥。
    let reusable = match grid.get(dust) {
        Some(block) => {
            matches!(block, PhysicalBlock::Dust { .. }) && opts.owned.contains(&(x, z, level))
        }
        None => false,
    };
    if grid.get(dust).is_some() && !reusable {
        return false;
    }
    // 地板可以在布线完成后用 `PhysicalGrid::support_floor()` 统一补，
    // 因此搜索阶段不要求 y=0 已有石头；最终 `verify()` 仍会兜底。
    if level > 0 && !reusable {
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
        // 支撑石不能盖住正下方红石线的斜向上台阶，否则会把这个台阶悄悄断开。
        if support_severs_step(grid, x, z, level) {
            return false;
        }
        // 支撑石头不能与**其他网络**同层红石线相邻，否则会形成 `up` 连接。
        // 同样按层判断归属：`support_y = level` 处的红石线属于 `level - 1` 层。
        for (nx, nz) in neighbors(x, z, width, depth) {
            let adjacent = BlockPos::new(nx, support_y, nz);
            if matches!(grid.get(adjacent), Some(PhysicalBlock::Dust { .. }))
                && !opts.owned.contains(&(nx, nz, level - 1))
            {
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
    fn level_change_needs_clear_headroom_over_the_lower_wire() {
        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, 12, 12);
        // 低处线 (5, 4) 头顶 (5, 2, 4) 有石头：模拟另一条支路的支撑石。
        grid.set(BlockPos::new(5, 2, 4), PhysicalBlock::Stone);
        assert!(!level_step_ok(&grid, (5, 4, 0), (6, 4, 1)));
        assert!(!level_step_ok(&grid, (6, 4, 1), (5, 4, 0)));

        // 头顶是空气时，同一对阶梯合法。
        let mut empty = PhysicalGrid::new();
        empty.fill_floor(0, 12, 12);
        assert!(level_step_ok(&empty, (5, 4, 0), (6, 4, 1)));
        assert!(level_step_ok(&empty, (6, 4, 1), (5, 4, 0)));
    }

    #[test]
    fn opening_a_step_above_a_wire_is_rejected() {
        let mut grid = PhysicalGrid::new();
        grid.fill_floor(0, 12, 12);
        // 低处线 (5,1,5) 已经用「支撑石 + 高一层线」连到 (6,2,5)。
        grid.set(
            BlockPos::new(5, 1, 5),
            PhysicalBlock::Dust {
                east: Shape::None,
                north: Shape::None,
                south: Shape::None,
                west: Shape::None,
            },
        );
        grid.set(BlockPos::new(6, 1, 5), PhysicalBlock::Stone);
        grid.set(
            BlockPos::new(6, 2, 5),
            PhysicalBlock::Dust {
                east: Shape::None,
                north: Shape::None,
                south: Shape::None,
                west: Shape::None,
            },
        );
        // 在低处线正上方放二层支撑石会盖住它，台阶立刻断开。
        assert!(support_severs_step(&grid, 5, 5, 2));
        // 邻列没有台阶，盖住水平线本身不影响连通。
        assert!(!support_severs_step(&grid, 5, 6, 2));
        // 一层支撑石不会盖住任何线（正下方是地面）。
        assert!(!support_severs_step(&grid, 5, 5, 1));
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
