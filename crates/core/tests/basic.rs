use redforge_core::compile_source;

fn port_width(net: &redforge_core::Netlist, name: &str) -> usize {
    net.ports
        .iter()
        .find(|p| p.name == name)
        .map(|p| p.width)
        .unwrap_or(0)
}

#[test]
fn adder8_compiles_cleanly() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "warnings: {:?}", bag.items);
    assert_eq!(net.input_count(), 3);
    assert_eq!(net.output_count(), 2);
    assert_eq!(port_width(&net, "sum"), 8);
    assert_eq!(port_width(&net, "cout"), 1);
    assert!(net.gate_count() > 0);
    assert!(net.depth() > 0);
}

#[test]
fn seven_seg_case_lowers_to_mux_chain() {
    let src = include_str!("../../../examples/seven_seg.rf");
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(port_width(&net, "seg"), 7);
    let hist = net.op_histogram();
    assert!(
        hist.get("eq").copied().unwrap_or(0) >= 9,
        "hist: {:?}",
        hist
    );
    assert!(
        hist.get("mux").copied().unwrap_or(0) >= 9,
        "hist: {:?}",
        hist
    );
}

#[test]
fn password_lock_infers_dff_with_reset() {
    let src = include_str!("../../../examples/password_lock.rf");
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(net.dff_count(), 1);
    assert!(net
        .gates
        .iter()
        .any(|g| g.op == redforge_core::ir::Op::Dff && g.reset.is_some()));
    assert_eq!(port_width(&net, "unlock"), 1);
}

#[test]
fn undefined_signal_is_reported() {
    let src = "module m(input a, output y) { assign y = missing; }";
    let (_, _, bag) = compile_source(src, None);
    assert!(bag.has_errors());
    assert!(
        bag.items.iter().any(|d| d.code == "E3005"),
        "{:?}",
        bag.items
    );
}

#[test]
fn width_truncation_warns() {
    let src = "module m(input [7:0] a, output [3:0] y) { assign y = a; }";
    let (_, _, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert!(
        bag.items.iter().any(|d| d.code == "W3101"),
        "{:?}",
        bag.items
    );
}

#[test]
fn duplicate_port_is_reported() {
    let src = "module m(input a, input a, output y) { assign y = a; }";
    let (_, _, bag) = compile_source(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E3001"),
        "{:?}",
        bag.items
    );
}

#[test]
fn constant_assignment_needs_no_gates() {
    let src = "module m(output [1:0] y) { assign y = 2'd3; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(net.gate_count(), 0);
}

#[test]
fn word_operators_compile_like_symbols() {
    let src = "module m(input a, input b, output y) { assign y = a and not b or a xor b; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "{:?}", bag.items);
    assert!(net.gate_count() > 0);
}

#[test]
fn sensitivity_list_accepts_or_keyword() {
    let src = "module m(input clk, input rst, output q) { reg r; \
               always @(posedge clk or negedge rst) { if (!rst) r <= 1'b0; else r <= 1'b1; } \
               assign q = r; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(net.dff_count(), 1);
}

#[test]
fn beginner_examples_compile_cleanly() {
    for src in [
        include_str!("../../../examples/majority3.rf"),
        include_str!("../../../examples/mux1.rf"),
    ] {
        let (_, net, bag) = compile_source(src, None);
        assert!(!bag.has_errors(), "errors: {:?}", bag.items);
        assert_eq!(bag.warning_count(), 0, "warnings: {:?}", bag.items);
        assert!(net.gate_count() > 0);
    }
}

#[test]
fn seven_seg_kit_compiles_cleanly() {
    let src = include_str!("../../../examples/seven_seg_kit.rf");
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "warnings: {:?}", bag.items);
    assert_eq!(net.gate_count(), 0, "kit is pure wiring");
}

#[test]
fn out_of_range_index_warns() {
    let src = "module m(input [3:0] a, output y) { assign y = a[9]; }";
    let (_, _, bag) = compile_source(src, None);
    assert!(
        bag.items.iter().any(|d| d.code == "W3002"),
        "{:?}",
        bag.items
    );
}

#[test]
fn sequential_without_reset_has_no_reset_field() {
    let src = "module m(input clk, input d, output q) { reg r; always @(posedge clk) { r <= d; } assign q = r; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(net.dff_count(), 1);
    assert!(net
        .gates
        .iter()
        .filter(|g| g.op == redforge_core::ir::Op::Dff)
        .all(|g| g.reset.is_none()));
}

#[test]
fn partial_reg_assignment_is_supported() {
    let src = "module m(input clk, input [7:0] d, output [7:0] q) { reg [7:0] r; always @(posedge clk) { r[3:0] <= d[3:0]; } assign q = r; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(net.dff_count(), 1);
    assert_eq!(port_width(&net, "q"), 8);
}

#[test]
fn concat_and_slice_assignment_roundtrip() {
    let src = "module m(input [3:0] a, input [3:0] b, output [7:0] y) { wire [7:0] t; assign t = {a, b}; assign y = t; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(port_width(&net, "y"), 8);
    assert!(net.gate_count() >= 1);
}

#[test]
fn multiple_modules_can_select_top() {
    let src = "module a(input x, output y) { assign y = x; } module b(input p, output q) { assign q = p; }";
    let (mods, net, bag) = compile_source(src, Some("b"));
    assert_eq!(mods.len(), 2);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(net.name, "b");
}
