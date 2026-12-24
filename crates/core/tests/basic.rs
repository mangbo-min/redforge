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

#[test]
fn dynamic_packed_bit_read_uses_mux_and_handles_out_of_range() {
    use redforge_core::sim::Simulator;
    let src = "module m(input [7:0] a, input [3:0] i, output y) { assign y = a[i]; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "{:?}", bag.items);
    let mut sim = Simulator::new(&net);
    for (a, idx, want) in [
        (0xA5u128, 0u128, 1u128),
        (0xA5, 2, 1),
        (0xA5, 4, 0),
        (0xA5, 7, 1),
        (0xA5, 8, 0),
        (0xA5, 15, 0),
    ] {
        sim.set_input("a", a);
        sim.set_input("i", idx);
        assert_eq!(sim.outputs()["y"], want, "a={a:#x} i={idx}");
    }
}

#[test]
fn dynamic_packed_bit_write_preserves_other_bits() {
    use redforge_core::sim::Simulator;
    let src = "module m(input [3:0] idx, input d, input [7:0] old, output [7:0] y) { \
               reg [7:0] r; always @(*) { r = old; r[idx] = d; } assign y = r; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    let mut sim = Simulator::new(&net);
    for (idx, d, want) in [
        (0u128, 1u128, 0x01u128),
        (2, 1, 0x04),
        (7, 1, 0x80),
        (2, 0, 0x00),
        (8, 1, 0x00),
        (15, 1, 0x00),
    ] {
        sim.set_input("old", 0);
        sim.set_input("idx", idx);
        sim.set_input("d", d);
        assert_eq!(sim.outputs()["y"], want, "idx={idx} d={d}");
    }
}

#[test]
fn nested_array_element_bit_read_and_dynamic_write() {
    use redforge_core::sim::Simulator;
    let src =
        "module m(input [1:0] wa, input [2:0] wi, input [1:0] ra, input [2:0] ri, output y) { \
               reg [7:0] mem [0:3]; \
               always @(*) { mem[0] = 0; mem[1] = 0; mem[2] = 0; mem[3] = 0; mem[wa][wi] = 1'b1; } \
               assign y = mem[ra][ri]; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "{:?}", bag.items);
    let mut sim = Simulator::new(&net);
    sim.set_input("wa", 2);
    sim.set_input("wi", 5);
    for (ra, ri, want) in [
        (2u128, 5u128, true),
        (2, 4, false),
        (1, 5, false),
        (3, 5, false),
        (2, 7, false),
    ] {
        sim.set_input("ra", ra);
        sim.set_input("ri", ri);
        assert_eq!(sim.outputs()["y"] == 1, want, "ra={ra} ri={ri}");
    }
}

#[test]
fn nested_array_element_slice_write_roundtrips() {
    use redforge_core::sim::Simulator;
    let src = "module m(input [1:0] slot, input [4:0] v, output [4:0] y) { \
               reg [7:0] mem [0:3]; \
               always @(*) { mem[0] = 0; mem[1] = 0; mem[2] = 0; mem[3] = 0; mem[slot][6:2] = v; } \
               assign y = mem[slot][6:2]; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "{:?}", bag.items);
    let mut sim = Simulator::new(&net);
    for (slot, v) in [(0u128, 0x1Bu128), (1, 0x0F), (2, 0x15), (3, 0x1F)] {
        sim.set_input("slot", slot);
        sim.set_input("v", v);
        assert_eq!(sim.outputs()["y"], v, "slot={slot}");
    }
}

#[test]
fn clocked_array_element_bit_write_holds_other_bits() {
    use redforge_core::sim::Simulator;
    let src = "module m(input clk, input we, input [1:0] wa, input [2:0] wi, input [1:0] ra, input [2:0] ri, output y) { \
               reg [7:0] mem [0:3]; \
               always @(posedge clk) { if (we) mem[wa][wi] <= 1'b1; } \
               assign y = mem[ra][ri]; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "{:?}", bag.items);
    let mut sim = Simulator::new(&net);
    sim.set_input("ra", 2);
    sim.set_input("ri", 5);
    sim.set_input("we", 1);
    sim.set_input("wa", 2);
    sim.set_input("wi", 5);
    assert!(sim.tick()["y"] == 1);
    // A later write to another cell must keep (2,5) set and leave (2,4) clear.
    sim.set_input("wa", 2);
    sim.set_input("wi", 4);
    assert!(sim.tick()["y"] == 1);
    sim.set_input("ra", 2);
    sim.set_input("ri", 4);
    assert!(sim.tick()["y"] == 1);
    // Disabled writes hold the array.
    sim.set_input("we", 0);
    sim.set_input("wa", 2);
    sim.set_input("wi", 4);
    assert!(sim.tick()["y"] == 1);
}

