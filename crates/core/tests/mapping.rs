//! M2 技术映射测试：源码 → 位级展开 → 标准单元。

use redforge_core::bitblast::{blast, BitDesign, BitDriver, BitOp};
use redforge_core::cells::Library;
use redforge_core::map::map;
use redforge_core::{compile_source, synthesize};

/// 测试用位级求值器：仅覆盖组合逻辑，DFF 输出按 0 处理。
///
/// 它不替代 M4 的事件驱动仿真，但足以验证映射前后的功能等价性。
fn eval_outputs(design: &BitDesign, inputs: &[(&str, u128)]) -> Vec<(String, u128)> {
    let n = design.bits.len();
    let mut vals: Vec<Option<bool>> = vec![None; n];
    for port in &design.inputs {
        let v = inputs
            .iter()
            .find(|(name, _)| *name == port.name)
            .map(|(_, v)| *v)
            .unwrap_or(0);
        for (i, bit) in port.bits.iter().enumerate() {
            vals[*bit] = Some((v >> i) & 1 == 1);
        }
    }
    let mut visiting = vec![false; n];

    fn eval_bit(
        design: &BitDesign,
        vals: &mut Vec<Option<bool>>,
        visiting: &mut Vec<bool>,
        id: usize,
    ) -> bool {
        if let Some(v) = vals[id] {
            return v;
        }
        if visiting[id] {
            return false;
        }
        visiting[id] = true;
        let v = match design.bits[id].driver {
            BitDriver::Input => false,
            BitDriver::Const(c) => c,
            BitDriver::Gate(gi) => {
                let g = &design.gates[gi];
                let mut a = |i: usize| {
                    g.args
                        .get(i)
                        .map(|x| eval_bit(design, vals, visiting, *x))
                        .unwrap_or(false)
                };
                match g.op {
                    BitOp::And => a(0) && a(1),
                    BitOp::Or => a(0) || a(1),
                    BitOp::Xor => a(0) ^ a(1),
                    BitOp::Not => !a(0),
                    BitOp::Buf => a(0),
                    BitOp::Nand => !(a(0) && a(1)),
                    BitOp::Nor => !(a(0) || a(1)),
                    BitOp::Mux => {
                        if a(0) {
                            a(1)
                        } else {
                            a(2)
                        }
                    }
                    BitOp::Dff => false,
                }
            }
        };
        visiting[id] = false;
        vals[id] = Some(v);
        v
    }

    let mut out = Vec::new();
    for port in &design.outputs {
        let mut word = 0u128;
        for (i, bit) in port.bits.iter().enumerate() {
            if eval_bit(design, &mut vals, &mut visiting, *bit) {
                word |= 1 << i;
            }
        }
        out.push((port.name.clone(), word));
    }
    out
}

fn out_of(outputs: &[(String, u128)], name: &str) -> u128 {
    outputs
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| *v)
        .unwrap_or(0)
}

