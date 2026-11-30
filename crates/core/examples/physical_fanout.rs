//! 导出一个驱动点带两个汇点的扇出树，供 harness 验证两个灯同时受控。
//!
//!   cargo run -p redforge-core --example physical_fanout -- fanout.schem

use std::env;
use std::fs;

use redforge_core::physical::route::fanout_demo;
use redforge_core::ExportOptions;

fn main() {
    let out = env::args()
        .nth(1)
        .unwrap_or_else(|| "fanout.schem".to_string());
    let grid = fanout_demo();
    let errors = grid.verify();
    assert!(errors.is_empty(), "fanout tree is invalid: {errors:?}");

    let mut opts = ExportOptions::new("harness_fanout");
    opts.author = "RedForge test harness".to_string();
    opts.description = "One lever driving two lamps through a routed tree".to_string();
    let bytes = grid.to_sponge(&opts).expect("export sponge");
    fs::write(&out, bytes).expect("write schematic");
    println!("wrote {out} ({} blocks)", grid.blocks().count());
}
