//! 导出单个 NAND 标准单元（新模板）供 harness 验证真值表。
//!
//!   cargo run -p redforge-core --example physical_nand_cell -- nand_cell.schem

use std::env;
use std::fs;

use redforge_core::physical::cells::CellTemplate;
use redforge_core::physical::{BlockPos, PhysicalBlock, PhysicalGrid};
use redforge_core::ExportOptions;

fn main() {
    let out = env::args()
        .nth(1)
        .unwrap_or_else(|| "nand_cell.schem".to_string());

    let mut grid = PhysicalGrid::new();
    grid.fill_floor(0, 30, 20);
    let cell = CellTemplate::nand().stamp(&mut grid, (10, 8));
    let (ax, az) = cell.input("a");
    let (bx, bz) = cell.input("b");
    let (ox, oz) = cell.output;
    grid.set(
        BlockPos::new(ax - 1, 1, az),
        PhysicalBlock::Lever { powered: false },
    );
    grid.set(
        BlockPos::new(bx - 1, 1, bz),
        PhysicalBlock::Lever { powered: false },
    );
    grid.set(
        BlockPos::new(ox + 1, 1, oz),
        PhysicalBlock::RedstoneLamp { lit: false },
    );
    grid.refresh_dust_shapes();
    let errors = grid.verify();
    assert!(errors.is_empty(), "NAND cell is invalid: {errors:?}");

    let mut opts = ExportOptions::new("harness_nand_cell");
    opts.author = "RedForge test harness".to_string();
    opts.description = "Single NAND cell template with levers and a lamp".to_string();
    let bytes = grid.to_sponge(&opts).expect("export sponge");
    fs::write(&out, bytes).expect("write schematic");
    println!(
        "wrote {out} ({} blocks) inputs {a:?} {b:?} output {o:?}",
        grid.blocks().count(),
        a = (ax - 1, az),
        b = (bx - 1, bz),
        o = (ox + 1, oz)
    );
}
