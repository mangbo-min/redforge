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
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fmt;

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

/// 按 `(x, z, level)` 取路由状态下标（与 A* 内部状态编号一致）。
pub fn route_state_index(width: u32, x: u32, z: u32, level: u8) -> usize {
    ((z as usize * width as usize) + x as usize) * (MAX_LEVEL as usize + 1) + level as usize
}

/// 把路由状态下标还原成 `(x, z, level)`。
pub fn route_state_decode(width: u32, state: usize) -> (u32, u32, u8) {
    decode(state, width)
}

/// 协商式布线（PathFinder）的软冲突代价。
///
/// `usage` 是其他网络在每个 `(x, z, level)` 上的占用计数（含各网络终点），
/// `history` 是全局历史拥塞代价。协商模式下别的网络的线不再是硬墙，而是按
/// 冲突格数收费；多轮迭代提高 `present_weight` 并累积 `history`，直到冲突归零。
pub struct SoftCosts<'a> {
    pub width: u32,
    pub depth: u32,
    pub usage: &'a [u16],
    pub history: &'a [u32],
    pub present_weight: u32,
}

impl fmt::Debug for SoftCosts<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SoftCosts")
            .field("width", &self.width)
            .field("depth", &self.depth)
            .field("present_weight", &self.present_weight)
            .finish_non_exhaustive()
    }
}

