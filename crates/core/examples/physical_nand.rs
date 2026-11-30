//! 导出「真实单元模板 + 物理路由器」拼出的最小电路 `Y = NAND(A, B)`。
//!
//!   cargo run -p redforge-core --example physical_nand -- nand.schem

use std::env;
use std::fs;

use redforge_core::physical::cells::nand_demo;
use redforge_core::ExportOptions;

fn main() {
    let out = env::args()
        .nth(1)
        .unwrap_or_else(|| "nand.schem".to_string());
    let grid = nand_demo();
    let errors = grid.verify();
    assert!(errors.is_empty(), "NAND demo is invalid: {errors:?}");

    let mut opts = ExportOptions::new("harness_nand");
    opts.author = "RedForge test harness".to_string();
    opts.description =
        "AND cell followed by wall-torch NOT, wired by the physical router".to_string();
    let bytes = grid.to_sponge(&opts).expect("export sponge");
    fs::write(&out, bytes).expect("write schematic");
    println!("wrote {out} ({} blocks)", grid.blocks().count());
}
