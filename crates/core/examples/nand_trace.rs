//! 诊断工具：打印 NAND 网表连线，并按输入向量求值。
//!
//! 物理板算错、但连通性审计全绿时，先用它确认**功能级**网表本身是对的，
//! 从而把问题锁定在物理层（布局、布线、隐性耦合）。
//!
//! ```text
//! cargo run -q -p redforge-core --example nand_trace -- examples/adder4.rf 00000000
//! ```

use std::env;
use std::fs;

use redforge_core::bitblast::blast;
use redforge_core::compile_source;
use redforge_core::physical::build::{lower_to_nand, Signal};

fn main() {
    let args: Vec<String> = env::args().collect();
    let input = args.get(1).cloned().unwrap_or_default();
    let bits = args.get(2).cloned().unwrap_or_else(|| "0".repeat(8));
    let src = fs::read_to_string(&input).expect("read rf");
    let (_, net_ir, mut bag) = compile_source(&src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    let design = blast(&net_ir, &mut bag);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    let nand = lower_to_nand(&design).expect("nand");

    let inputs: Vec<bool> = bits
        .chars()
        .map(|c| match c {
            '1' => true,
            '0' => false,
            other => panic!("bad bit {other}"),
        })
        .collect();
    assert_eq!(inputs.len(), nand.inputs.len(), "input width");

    println!("inputs:");
    for (i, bit) in nand.inputs.iter().enumerate() {
        println!("  Input({i}) {}{} = {}", bit.name, bit.bit, inputs[i] as u8);
    }
    let mut values: Vec<bool> = Vec::with_capacity(nand.gates.len());
    let value_of = |sig: Signal, values: &[bool]| -> bool {
        match sig {
            Signal::Const(v) => v,
            Signal::Input(i) => inputs[i],
            Signal::Gate(g) => values[g],
        }
    };
    println!("gates:");
    let name = |sig: Signal| match sig {
        Signal::Const(v) => format!("Const({v})"),
        Signal::Input(i) => format!("Input({i})"),
        Signal::Gate(g) => format!("Gate({g})"),
    };
    for (i, gate) in nand.gates.iter().enumerate() {
        let a = value_of(gate.a, &values);
        let b = value_of(gate.b, &values);
        let y = !(a && b);
        values.push(y);
        println!(
            "  Gate({i}) = NAND({}, {}) = {}   [{}, {}]",
            name(gate.a),
            name(gate.b),
            y as u8,
            a as u8,
            b as u8
        );
    }
    println!("outputs:");
    for out in &nand.outputs {
        println!(
            "  {}{} <= {} = {}",
            out.name,
            out.bit,
            name(out.signal),
            value_of(out.signal, &values) as u8
        );
    }
}