#[test]
fn unpacked_wire_array_static_and_dynamic_read() {
    use redforge_core::sim::Simulator;
    let src = "module m(input [1:0] a, input [1:0] b, input [2:0] i, output [1:0] y) { \
               wire [1:0] mem [0:3]; \
               assign mem[0] = a; assign mem[1] = b; assign mem[2] = ~a; assign mem[3] = a ^ b; \
               assign y = mem[i]; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "{:?}", bag.items);
    let mut sim = Simulator::new(&net);
    sim.set_input("a", 1);
    sim.set_input("b", 2);
    for (idx, want) in [(0u128, 1u128), (1, 2), (2, 2), (3, 3), (4, 0), (7, 0)] {
        sim.set_input("i", idx);
        assert_eq!(sim.outputs()["y"], want, "idx={idx}");
    }
}

#[test]
fn unpacked_reg_array_dynamic_write_and_read() {
    use redforge_core::sim::Simulator;
    let src = "module m(input [2:0] wa, input [2:0] ra, input [1:0] d, output [1:0] y) { \
               reg [1:0] mem [0:3]; \
               always @(*) { mem[wa] = d; } \
               assign y = mem[ra]; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "{:?}", bag.items);
    let mut sim = Simulator::new(&net);
    for (wa, ra, want) in [
        (2u128, 2u128, 1u128),
        (2, 0, 0),
        (0, 0, 1),
        (3, 3, 1),
        (4, 4, 0),
        (4, 0, 0),
    ] {
        sim.set_input("wa", wa);
        sim.set_input("ra", ra);
        sim.set_input("d", 1);
        assert_eq!(sim.outputs()["y"], want, "wa={wa} ra={ra}");
    }
}

#[test]
fn clocked_array_memory_writes_selected_element_and_holds() {
    use redforge_core::sim::Simulator;
    let src = "module m(input clk, input we, input [1:0] wa, input [1:0] ra, input [7:0] wd, output [7:0] rd) { \
               reg [7:0] mem [0:3]; \
               always @(posedge clk) { if (we) mem[wa] <= wd; } \
               assign rd = mem[ra]; }";
    let (_, net, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "{:?}", bag.items);
    assert_eq!(net.dff_count(), 1);
    let mut sim = Simulator::new(&net);
    sim.set_input("we", 1);
    sim.set_input("wa", 1);
    sim.set_input("wd", 0x5A);
    sim.set_input("ra", 1);
    assert_eq!(sim.tick()["rd"], 0x5A);
    // Hold when write enable is low, and keep other elements untouched.
    sim.set_input("we", 0);
    sim.set_input("wa", 2);
    sim.set_input("wd", 0xFF);
    sim.set_input("ra", 1);
    assert_eq!(sim.tick()["rd"], 0x5A);
    sim.set_input("ra", 2);
    assert_eq!(sim.tick()["rd"], 0);
    // Out-of-range write is a no-op and must not alias element 1.
    sim.set_input("we", 1);
    sim.set_input("wa", 4);
    sim.set_input("wd", 0xFF);
    sim.set_input("ra", 1);
    assert_eq!(sim.tick()["rd"], 0x5A);
}

#[test]
fn array_out_of_range_constant_warns_and_whole_assignment_errors() {
    let src = "module m(input [1:0] a, output [1:0] y) { wire [1:0] mem [0:3]; assign mem[0] = a; assign y = mem[9]; }";
    let (_, _, bag) = compile_source(src, None);
    assert!(!bag.has_errors(), "{:?}", bag.items);
    assert!(
        bag.items.iter().any(|d| d.code == "W3002"),
        "{:?}",
        bag.items
    );

    let bad = "module m(input [1:0] a, output [1:0] y) { wire [1:0] mem [0:3]; assign mem = a; assign y = a; }";
    let (_, _, bag) = compile_source(bad, None);
    assert!(
        bag.items.iter().any(|d| d.code == "E3013"),
        "{:?}",
        bag.items
    );
}

#[test]
fn oversized_array_reports_e3013_without_panicking() {
    for src in [
        "module m(output y) { reg [7:0] big [0:16]; assign y = 1'b0; }",
        "module m(output y) { reg [7:0] huge [0:4294967295]; assign y = 1'b0; }",
    ] {
        let (_, _, bag) = compile_source(src, None);
        assert!(
            bag.items.iter().any(|d| d.code == "E3013"),
            "{src}: {:?}",
            bag.items
        );
    }
}

#[test]
fn flattened_child_array_is_renamed_and_simulates() {
    use redforge_core::sim::Simulator;
    let src = "module child(input s, input [3:0] d, output [3:0] y) { \
               reg [3:0] mem [0:1]; \
               always @(*) { mem[0] = 4'd0; mem[1] = d; } \
               assign y = mem[s]; } \
               module top(input s, input [3:0] d, output [3:0] y) { \
               cell child u(.s(s), .d(d), .y(y)); }";
    let (_, net, bag) = compile_source(src, Some("top"));
    assert!(!bag.has_errors(), "{:?}", bag.items);
    let mut sim = Simulator::new(&net);
    sim.set_input("d", 0xB);
    sim.set_input("s", 1);
    assert_eq!(sim.outputs()["y"], 0xB);
    sim.set_input("s", 0);
    assert_eq!(sim.outputs()["y"], 0);
}
