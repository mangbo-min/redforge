//! v1.0 前端特性验收：静态 for 展开、组合函数内联、标准单元实例化、@redstone 属性。
//! v1.0 front-end acceptance: compile-time for loops, combinational functions,
//! standard-cell instances and `@redstone(...)` module attributes.

use redforge_core::bitblast::blast;
use redforge_core::cells::Library;
use redforge_core::diag::DiagBag;
use redforge_core::ir::Netlist;
use redforge_core::physical::build::LayoutStrategy;
use redforge_core::physical::build::{lower_to_nand, OutputStyle};
use redforge_core::{compile_source, synthesize};

fn compile_ok(src: &str, top: Option<&str>) -> Netlist {
    let (_, net, bag) = compile_source(src, top);
    assert!(!bag.has_errors(), "unexpected errors: {:?}", bag.items);
    net
}

fn eval_comb(net: &Netlist, inputs: &[bool]) -> Vec<bool> {
    let mut bag = DiagBag::default();
    let design = blast(net, &mut bag);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    let nand = lower_to_nand(&design).expect("lowering must succeed");
    nand.eval(inputs)
}

#[test]
fn module_level_for_generates_inverted_bus() {
    let src = r#"
        module inv4(input [3:0] a, output [3:0] y) {
            genvar i;
            for (i = 0; i < 4; i = i + 1) {
                assign y[i] = ~a[i];
            }
        }
    "#;
    let net = compile_ok(src, None);
    // a = 0b0101 -> y = 0b1010；LSB 在前。
    let out = eval_comb(&net, &[true, false, true, false]);
    assert_eq!(out, vec![false, true, false, true]);
}

#[test]
fn module_level_for_renames_cells_and_wires() {
    let src = r#"
        module gen_buf(input [1:0] a, output [1:0] y) {
            for (integer i = 0; i < 2; i = i + 1) {
                wire t;
                assign t = a[i];
                assign y[i] = t;
            }
        }
    "#;
    let net = compile_ok(src, None);
    assert!(net.gate_count() > 0);
    let out = eval_comb(&net, &[true, false]);
    assert_eq!(out, vec![true, false]);
}

#[test]
fn procedural_for_in_always_block() {
    let src = r#"
        module proc_inv(input [3:0] a, output [3:0] y) {
            reg [3:0] t;
            integer i;
            always @(*) {
                t = a;
                for (i = 0; i < 4; i = i + 1) {
                    t[i] = ~t[i];
                }
                y = t;
            }
        }
    "#;
    let net = compile_ok(src, None);
    let out = eval_comb(&net, &[false, true, true, false]);
    assert_eq!(out, vec![true, false, false, true]);
}

#[test]
fn module_for_expands_instances() {
    let src = r#"
        module inv1(input a, output y) { assign y = ~a; }
        module top(input [1:0] a, output [1:0] y) {
            for (i = 0; i < 2; i = i + 1) {
                cell inv1 u(.a(a[i]), .y(y[i]));
            }
        }
    "#;
    let net = compile_ok(src, Some("top"));
    let out = eval_comb(&net, &[true, false]);
    assert_eq!(out, vec![false, true]);
}

#[test]
fn combinational_function_is_inlined() {
    let src = r#"
        module top(input [3:0] a, input [3:0] b, output [4:0] s) {
            function [4:0] add5(input [3:0] x, input [3:0] y) {
                reg [4:0] tmp;
                tmp = x + y;
                add5 = tmp;
            }
            assign s = add5(a, b);
        }
    "#;
    let net = compile_ok(src, None);
    // 7 + 9 = 16 -> 10000
    let out = eval_comb(&net, &[true, true, true, false, true, false, false, true]);
    assert_eq!(out, vec![false, false, false, false, true]);
}

#[test]
fn function_inside_instance_keeps_local_scope() {
    let src = r#"
        module helper(input [3:0] a, output [3:0] y) {
            function [3:0] inc(input [3:0] v) {
                inc = v + 1;
            }
            assign y = inc(a);
        }
        module top(input [3:0] a, output [3:0] y) {
            cell helper u(.a(a), .y(y));
        }
    "#;
    let net = compile_ok(src, Some("top"));
    let out = eval_comb(&net, &[true, true, false, false]);
    assert_eq!(out, vec![false, false, true, false]);
}

#[test]
fn function_rejects_recursion() {
    let src = r#"
        module top(input a, output y) {
            function f(input x) {
                f = f(x);
            }
            assign y = f(a);
        }
    "#;
    let (_, _, bag) = compile_source(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E3011"),
        "{:?}",
        bag.items
    );
}

#[test]
fn function_rejects_nonblocking_assignment() {
    let src = r#"
        module top(input a, output y) {
            function f(input x) {
                f <= x;
            }
            assign y = f(a);
        }
    "#;
    let (_, _, bag) = compile_source(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E3014"),
        "{:?}",
        bag.items
    );
}

