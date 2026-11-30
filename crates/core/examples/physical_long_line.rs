//! 导出一条需要中继器的长线，供 harness 验证信号能走完全程。
//!
//!   cargo run -p redforge-core --example physical_long_line -- long_line.schem

use std::env;
use std::fs;

use redforge_core::physical::route::long_line_demo;
use redforge_core::ExportOptions;

fn main() {
    let out = env::args()
        .nth(1)
        .unwrap_or_else(|| "long_line.schem".to_string());
    let grid = long_line_demo();
    let errors = grid.verify();
    assert!(errors.is_empty(), "long line is invalid: {errors:?}");

    let mut opts = ExportOptions::new("harness_long_line");
    opts.author = "RedForge test harness".to_string();
    opts.description = "Router-built 35-block line with inserted repeaters".to_string();
    let bytes = grid.to_sponge(&opts).expect("export sponge");
    fs::write(&out, bytes).expect("write schematic");
    println!("wrote {out} ({} blocks)", grid.blocks().count());
}
