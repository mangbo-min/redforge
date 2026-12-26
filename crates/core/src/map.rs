//! 技术映射：把位级门映射到标准单元库。

use std::collections::BTreeMap;

use crate::bitblast::{BitDesign, BitDriver, BitOp, BitReset};
use crate::cells::{CellKind, Library};
use crate::diag::{DiagBag, Span};

#[derive(Debug, Clone)]
pub struct Instance {
    pub cell: String,
    pub name: String,
    pub inputs: Vec<(String, usize)>,
    pub output: usize,
    pub reset: Option<BitReset>,
}

#[derive(Debug, Clone, Default)]
pub struct MapStats {
    pub cell_count: usize,
    pub area: u64,
    pub depth: u32,
    pub dff_count: usize,
    pub by_cell: BTreeMap<String, usize>,
    pub missing_kinds: BTreeMap<&'static str, usize>,
}

#[derive(Debug, Clone, Default)]
pub struct MappedDesign {
    pub name: String,
    pub instances: Vec<Instance>,
    pub inputs: Vec<(String, Vec<usize>)>,
    pub outputs: Vec<(String, Vec<usize>)>,
    pub stats: MapStats,
}

impl MappedDesign {
    pub fn cell_of(&self, cell_id: &str) -> usize {
        self.stats.by_cell.get(cell_id).copied().unwrap_or(0)
    }
}

pub fn kind_of(op: BitOp) -> CellKind {
    match op {
        BitOp::And => CellKind::And2,
        BitOp::Or => CellKind::Or2,
        BitOp::Xor => CellKind::Xor2,
        BitOp::Not => CellKind::Not,
        BitOp::Buf => CellKind::Buf,
        BitOp::Nand => CellKind::Nand2,
        BitOp::Nor => CellKind::Nor2,
        BitOp::Mux => CellKind::Mux2,
        BitOp::Dff => CellKind::Dff,
    }
}

/// 执行技术映射。缺失对应单元时记录 E5100 并跳过该门。
pub fn map(design: &BitDesign, lib: &Library, bag: &mut DiagBag) -> MappedDesign {
    map_with_style(design, lib, None, bag)
}

/// 按 `@redstone(style=...)` 指定风格映射；`None` 使用库默认单元。
/// Technology map with an optional style from `@redstone(style=...)`.
pub fn map_with_style(
    design: &BitDesign,
    lib: &Library,
    style: Option<&str>,
    bag: &mut DiagBag,
) -> MappedDesign {
    let mut out = MappedDesign {
        name: design.name.clone(),
        inputs: design
            .inputs
            .iter()
            .map(|p| (p.name.clone(), p.bits.clone()))
            .collect(),
        outputs: design
            .outputs
            .iter()
            .map(|p| (p.name.clone(), p.bits.clone()))
            .collect(),
        ..Default::default()
    };

    // 建立"门 → 输出位"索引
    let mut gate_out: Vec<Option<usize>> = vec![None; design.gates.len()];
    for (bid, b) in design.bits.iter().enumerate() {
        if let BitDriver::Gate(gi) = b.driver {
            if gi < gate_out.len() {
                gate_out[gi] = Some(bid);
            }
        }
    }

    for (gi, g) in design.gates.iter().enumerate() {
        let kind = kind_of(g.op);
        // 显式 `cell <id> ...` 实例必须使用指定的单元 ID，而不是按类型重新 pick。
        let explicit = g.cell.as_deref();
        let cell: Option<&crate::cells::CellDef> = match explicit {
            Some(id) => match lib.cells.iter().find(|c| c.id == id) {
                Some(c) if c.kind == kind => Some(c),
                Some(c) => {
                    bag.error(
                        "E5111",
                        Span::synthetic(),
                        format!(
                            "显式单元 `{}` 的类型 `{}` 与逻辑运算 `{}` 不符（门 {}）",
                            id,
                            c.kind.as_str(),
                            kind.as_str(),
                            g.name
                        ),
                    );
                    continue;
                }
                None => {
                    bag.error(
                        "E5110",
                        Span::synthetic(),
                        format!("显式单元 `{}` 不在当前单元库中（门 {}）", id, g.name),
                    );
                    continue;
                }
            },
            None => match style {
                Some(s) => lib.pick_style(kind, s),
                None => lib.pick(kind),
            },
        };
        let Some(cell) = cell else {
            *out.stats.missing_kinds.entry(kind.as_str()).or_insert(0) += 1;
            bag.error(
                "E5100",
                Span::synthetic(),
                format!("单元库缺少 `{}` 类型（门 {}）", kind.as_str(), g.name),
            );
            continue;
        };

        let mut inputs = Vec::new();
        for (i, name) in cell.inputs.iter().enumerate() {
            if let Some(arg) = g.args.get(i) {
                inputs.push((name.clone(), *arg));
            }
        }
        // DFF 的复位引脚
        if g.op == BitOp::Dff {
            if let Some(r) = &g.reset {
                if cell.inputs.len() >= 3 {
                    inputs.push((cell.inputs[2].clone(), r.signal));
                }
            }
        }

        let output = gate_out[gi].unwrap_or(usize::MAX);
        out.instances.push(Instance {
            cell: cell.id.clone(),
            name: g.name.clone(),
            inputs,
            output,
            reset: g.reset.clone(),
        });
        *out.stats.by_cell.entry(cell.id.clone()).or_insert(0) += 1;
        out.stats.area += u64::from(cell.volume());
    }

    out.stats.cell_count = out.instances.len();
    out.stats.dff_count = design.dff_count();
    out.stats.depth = mapped_depth(design, lib, style);
    out
}

/// 用单元库延迟计算组合深度（寄存器输出为 0）。
fn mapped_depth(design: &BitDesign, lib: &Library, style: Option<&str>) -> u32 {
    let mut memo: Vec<Option<u32>> = vec![None; design.bits.len()];
    let mut visiting = vec![false; design.bits.len()];
    for i in 0..design.bits.len() {
        depth_of(design, lib, style, i, &mut memo, &mut visiting);
    }
    memo.into_iter().flatten().max().unwrap_or(0)
}

fn depth_of(
    design: &BitDesign,
    lib: &Library,
    style: Option<&str>,
    id: usize,
    memo: &mut Vec<Option<u32>>,
    visiting: &mut Vec<bool>,
) -> u32 {
    if let Some(d) = memo[id] {
        return d;
    }
    if visiting[id] {
        return 0;
    }
    visiting[id] = true;
    let d = match design.bits[id].driver {
        BitDriver::Input | BitDriver::Const(_) => 0,
        BitDriver::Gate(gi) => {
            let g = &design.gates[gi];
            if g.op == BitOp::Dff {
                0
            } else {
                let explicit_cell = g
                    .cell
                    .as_deref()
                    .and_then(|id| lib.cells.iter().find(|c| c.id == id));
                let delay = match explicit_cell {
                    Some(c) => c.delay,
                    None => match style {
                        Some(s) => lib.pick_style(kind_of(g.op), s),
                        None => lib.pick(kind_of(g.op)),
                    }
                    .map(|c| c.delay)
                    .unwrap_or_else(|| g.op.delay()),
                };
                g.args
                    .iter()
                    .map(|a| depth_of(design, lib, style, *a, memo, visiting))
                    .max()
                    .unwrap_or(0)
                    + delay
            }
        }
    };
    visiting[id] = false;
    memo[id] = Some(d);
    d
}