impl SoftCosts<'_> {
    fn usage(&self, x: u32, z: u32, level: u8) -> u32 {
        self.usage[route_state_index(self.width, x, z, level)] as u32
    }

    fn history(&self, x: u32, z: u32, level: u8) -> u32 {
        self.history[route_state_index(self.width, x, z, level)]
    }

    /// 其他网络是否占用了某个具体层格。
    pub fn occupied(&self, x: u32, z: u32, level: u8) -> bool {
        self.usage(x, z, level) > 0
    }

    /// 候选格 `(x, z, level)` 与“其他网络”冲突的即时/历史代价。
    pub fn penalty(&self, x: u32, z: u32, level: u8) -> u32 {
        let mut score = 0u32;
        let mut other_hist = 0u32;
        let mut add = |nx: u32, nz: u32, nl: u8, weight: u32| {
            let u = self.usage(nx, nz, nl);
            if u > 0 {
                score += u * weight;
                other_hist = other_hist.saturating_add(self.history(nx, nz, nl));
            }
        };
        // 同格同层直接重叠；同格相邻层会撞支撑石/红石线。
        add(x, z, level, 4);
        if level > 0 {
            add(x, z, level - 1, 4);
        }
        if level < MAX_LEVEL {
            add(x, z, level + 1, 4);
        }
        for (dx, dz) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
            let nx = x as i64 + dx as i64;
            let nz = z as i64 + dz as i64;
            if nx < 0 || nz < 0 || nx >= self.width as i64 || nz >= self.depth as i64 {
                continue;
            }
            let (nx, nz) = (nx as u32, nz as u32);
            // 同层相邻短路；邻格高一层会通过支撑石向上串扰；本层支撑石
            // 不能贴着邻格低一层的红石线。
            add(nx, nz, level, 3);
            if level < MAX_LEVEL {
                add(nx, nz, level + 1, 3);
            }
            if level > 0 {
                add(nx, nz, level - 1, 3);
            }
        }
        // 二层桥的支撑石会盖断下方红石线的斜向上台阶：只有当下面那条线
        // 真的在相邻格有换层（level 1）时才冲突。
        if level == MAX_LEVEL && self.usage(x, z, 0) > 0 {
            for (dx, dz) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
                let nx = x as i64 + dx as i64;
                let nz = z as i64 + dz as i64;
                if nx < 0 || nz < 0 || nx >= self.width as i64 || nz >= self.depth as i64 {
                    continue;
                }
                let (nx, nz) = (nx as u32, nz as u32);
                if self.usage(nx, nz, 1) > 0 {
                    score += 4;
                    other_hist = other_hist.saturating_add(self.history(x, z, 0));
                    other_hist = other_hist.saturating_add(self.history(nx, nz, 1));
                    break;
                }
            }
        }
        let own_hist = self.history(x, z, level);
        self.present_weight
            .saturating_mul(score)
            .saturating_add(own_hist)
            .saturating_add(other_hist)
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
    /// 协商式布线的软冲突代价；`None` 时保持原来的独占式硬约束行为。
    pub soft: Option<&'a SoftCosts<'a>>,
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
            soft: None,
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
    let index = |x: u32, z: u32, level: u8| -> usize { route_state_index(width, x, z, level) };

    let start_idx = index(start.0, start.1, 0);
    let goal_idx = index(goal.0, goal.1, 0);
    // 端口本身可能紧贴同一单元内部的红石线（例如 NAND 的合并列），这属于
    // 单元内部网络，不应该在端口检查里被当成「外来线」。真正的外来线由 BFS
    // 的逐步 `is_free` 检查挡住。
    let empty_overlay: HashMap<BlockPos, PhysicalBlock> = HashMap::new();
    let view = GridView {
        grid,
        overlay: &empty_overlay,
    };
    if !is_cell_available(&view, opts, start.0, start.1, 0)
        || !is_cell_available(&view, opts, goal.0, goal.1, 0)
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
        if g > dist[cur] {
            continue;
        }
        expansions += 1;
        if expansions > max_expansions {
            return None;
        }
        if cur == goal_idx {
            return Some(reconstruct(&prev, start_idx, goal_idx, width));
        }
        let (x, z, level) = decode(cur, width);
        let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
        for &(nx, nz) in &nbrs[..ncount] {
            let mut relax = |next_level: u8, extra: u32| {
                if next_level > MAX_LEVEL {
                    return;
                }
                if next_level != level && !level_step_ok(&view, (x, z, level), (nx, nz, next_level))
                {
                    return;
                }
                if !is_free(&view, opts, nx, nz, next_level) {
                    return;
                }
                if plan_used(&prev, start_idx, cur, nx, nz, width) {
                    return;
                }
                let ni = index(nx, nz, next_level);
                let mut soft_cost = 0u32;
                if let Some(soft) = opts.soft {
                    soft_cost = soft.penalty(nx, nz, next_level);
                    // 换层时低处线头顶（y=2）不能有别的网络的二层支撑石，
                    // 否则真实的 `level_step_ok` 会判定台阶断开。
                    let lower = match (level, next_level) {
                        (0, 1) => Some((x, z)),
                        (1, 0) => Some((nx, nz)),
                        _ => None,
                    };
                    if let Some((lx, lz)) = lower {
                        if soft.occupied(lx, lz, MAX_LEVEL) {
                            soft_cost =
                                soft_cost.saturating_add(soft.present_weight.saturating_mul(4));
                        }
                    }
                }
                let ng = g
                    .saturating_add(extra)
                    .saturating_add(opts.step_penalty(nx, nz))
                    .saturating_add(soft_cost);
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

/// 只读网格视图：基础 `PhysicalGrid` 叠加本网络刚物化的少量改动。
/// 协商布线时每条网络只修改几十到几百格，不需要为每个汇点/网络克隆整块地板。
struct GridView<'a> {
    grid: &'a PhysicalGrid,
    overlay: &'a HashMap<BlockPos, PhysicalBlock>,
}

impl GridView<'_> {
    fn get(&self, pos: BlockPos) -> Option<&PhysicalBlock> {
        if !self.overlay.is_empty() {
            if let Some(block) = self.overlay.get(&pos) {
                return Some(block);
            }
        }
        self.grid.get(pos)
    }

    fn size(&self) -> [u32; 3] {
        self.grid.size()
    }
}

