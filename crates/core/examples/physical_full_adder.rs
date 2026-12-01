//! 导出 1 位全加器，供 harness 跑完整真值表。
//!
//!   cargo run -p redforge-core --example physical_full_adder -- full_adder.schem

use std::env;
use std::fs;

use redforge_core::physical::adder::full_adder_demo;
use redforge_core::ExportOptions;

fn main() {
    let out = env::args()
        .nth(1)
        .unwrap_or_else(|| "full_adder.schem".to_string());
    let grid = full_adder_demo();
    let errors = grid.verify();
    assert!(errors.is_empty(), "full adder is invalid: {errors:?}");

    let mut opts = ExportOptions::new("harness_full_adder");
    opts.author = "RedForge test harness".to_string();
    opts.description = "Nine routed NAND cells forming a 1-bit full adder".to_string();
    let bytes = grid.to_sponge(&opts).expect("export sponge");
    fs::write(&out, bytes).expect("write schematic");
    println!("wrote {out} ({} blocks)", grid.blocks().count());
}
