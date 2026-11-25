//! M2-c 布局与布线测试。

use redforge_core::layout::{LayoutError, PlacementKind};
use redforge_core::synthesize_layout;

#[test]
fn adder8_layout_is_geometrically_clean() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, mapped, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(bag.warning_count(), 0, "warnings: {:?}", bag.items);

    assert_eq!(lay.stats.cell_count, mapped.stats.cell_count);
    assert_eq!(lay.verify(), Vec::new());
    assert!(lay.stats.net_count > 0);
    assert!(lay.stats.wire_blocks > 0);
    assert!(lay.stats.size[0] > 1 && lay.stats.size[1] > 1 && lay.stats.size[2] > 1);
    // 输出端口在布局最右侧，必然拉出长线并触发中继器插入。
    assert!(lay.stats.repeater_count > 0);
    assert!(lay.stats.layers >= 1);
}

#[test]
fn seven_seg_layout_is_clean() {
    let src = include_str!("../../../examples/seven_seg.rf");
    let (_, mapped, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(lay.stats.cell_count, mapped.stats.cell_count);
    assert_eq!(lay.verify(), Vec::new());
    assert!(lay.stats.wire_blocks > 0);
}

#[test]
fn password_lock_layout_places_dffs() {
    let src = include_str!("../../../examples/password_lock.rf");
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(lay.verify(), Vec::new());
    let dffs = lay
        .placements
        .iter()
        .filter(|p| p.kind == PlacementKind::Cell && p.cell == "rs_dff")
        .count();
    assert_eq!(dffs, 2);
}

#[test]
fn every_cell_input_pin_is_covered_by_a_net() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);

    let mut sinks = std::collections::HashSet::new();
    for net in &lay.nets {
        sinks.extend(net.sinks.iter().copied());
    }
    for p in &lay.placements {
        for pin in &p.input_pins {
            assert!(
                sinks.contains(&pin.point),
                "引脚 {}.{} 在 {} 未被网络覆盖",
                p.name,
                pin.port,
                pin.point
            );
        }
    }
}

#[test]
fn ports_and_constants_are_placed() {
    // 常量输出：必须生成常量源放置，且输出端口有网络覆盖。
    let src = "module m(input a, output one, output two) { \
               assign one = 1'b1; assign two = 2'd2; }";
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    assert_eq!(lay.verify(), Vec::new());

    let consts = lay
        .placements
        .iter()
        .filter(|p| matches!(p.kind, PlacementKind::Constant(_)))
        .count();
    assert!(consts >= 2, "consts: {}", consts);
    assert!(lay
        .placements
        .iter()
        .any(|p| p.kind == PlacementKind::Input));
    assert!(
        lay.placements
            .iter()
            .filter(|p| p.kind == PlacementKind::Output)
            .count()
            >= 2
    );
}

#[test]
fn layer_sharing_keeps_stack_shallow() {
    let src = include_str!("../../../examples/seven_seg.rf");
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    let net_count = lay.stats.net_count as u32;
    assert!(lay.stats.layers >= 1);
    // 单网络独占一层是上界；共享应当显著降低层数。
    assert!(
        lay.stats.layers < net_count,
        "layers={} nets={}",
        lay.stats.layers,
        net_count
    );
}

#[test]
fn verifier_detects_overlapping_placements() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, _, mut lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);

    let cells: Vec<usize> = lay
        .placements
        .iter()
        .enumerate()
        .filter(|(_, p)| p.kind == PlacementKind::Cell)
        .map(|(i, _)| i)
        .collect();
    assert!(cells.len() >= 2);
    let (a, b) = (cells[0], cells[1]);
    lay.placements[b].pos = lay.placements[a].pos;
    let errors = lay.verify();
    assert!(
        errors.iter().any(|e| matches!(e, LayoutError::Overlap(_))),
        "errors: {:?}",
        errors
    );
}

#[test]
fn long_nets_get_repeaters_on_the_right_axis() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);

    let mut checked = false;
    for net in &lay.nets {
        for r in &net.repeaters {
            assert_eq!(r.net, net.id);
            // 主干沿 x，分支沿 y，竖直引出（z）不插中继器。
            assert!(matches!(
                r.axis,
                redforge_core::layout::Axis::X | redforge_core::layout::Axis::Y
            ));
            checked = true;
        }
    }
    assert!(checked, "没有任何中继器被插入");
}