#[test]
fn adder8_maps_to_standard_cells() {
    let src = include_str!("../../../examples/adder8.rf");
    let (net, design, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(net.name, "adder8");
    assert!(design.gate_count() > 0);
    assert_eq!(mapped.stats.cell_count, design.gate_count());
    assert_eq!(mapped.stats.missing_kinds.len(), 0);
    assert!(mapped.stats.depth > 0);
    assert!(mapped.stats.area > 0);
    // 8 位行波进位至少产生 8 个异或和 8 个进位逻辑。
    assert!(
        mapped.cell_of("rs_xor2") >= 16,
        "cells: {:?}",
        mapped.stats.by_cell
    );
}

#[test]
fn seven_seg_maps_without_missing_cells() {
    let src = include_str!("../../../examples/seven_seg.rf");
    let (_, _, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(mapped.stats.missing_kinds.len(), 0);
    assert!(mapped.cell_of("rs_mux2") >= 7);
}

#[test]
fn password_lock_blasts_dff_per_state_bit() {
    let src = include_str!("../../../examples/password_lock.rf");
    let (_, design, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(design.dff_count(), 2);
    assert_eq!(mapped.stats.dff_count, 2);
    assert_eq!(mapped.cell_of("rs_dff"), 2);
    // 每个 DFF 实例都应带复位连接。
    let dffs: Vec<_> = mapped
        .instances
        .iter()
        .filter(|i| i.cell == "rs_dff")
        .collect();
    assert_eq!(dffs.len(), 2);
    for inst in dffs {
        assert_eq!(inst.inputs.len(), 3, "dff 缺少复位引脚: {:?}", inst);
        assert!(inst.reset.is_some());
    }
}

#[test]
fn missing_cell_kind_reports_e5100() {
    // 只保留与/或/非，缺少异或，加法器映射必然失败。
    let lib_json = r#"{
        "name": "partial",
        "version": "0.1.0",
        "cells": [
            {"id":"p_not","kind":"not","inputs":["a"],"outputs":["y"]},
            {"id":"p_and2","kind":"and2","inputs":["a","b"],"outputs":["y"]},
            {"id":"p_or2","kind":"or2","inputs":["a","b"],"outputs":["y"]}
        ]
    }"#;
    let lib = Library::from_json(lib_json).expect("partial library must load");

    let src = include_str!("../../../examples/adder8.rf");
    let (_, net, mut bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "front-end errors: {:?}", bag.items);
    let design = blast(&net, &mut bag);
    assert!(!bag.has_errors(), "blast errors: {:?}", bag.items);

    let mapped = map(&design, &lib, &mut bag);
    assert!(bag.has_errors());
    assert!(
        bag.items.iter().any(|d| d.code == "E5100"),
        "expected E5100, got {:?}",
        bag.items
    );
    assert!(mapped.stats.missing_kinds.contains_key("xor2"));
}

#[test]
fn division_reports_e5001() {
    let src = "module m(input [7:0] a, input [7:0] b, output [7:0] q) { assign q = a / b; }";
    let (_, _, _, bag) = synthesize(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E5001"),
        "expected E5001, got {:?}",
        bag.items
    );
}

#[test]
fn non_constant_shift_reports_e5002() {
    let src = "module m(input [7:0] a, input [2:0] s, output [7:0] q) { assign q = a << s; }";
    let (_, _, _, bag) = synthesize(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E5002"),
        "expected E5002, got {:?}",
        bag.items
    );
}

#[test]
fn adder8_bit_level_matches_arithmetic() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, design, _, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);

    for &a in &[0u128, 1, 2, 37, 85, 127, 128, 200, 255] {
        for &b in &[0u128, 3, 64, 99, 255] {
            for &cin in &[0u128, 1] {
                let outs = eval_outputs(&design, &[("a", a), ("b", b), ("cin", cin)]);
                let expected = a + b + cin;
                assert_eq!(
                    out_of(&outs, "sum"),
                    expected & 0xff,
                    "a={a} b={b} cin={cin}"
                );
                assert_eq!(
                    out_of(&outs, "cout"),
                    (expected >> 8) & 1,
                    "a={a} b={b} cin={cin}"
                );
            }
        }
    }
}

#[test]
fn seven_seg_bit_level_matches_lookup_table() {
    const TABLE: [u128; 10] = [
        0b0111111, 0b0000110, 0b1011011, 0b1001111, 0b1100110, 0b1101101, 0b1111101, 0b0000111,
        0b1111111, 0b1101111,
    ];
    let src = include_str!("../../../examples/seven_seg.rf");
    let (_, design, _, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);

    for value in 0..=15u128 {
        let outs = eval_outputs(&design, &[("value", value)]);
        let expected = if value < 10 { TABLE[value as usize] } else { 0 };
        assert_eq!(out_of(&outs, "seg"), expected, "value={value}");
    }
}

#[test]
fn comparison_bit_level_matches_integer_semantics() {
    let src = "module m(input [7:0] a, input [7:0] b, output eq, output lt, output ge) { \
               assign eq = (a == b); assign lt = (a < b); assign ge = (a >= b); }";
    let (_, design, _, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);

    for a in (0..=255u128).step_by(17) {
        for b in (0..=255u128).step_by(19) {
            let outs = eval_outputs(&design, &[("a", a), ("b", b)]);
            assert_eq!(out_of(&outs, "eq"), (a == b) as u128, "a={a} b={b}");
            assert_eq!(out_of(&outs, "lt"), (a < b) as u128, "a={a} b={b}");
            assert_eq!(out_of(&outs, "ge"), (a >= b) as u128, "a={a} b={b}");
        }
    }
}

#[test]
fn equality_compares_every_operand_bit() {
    // 比较结果只有 1 位，但 8 位操作数的每一位都必须参与比较。
    let src = "module m(input [7:0] a, input [7:0] b, output y) { assign y = (a == b); }";
    let (_, design, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(design.op_histogram().get("xor").copied(), Some(8));
    assert_eq!(mapped.cell_of("rs_xor2"), 8);
}

#[test]
fn less_than_uses_full_operand_width() {
    let src = "module m(input [7:0] a, input [7:0] b, output y) { assign y = (a < b); }";
    let (_, design, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    // 两个方向的借位链各 8 个异或。
    assert_eq!(design.op_histogram().get("xor").copied(), Some(16));
    assert_eq!(mapped.cell_of("rs_xor2"), 16);
}

#[test]
fn output_bits_reference_mapped_instances() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, _, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    let produced: std::collections::HashSet<usize> =
        mapped.instances.iter().map(|i| i.output).collect();
    for (name, bits) in &mapped.outputs {
        for bit in bits {
            assert!(
                produced.contains(bit) || mapped.inputs.iter().any(|(_, ib)| ib.contains(bit)),
                "输出 {} 的位 #{} 没有驱动来源",
                name,
                bit
            );
        }
    }
}