#[test]
fn for_loop_rejects_non_constant_bounds() {
    let src = r#"
        module top(input [3:0] n, output y) {
            wire [3:0] t;
            genvar i;
            for (i = 0; i < n; i = i + 1) {
                assign t[i] = 1'b0;
            }
            assign y = t[0];
        }
    "#;
    let (_, _, bag) = compile_source(src, None);
    assert!(
        bag.items
            .iter()
            .any(|d| d.code == "E2014" || d.code == "E2016"),
        "{:?}",
        bag.items
    );
}

#[test]
fn for_loop_rejects_runaway_iterations() {
    let src = r#"
        module top(output y) {
            genvar i;
            for (i = 0; i < 8; i = i) {
                assign y = 1'b0;
            }
        }
    "#;
    let (_, _, bag) = compile_source(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E2015"),
        "{:?}",
        bag.items
    );
}

#[test]
fn standard_cells_are_instantiated_and_mapped_by_id() {
    let src = r#"
        module top(input a, input b, output y) {
            wire n;
            cell rs_nand2 u1(.a(a), .b(b), .y(n));
            cell rs_not u2(.a(n), .y(y));
        }
    "#;
    let net = compile_ok(src, None);
    assert_eq!(net.gates.len(), 2);
    assert_eq!(net.gates[0].cell.as_deref(), Some("rs_nand2"));
    assert_eq!(net.gates[1].cell.as_deref(), Some("rs_not"));
    // NAND 后取反 => AND
    assert_eq!(eval_comb(&net, &[false, false]), vec![false]);
    assert_eq!(eval_comb(&net, &[false, true]), vec![false]);
    assert_eq!(eval_comb(&net, &[true, false]), vec![false]);
    assert_eq!(eval_comb(&net, &[true, true]), vec![true]);

    let (_, _, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(mapped.cell_of("rs_nand2"), 1);
    assert_eq!(mapped.cell_of("rs_not"), 1);
}

#[test]
fn all_standard_cells_and_mux_are_functional() {
    let src = r#"
        module top(input a, input b, output y_buf, output y_nand, output y_nor, output y_xor, output y_mux) {
            wire ab;
            cell rs_buf b0(.a(a), .y(y_buf));
            cell rs_nand2 n0(.a(a), .b(b), .y(ab));
            cell rs_not n1(.a(ab), .y(y_nand));
            wire o;
            wire oo;
            cell rs_or2 o0(.a(a), .b(b), .y(o));
            cell rs_not o1(.a(o), .y(oo));
            assign y_nor = oo;
            cell rs_xor2 x0(.a(a), .b(b), .y(y_xor));
            cell rs_mux2 m0(.sel(a), .a(b), .b(a), .y(y_mux));
        }
    "#;
    let net = compile_ok(src, None);
    for (a, b) in [(false, false), (false, true), (true, false), (true, true)] {
        let out = eval_comb(&net, &[a, b]);
        assert_eq!(out[0], a, "buf");
        assert_eq!(out[1], a && b, "nand then not");
        assert_eq!(out[2], !(a || b), "nor (sel path)");
        assert_eq!(out[3], a ^ b, "xor");
        assert_eq!(out[4], if a { b } else { a }, "mux");
    }
}

#[test]
fn standard_cell_errors_are_reported() {
    let src = r#"
        module top(input a, output y) {
            cell rs_nand2 u1(.a(a), .y(y));
        }
    "#;
    let (_, _, bag) = compile_source(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E3021"),
        "{:?}",
        bag.items
    );

    let src = r#"
        module top(input a, output y) {
            cell rs_bogus u(.a(a), .y(y));
        }
    "#;
    let (_, _, bag) = compile_source(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E4100"),
        "{:?}",
        bag.items
    );
}

#[test]
fn dff_standard_cell_maps_to_rs_dff() {
    let src = r#"
        module top(input clk, input d, output q) {
            cell rs_dff u(.d(d), .clk(clk), .q(q));
        }
    "#;
    let (_, _, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(mapped.cell_of("rs_dff"), 1);
    assert_eq!(mapped.stats.dff_count, 1);
}

#[test]
fn redstone_attributes_are_parsed_into_netlist_options() {
    let src = r#"
        @redstone(style="compact", output="seven_seg", layout="layered")
        module top(input a, output y) { assign y = ~a; }
    "#;
    let net = compile_ok(src, None);
    assert_eq!(net.options.style.as_deref(), Some("compact"));
    assert_eq!(net.options.output, Some(OutputStyle::SevenSegment));
    assert_eq!(net.options.layout, Some(LayoutStrategy::Layered));
}

#[test]
fn explicit_cell_survives_style_mapping() {
    let src = r#"
        @redstone(style="readable")
        module top(input a, input b, output y) {
            cell rs_nand2 u(.a(a), .b(b), .y(y));
        }
    "#;
    let (_, _, mapped, bag) = synthesize(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    // 显式 rs_nand2 不被 style="readable" 的自动选择替换成别的单元。
    assert_eq!(mapped.cell_of("rs_nand2"), 1);
    let lib = Library::embedded();
    assert!(lib.cell_count() >= 9);
}
