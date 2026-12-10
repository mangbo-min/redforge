//! Studio 与 MCP 共用的分析引擎。
//!
//! 负责把多文件工程编译成网表、位级设计和 NAND 网表，并把诊断、统计与
//! 物理端口整理成 JSON。HTTP 面板和 MCP Server 只是两个不同的入口。

use std::collections::BTreeMap;

use serde_json::{json, Value};

use redforge_core::ast::Module;
use redforge_core::bitblast::BitDesign;
use redforge_core::blast;
use redforge_core::diag::{Diag, DiagBag, Level};
use redforge_core::ir::{Direction, Netlist};
use redforge_core::physical::build::{lower_to_nand, Built, NandNetlist};
use redforge_core::project::{self, FileMap, ProjectFile};

pub(crate) struct Analysis {
    pub modules: Vec<Module>,
    pub net: Netlist,
    pub design: Option<BitDesign>,
    pub nand: Option<NandNetlist>,
    pub bag: DiagBag,
    pub map: FileMap,
}

pub(crate) fn analyze(files: &[ProjectFile], top: Option<&str>) -> Analysis {
    let (modules, net, mut bag, map) = project::compile(files, top);
    let mut design = None;
    let mut nand = None;
    if !bag.has_errors() {
        let blasted = blast(&net, &mut bag);
        if !bag.has_errors() {
            match lower_to_nand(&blasted) {
                Ok(n) => nand = Some(n),
                Err(e) => bag.push(Diag::global_error("E4001", format!("NAND 降级失败：{e}"))),
            }
        }
        design = Some(blasted);
    }
    Analysis {
        modules,
        net,
        design,
        nand,
        bag,
        map,
    }
}

pub(crate) fn diags_json(bag: &DiagBag, map: &FileMap) -> Value {
    Value::Array(
        bag.items
            .iter()
            .map(|d| {
                let (line, col) = d.span.map(|s| (s.line, s.col)).unwrap_or((0, 0));
                let (file, local_line) = if line > 0 {
                    match map.locate(line) {
                        Some((name, local)) => (Some(name.to_string()), local),
                        None => (None, line),
                    }
                } else {
                    (None, 0)
                };
                json!({
                    "level": match d.level {
                        Level::Error => "error",
                        Level::Warning => "warning",
                    },
                    "code": d.code,
                    "message": d.message,
                    "file": file,
                    "line": local_line,
                    "col": col,
                })
            })
            .collect(),
    )
}

pub(crate) fn stats_json(analysis: &Analysis) -> Value {
    let modules: Vec<Value> = analysis
        .modules
        .iter()
        .map(|module| {
            let file = analysis
                .map
                .locate(module.span.line)
                .map(|(name, _)| name.to_string());
            json!({ "name": module.name, "file": file })
        })
        .collect();
    json!({
        "module": analysis.net.name,
        "files": analysis.map.files().count(),
        "modules": modules,
        "signals": analysis.net.values.len(),
        "bitGates": analysis.design.as_ref().map(|d| d.gate_count()).unwrap_or(0),
        "dffs": analysis.net.dff_count(),
        "nandGates": analysis.nand.as_ref().map(|n| n.gates.len()),
        "sequential": analysis.nand.as_ref().map(|n| n.sequential),
        "inputs": port_list(&analysis.net, Direction::Input),
        "outputs": port_list(&analysis.net, Direction::Output),
    })
}

pub(crate) fn port_list(net: &Netlist, dir: Direction) -> Value {
    Value::Array(
        net.ports
            .iter()
            .filter(|p| p.dir == dir)
            .map(|p| json!({ "name": p.name, "width": p.width }))
            .collect(),
    )
}

/// 物理端口表：每个输入/输出位对应的拉杆/灯坐标。
pub(crate) fn ports_json(built: &Built) -> Value {
    let inputs: Vec<Value> = built
        .inputs
        .iter()
        .map(|input| {
            json!({
                "name": input.name,
                "bit": input.bit,
                "kind": "lever",
                "x": input.lever.0,
                "y": 1,
                "z": input.lever.1,
            })
        })
        .collect();
    let outputs: Vec<Value> = built
        .outputs
        .iter()
        .map(|output| {
            json!({
                "name": output.name,
                "bit": output.bit,
                "kind": "lamp",
                "x": output.lamp.0,
                "y": 1,
                "z": output.lamp.1,
            })
        })
        .collect();
    json!({ "inputs": inputs, "outputs": outputs })
}

/// 从 JSON 输入里取一个端口的第 `bit` 位。支持整数和布尔值。
pub(crate) fn input_value(value: Option<&Value>, bit: usize) -> bool {
    let Some(value) = value else {
        return false;
    };
    if let Some(flag) = value.as_bool() {
        return bit == 0 && flag;
    }
    let raw = value.as_u64().unwrap_or(0);
    bit < 64 && (raw >> bit) & 1 == 1
}

pub(crate) fn input_values_json(net: &Netlist, inputs: &BTreeMap<String, Value>) -> Value {
    let values: Vec<Value> = net
        .ports
        .iter()
        .filter(|port| port.dir == Direction::Input)
        .map(|port| {
            let raw = inputs.get(&port.name);
            let mut value = 0u64;
            let mut bits = Vec::with_capacity(port.width);
            for bit in 0..port.width {
                let flag = input_value(raw, bit);
                if flag && bit < 64 {
                    value |= 1u64 << bit;
                }
                bits.push(flag);
            }
            json!({ "name": port.name, "width": port.width, "value": value, "bits": bits })
        })
        .collect();
    Value::Array(values)
}

pub(crate) fn output_values_json(net: &Netlist, nand: &NandNetlist, bits: &[bool]) -> Value {
    let values: Vec<Value> = net
        .ports
        .iter()
        .filter(|port| port.dir == Direction::Output)
        .map(|port| {
            let mut value = 0u64;
            let mut out_bits = Vec::with_capacity(port.width);
            for bit in 0..port.width {
                let flag = nand
                    .outputs
                    .iter()
                    .position(|output| output.name == port.name && output.bit == bit)
                    .and_then(|index| bits.get(index))
                    .copied()
                    .unwrap_or(false);
                if flag && bit < 64 {
                    value |= 1u64 << bit;
                }
                out_bits.push(flag);
            }
            json!({ "name": port.name, "width": port.width, "value": value, "bits": out_bits })
        })
        .collect();
    Value::Array(values)
}