/// 四邻格列表，避免 A* 热循环里每次扩展都分配 `Vec`。
fn neighbor_cells(x: u32, z: u32, width: u32, depth: u32) -> ([(u32, u32); 4], usize) {
    let mut out = [(0u32, 0u32); 4];
    let mut n = 0usize;
    if x + 1 < width {
        out[n] = (x + 1, z);
        n += 1;
    }
    if z + 1 < depth {
        out[n] = (x, z + 1);
        n += 1;
    }
    if x > 0 {
        out[n] = (x - 1, z);
        n += 1;
    }
    if z > 0 {
        out[n] = (x, z - 1);
        n += 1;
    }
    (out, n)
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
    // 协商布线必须保证每个网络的物理连接是一棵树：PathFinder 会把不同
    // 网络的线挤得很近，旧的“从源点重新走 A*”允许新支路沿 own 树走一段、
    // 离开后再接回来，形成带中继器的环。环在中继器延迟下会自锁成常亮，
    // 让整块板的输出出错。协商模式下改用多源生长，每轮只在一处挂接。
    if opts.soft.is_some() {
        return route_tree_acyclic(grid, opts, start, goals);
    }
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
            soft: opts.soft,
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

/// 树中格 `(ax, az, al)` 在物理上是否会与候选格 `(x, z, level)` 直接相连。
///
/// 中继器只沿朝向轴连接，不认侧面；斜向换层只发生在两段红石线之间，
/// 且上层必须有支撑石、下层头顶不能是实心方块（与 `audit_nets` 一致）。
fn tree_connects(grid: &GridView, ax: u32, az: u32, al: u8, x: u32, z: u32, level: u8) -> bool {
    let Some(block) = grid.get(BlockPos::new(ax, al as u32 + 1, az)) else {
        return false;
    };
    match block {
        PhysicalBlock::Dust { .. } => {
            if al == level {
                return true;
            }
            if al == level + 1 {
                // 树上是高一层红石线：其支撑石要在低层红石线的 y 上，
                // 且低层候选格头顶不能是实心方块。
                return matches!(
                    grid.get(BlockPos::new(ax, level as u32 + 1, az)),
                    Some(PhysicalBlock::Stone)
                ) && !grid
                    .get(BlockPos::new(x, level as u32 + 2, z))
                    .is_some_and(PhysicalBlock::is_solid);
            }
            if al + 1 == level {
                // 树下是低一层红石线：候选高层的支撑石会补上，低层头顶须是空气。
                return !grid
                    .get(BlockPos::new(ax, al as u32 + 2, az))
                    .is_some_and(PhysicalBlock::is_solid);
            }
            false
        }
        PhysicalBlock::Repeater { facing, .. } => {
            if al != level {
                return false;
            }
            let (fx, fz) = facing.delta();
            let dx = x as i64 - ax as i64;
            let dz = z as i64 - az as i64;
            (dx, dz) == (fx as i64, fz as i64) || (dx, dz) == (-(fx as i64), -(fz as i64))
        }
        _ => false,
    }
}

/// 候选格 `(x, z, level)` 会物理连接到的树状态（定长数组，避免热循环分配）。
fn adjacent_states(
    grid: &GridView,
    set: &HashSet<(u32, u32, u8)>,
    width: u32,
    depth: u32,
    x: u32,
    z: u32,
    level: u8,
) -> ([(u32, u32, u8); 12], usize) {
    let mut out = [(0u32, 0u32, 0u8); 12];
    let mut n = 0usize;
    let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
    for &(nx, nz) in &nbrs[..ncount] {
        for nl in 0..=MAX_LEVEL {
            if (nl as i32 - level as i32).abs() <= 1
                && set.contains(&(nx, nz, nl))
                && tree_connects(grid, nx, nz, nl, x, z, level)
            {
                out[n] = (nx, nz, nl);
                n += 1;
            }
        }
    }
    (out, n)
}

/// 候选格会直接连到的预置 own 岛格（own 都在 level 0，只有候选在 0/1 层会相连）。
fn adjacent_own0(
    own0: &HashSet<(u32, u32)>,
    width: u32,
    depth: u32,
    x: u32,
    z: u32,
    level: u8,
) -> ([(u32, u32); 4], usize) {
    if level > 1 {
        return ([(0, 0); 4], 0);
    }
    let mut out = [(0u32, 0u32); 4];
    let mut n = 0usize;
    let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
    for &cell in &nbrs[..ncount] {
        if own0.contains(&cell) {
            out[n] = cell;
            n += 1;
        }
    }
    (out, n)
}

/// 协商模式下的无环多源生长：每个汇点从已连通树最近处接一条新支路，
/// 支路内部不得再碰树、预置 own 岛或自己，从而保证网络是一棵树。
/// 把一个本网络已物化的路径写进**叠加层**（不修改基础网格）。
fn place_route_overlay(
    grid: &PhysicalGrid,
    overlay: &mut HashMap<BlockPos, PhysicalBlock>,
    path: &[RouteNode],
) {
    for node in path {
        if node.level > 0 {
            let support = BlockPos::new(node.x, node.support_y(), node.z);
            if overlay_get(grid, overlay, support).is_none() {
                overlay.insert(support, PhysicalBlock::Stone);
            }
        }
        let dust = BlockPos::new(node.x, node.dust_y(), node.z);
        if overlay_get(grid, overlay, dust).is_none() {
            overlay.insert(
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

fn overlay_get<'a>(
    grid: &'a PhysicalGrid,
    overlay: &'a HashMap<BlockPos, PhysicalBlock>,
    pos: BlockPos,
) -> Option<&'a PhysicalBlock> {
    if !overlay.is_empty() {
        if let Some(block) = overlay.get(&pos) {
            return Some(block);
        }
    }
    grid.get(pos)
}

fn route_tree_acyclic(
    grid: &mut PhysicalGrid,
    opts: &RouteOptions<'_>,
    start: (u32, u32),
    goals: &[(u32, u32)],
) -> Result<Vec<Vec<RouteNode>>, (u32, u32)> {
    let (paths, placed) = plan_tree_acyclic(grid, opts, start, goals)?;
    for (pos, block) in placed {
        grid.set(pos, block);
    }
    Ok(paths)
}

/// 协商布线专用的只读入口：返回路径与需要物化的方块，由调用方在确认无冲突后
/// 统一落子；不需要每条网络复制整块基础网格。
pub(crate) fn route_tree_planned_readonly(
    grid: &PhysicalGrid,
    opts: &RouteOptions<'_>,
    start: (u32, u32),
    goals: &[(u32, u32)],
) -> Result<Vec<Vec<RouteNode>>, (u32, u32)> {
    plan_tree_acyclic(grid, opts, start, goals).map(|(paths, _)| paths)
}

/// 一条网络规划出的多分支路径，以及需要写入网格的方块。
/// Planned branches of one net plus the blocks that must be placed.
type TreePlan = (Vec<Vec<RouteNode>>, Vec<(BlockPos, PhysicalBlock)>);

fn plan_tree_acyclic(
    grid: &PhysicalGrid,
    opts: &RouteOptions<'_>,
    start: (u32, u32),
    goals: &[(u32, u32)],
) -> Result<TreePlan, (u32, u32)> {
    let (width, depth) = (opts.width, opts.depth);
    let mut overlay: HashMap<BlockPos, PhysicalBlock> = HashMap::new();
    let mut own0: HashSet<(u32, u32)> = opts.own.iter().copied().collect();
    own0.insert(start);
    let mut own_cells = own0.clone();
    let mut owned: HashSet<(u32, u32, u8)> = opts.owned.clone();
    owned.insert((start.0, start.1, 0));

    // 初始连通树：own 中与源点 4 邻接的连通块（源引出线）。
    let state_count = width as usize * depth as usize * (MAX_LEVEL as usize + 1);
    let mut tree: HashSet<(u32, u32, u8)> = HashSet::new();
    let mut tree_parent: HashMap<usize, usize> = HashMap::new();
    let mut stack = vec![start];
    let mut seen = HashSet::new();
    seen.insert(start);
    tree.insert((start.0, start.1, 0));
    while let Some((x, z)) = stack.pop() {
        let from_state = route_state_index(width, x, z, 0);
        let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
        for &(nx, nz) in &nbrs[..ncount] {
            if own0.contains(&(nx, nz)) && seen.insert((nx, nz)) {
                let ni = route_state_index(width, nx, nz, 0);
                tree.insert((nx, nz, 0));
                tree_parent.insert(ni, from_state);
                stack.push((nx, nz));
            }
        }
    }

    let max_expansions = state_count.saturating_mul(4).max(200_000);
    let mut paths = Vec::with_capacity(goals.len());
    // A* 的距离/父指针数组按网络复用，每个汇点只清理本轮触碰过的状态，
    // 避免为上千个汇点反复分配并清零几十万格数组。
    let mut dist = vec![u32::MAX; state_count];
    let mut prev = vec![usize::MAX; state_count];
    let mut touched: Vec<usize> = Vec::new();
    // 当前父链（含“禁止贴邻”光晕）的戳记数组：每个弹出的状态重建一次，
    // 邻居扩展时 O(1) 判定，替代沿父链逐格的 O(路径长度) 检查。
    let mut halo = vec![0u32; state_count];
    let mut halo_stamp = 0u32;

    for &goal in goals {
        if tree.contains(&(goal.0, goal.1, 0)) {
            continue;
        }
        // 目标终点所在的 own 岛（终点与其所在单元的端口相邻）。
        let mut goal_island: HashSet<(u32, u32)> = HashSet::new();
        let mut stack = vec![goal];
        goal_island.insert(goal);
        while let Some((x, z)) = stack.pop() {
            let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
            for &(nx, nz) in &nbrs[..ncount] {
                if own0.contains(&(nx, nz)) && goal_island.insert((nx, nz)) {
                    stack.push((nx, nz));
                }
            }
        }

        let mut heap = BinaryHeap::new();
        let sub = RouteOptions {
            width,
            depth,
            own: &own_cells,
            owned: &owned,
            blocked: opts.blocked,
            row_penalty: opts.row_penalty,
            jitter: opts.jitter,
            soft: opts.soft,
        };
        for &(x, z, level) in &tree {
            let idx = route_state_index(width, x, z, level);
            if dist[idx] == u32::MAX {
                dist[idx] = 0;
                touched.push(idx);
            }
            heap.push(Reverse((manhattan((x, z), goal), 0u32, idx)));
        }
        let goal_idx = route_state_index(width, goal.0, goal.1, 0);
        let mut expansions = 0usize;
        let mut found = false;
        let view = GridView {
            grid,
            overlay: &overlay,
        };

        while let Some(Reverse((_f, g, cur))) = heap.pop() {
            if g > dist[cur] {
                continue;
            }
            expansions += 1;
            if expansions > max_expansions {
                for &idx in &touched {
                    dist[idx] = u32::MAX;
                    prev[idx] = usize::MAX;
                }
                return Err(goal);
            }
            if cur == goal_idx {
                found = true;
                break;
            }
            let (x, z, level) = decode(cur, width);
            // 用当前父链刷新光晕戳记：候选格不能与链上任何格同列，也不能与
            // 除 `cur` 外的链上格水平相邻且层差 ≤ 1。
            halo_stamp = halo_stamp.wrapping_add(1);
            if halo_stamp == 0 {
                halo.fill(0);
                halo_stamp = 1;
            }
            let mut hp = cur;
            let mut is_cur = true;
            while hp != usize::MAX {
                let (px, pz, pl) = decode(hp, width);
                for hl in 0..=MAX_LEVEL {
                    halo[route_state_index(width, px, pz, hl)] = halo_stamp;
                }
                if !is_cur {
                    let (hn, hn_count) = neighbor_cells(px, pz, width, depth);
                    let lo_l = pl.saturating_sub(1);
                    let hi_l = (pl + 1).min(MAX_LEVEL);
                    for &(ax, az) in &hn[..hn_count] {
                        for hl in lo_l..=hi_l {
                            halo[route_state_index(width, ax, az, hl)] = halo_stamp;
                        }
                    }
                }
                is_cur = false;
                hp = prev[hp];
            }
            let from_tree = g == 0 && tree.contains(&(x, z, level));
            let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
            for &(nx, nz) in &nbrs[..ncount] {
                let mut relax = |next_level: u8, extra: u32| {
                    if next_level > MAX_LEVEL {
                        return;
                    }
                    if next_level != level
                        && !level_step_ok(&view, (x, z, level), (nx, nz, next_level))
                    {
                        return;
                    }
                    if tree.contains(&(nx, nz, next_level)) {
                        return;
                    }
                    let is_goal = next_level == 0 && (nx, nz) == goal;
                    if own0.contains(&(nx, nz)) && !is_goal {
                        return;
                    }
                    let (tree_adj, tree_adj_n) =
                        adjacent_states(&view, &tree, width, depth, nx, nz, next_level);
                    if from_tree {
                        if tree_adj_n != 1 || tree_adj[0] != (x, z, level) {
                            return;
                        }
                    } else if tree_adj_n != 0 {
                        return;
                    }
                    let (own_adj, own_adj_n) =
                        adjacent_own0(&own0, width, depth, nx, nz, next_level);
                    for &(ax, az) in &own_adj[..own_adj_n] {
                        if from_tree && (ax, az) == (x, z) {
                            continue;
                        }
                        if is_goal && goal_island.contains(&(ax, az)) {
                            continue;
                        }
                        // 进入终点前一格必然紧邻终点，允许从任意方向靠到终点。
                        if (ax, az) == goal {
                            continue;
                        }
                        return;
                    }
                    if halo[route_state_index(width, nx, nz, next_level)] == halo_stamp {
                        return;
                    }
                    if !is_free(&view, &sub, nx, nz, next_level) {
                        return;
                    }
                    let ni = route_state_index(width, nx, nz, next_level);
                    let mut soft_cost = 0u32;
                    if let Some(soft) = opts.soft {
                        soft_cost = soft.penalty(nx, nz, next_level);
                        let lower = match (level, next_level) {
                            (0, 1) => Some((x, z)),
                            (1, 0) => Some((nx, nz)),
                            _ => None,
                        };
                        if let Some((lx, lz)) = lower {
                            if soft.occupied(lx, lz, MAX_LEVEL) {
                                soft_cost =
                                    soft_cost.saturating_add(soft.present_weight.saturating_mul(4));
                            }
                        }
                    }
                    let ng = g
                        .saturating_add(extra)
                        .saturating_add(opts.step_penalty(nx, nz))
                        .saturating_add(soft_cost);
                    if ng < dist[ni] {
                        if dist[ni] == u32::MAX {
                            touched.push(ni);
                        }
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
        if !found {
            for &idx in &touched {
                dist[idx] = u32::MAX;
                prev[idx] = usize::MAX;
            }
            return Err(goal);
        }

        let mut path = Vec::new();
        let mut cur = goal_idx;
        loop {
            let (x, z, level) = decode(cur, width);
            path.push(RouteNode::new(x, z, level));
            let p = prev[cur];
            if p == usize::MAX {
                break;
            }
            cur = p;
        }
        path.reverse();

        place_route_overlay(grid, &mut overlay, &path);
        // 树是带根的有向树：记录每个新节点的父状态，再沿父链还原
        // 源点到汇点的完整路径。中继器插入必须看到完整路径上的累计
        // 距离；只按“挂接点到汇点”的支路长度会把上游衰减算漏。
        let mut parent_state = route_state_index(width, path[0].x, path[0].z, path[0].level);
        for node in &path[1..] {
            let state = route_state_index(width, node.x, node.z, node.level);
            tree.insert((node.x, node.z, node.level));
            tree_parent.insert(state, parent_state);
            parent_state = state;
        }
        for node in &path {
            owned.insert((node.x, node.z, node.level));
            own_cells.insert((node.x, node.z));
        }
        // 终点所在的 own 岛（门输入端口、输出灯前一级）同样挂到树上，
        // 以便后续其他汇点可以在岛上继续分叉；同时给它们补上父状态。
        let mut added_island: HashSet<(u32, u32)> = HashSet::new();
        added_island.insert(goal);
        let mut island_queue = vec![goal];
        while let Some((x, z)) = island_queue.pop() {
            let from_state = route_state_index(width, x, z, 0);
            let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
            for &(nx, nz) in &nbrs[..ncount] {
                if goal_island.contains(&(nx, nz)) && added_island.insert((nx, nz)) {
                    let state = route_state_index(width, nx, nz, 0);
                    if tree.insert((nx, nz, 0)) {
                        tree_parent.insert(state, from_state);
                    }
                    island_queue.push((nx, nz));
                }
            }
        }
        for &(gx, gz) in &goal_island {
            owned.insert((gx, gz, 0));
        }

        let mut full = Vec::new();
        let mut cur = goal_idx;
        loop {
            let (x, z, level) = decode(cur, width);
            full.push(RouteNode::new(x, z, level));
            let p = tree_parent.get(&cur).copied().unwrap_or(usize::MAX);
            if p == usize::MAX {
                break;
            }
            cur = p;
        }
        full.reverse();
        paths.push(full);

        for &idx in &touched {
            dist[idx] = u32::MAX;
            prev[idx] = usize::MAX;
        }
        touched.clear();
    }

    Ok((paths, overlay.into_iter().collect()))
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
    insert_repeaters_impl(grid, path, false)
}

/// 协商树形布线专用的中继器插入：完整路径可能在主干上重叠，需要防止
/// 两条支路先后在相邻格放中继器，或把分支点替换成中继器。
fn insert_repeaters_impl(grid: &mut PhysicalGrid, path: &[RouteNode], acyclic: bool) -> usize {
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
                if can_insert(grid, path, j, acyclic) {
                    chosen = Some(j);
                    break;
                }
            }
        }
        let Some(j) = chosen else {
            // 这一段没有直线格（极端阶梯路线）。继续向前找第一个可用格，
            // 尽力保住信号；最终仍由 harness 裁决。
            let mut j = hi + 1;
            while j < path.len() - 1 && !can_insert(grid, path, j, acyclic) {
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
fn can_insert(grid: &PhysicalGrid, path: &[RouteNode], i: usize, acyclic: bool) -> bool {
    if acyclic {
        can_insert_repeater_acyclic(grid, path, i)
    } else {
        can_insert_repeater(grid, path, i)
    }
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

/// 协商树形布线里的候选中继器格：在普通规则上，还要保证前后仍是
/// 红石线（不能紧贴另一个中继器），并且没有换层分支或别的支路。
fn can_insert_repeater_acyclic(grid: &PhysicalGrid, path: &[RouteNode], i: usize) -> bool {
    if !can_insert_repeater(grid, path, i) {
        return false;
    }
    let node = path[i];
    let prev = path[i - 1];
    let next = path[i + 1];
    let prev_dust = BlockPos::new(prev.x, prev.dust_y(), prev.z);
    let next_dust = BlockPos::new(next.x, next.dust_y(), next.z);
    if !matches!(grid.get(prev_dust), Some(PhysicalBlock::Dust { .. }))
        || !matches!(grid.get(next_dust), Some(PhysicalBlock::Dust { .. }))
    {
        return false;
    }
    !has_extra_wire_neighbor(grid, node, prev, next)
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

/// 协商树形布线的完整路径去重版中继器插入。
pub fn insert_tree_repeaters_acyclic(grid: &mut PhysicalGrid, paths: &[Vec<RouteNode>]) -> usize {
    paths
        .iter()
        .map(|path| insert_repeaters_impl(grid, path, true))
        .sum()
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

/// 路径节点 `node` 是否还物理连接着 `prev`/`next` 之外的线或中继器。
///
/// 树形网络在节点处可能有分叉；把节点换成中继器会切断其侧向/换层的
/// 邻居。判断时用与审计相同的物理连接规则，而不只看同层正侧面的红石线。
fn has_extra_wire_neighbor(
    grid: &PhysicalGrid,
    node: RouteNode,
    prev: RouteNode,
    next: RouteNode,
) -> bool {
    let [width, _, depth] = grid.size();
    let empty_overlay: HashMap<BlockPos, PhysicalBlock> = HashMap::new();
    let view = GridView {
        grid,
        overlay: &empty_overlay,
    };
    for (nx, nz) in neighbors(node.x, node.z, width, depth) {
        for nl in 0..=MAX_LEVEL {
            if (nl as i32 - node.level as i32).abs() > 1 {
                continue;
            }
            let block = grid.get(BlockPos::new(nx, nl as u32 + 1, nz));
            if !matches!(
                block,
                Some(PhysicalBlock::Dust { .. }) | Some(PhysicalBlock::Repeater { .. })
            ) {
                continue;
            }
            if !tree_connects(&view, nx, nz, nl, node.x, node.z, node.level) {
                continue;
            }
            let expected = |p: RouteNode| (p.x, p.z, p.level);
            if (nx, nz, nl) != expected(prev) && (nx, nz, nl) != expected(next) {
                return true;
            }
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
        soft: None,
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
fn level_step_ok(grid: &GridView, from: (u32, u32, u8), to: (u32, u32, u8)) -> bool {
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
fn support_severs_step(grid: &GridView, x: u32, z: u32, level: u8) -> bool {
    if level < 2 {
        return false;
    }
    let support_y = level as u32;
    let covered = BlockPos::new(x, support_y - 1, z);
    if !matches!(grid.get(covered), Some(PhysicalBlock::Dust { .. })) {
        return false;
    }
    let [width, _, depth] = grid.size();
    let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
    nbrs[..ncount].iter().any(|&(nx, nz)| {
        matches!(
            grid.get(BlockPos::new(nx, support_y, nz)),
            Some(PhysicalBlock::Dust { .. })
        )
    })
}

/// 某层某格能否放红石线（含支撑与串扰检查）。
fn is_free(grid: &GridView, opts: &RouteOptions<'_>, x: u32, z: u32, level: u8) -> bool {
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
    let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
    for &(nx, nz) in &nbrs[..ncount] {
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
fn is_cell_available(grid: &GridView, opts: &RouteOptions<'_>, x: u32, z: u32, level: u8) -> bool {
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
        let (nbrs, ncount) = neighbor_cells(x, z, width, depth);
        for &(nx, nz) in &nbrs[..ncount] {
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
        let empty = HashMap::new();
        let view = GridView {
            grid: &grid,
            overlay: &empty,
        };
        assert!(!level_step_ok(&view, (5, 4, 0), (6, 4, 1)));
        assert!(!level_step_ok(&view, (6, 4, 1), (5, 4, 0)));

        // 头顶是空气时，同一对阶梯合法。
        let mut empty_grid = PhysicalGrid::new();
        empty_grid.fill_floor(0, 12, 12);
        let view = GridView {
            grid: &empty_grid,
            overlay: &empty,
        };
        assert!(level_step_ok(&view, (5, 4, 0), (6, 4, 1)));
        assert!(level_step_ok(&view, (6, 4, 1), (5, 4, 0)));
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
        let empty = HashMap::new();
        let view = GridView {
            grid: &grid,
            overlay: &empty,
        };
        assert!(support_severs_step(&view, 5, 5, 2));
        // 邻列没有台阶，盖住水平线本身不影响连通。
        assert!(!support_severs_step(&view, 5, 6, 2));
        // 一层支撑石不会盖住任何线（正下方是地面）。
        assert!(!support_severs_step(&view, 5, 5, 1));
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
