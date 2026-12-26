//! RedForge 核心库。
//!
//! 流水线：源码 → 词法 → 语法(AST) → 编译期 `for` 展开与模块内联 → 语义检查 → 网表 IR
//! → 位级展开 → 标准单元映射 → 布局布线 → `.litematic` / `.schem` 结构导出 → 逐 tick 仿真。
//!
//! Pipeline: lex → parse → compile-time `for` unrolling and module flattening →
//! elaboration → netlist IR → bit-blasting → cell mapping → placement/routing →
//! `.litematic` / `.schem` export → tick-level simulation.

pub mod ast;
pub mod bitblast;
pub mod cells;
pub mod diag;
pub mod elaborate;
pub mod export;
pub mod flatten;
pub mod ir;
pub mod layout;
pub mod lexer;
pub mod map;
pub mod nbt;
pub mod options;
pub mod parser;
pub mod physical;
pub mod project;
pub mod sim;
pub mod unroll;

pub use bitblast::{blast, BitDesign};
pub use cells::{CellDef, CellKind, Library};
pub use diag::{Diag, DiagBag, Level, Span};
pub use elaborate::Elaborator;
pub use export::{export_litematic, export_sponge, ExportError, ExportOptions};
pub use ir::Netlist;
pub use layout::{layout, Layout, Placement, Point};
pub use map::{map, MappedDesign};
pub use project::{FileMap, FileRange, ProjectFile};

/// 一次性完成"源码 → 网表"，方便 CLI 与测试使用。
pub fn compile_source(src: &str, top: Option<&str>) -> (Vec<ast::Module>, Netlist, DiagBag) {
    let mut bag = DiagBag::default();
    let tokens = lexer::lex(src, &mut bag);
    let modules = parser::parse(tokens, &mut bag);
    let mut el = Elaborator::new(&mut bag);
    let net = el.elaborate(&modules, top);
    (modules, net, bag)
}

/// 一次性完成"源码 → 技术映射"，使用内置标准单元库。
///
/// 返回（网表, 位级设计, 映射结果, 诊断）。任一阶段产生错误时，
/// 后续阶段仍以空输入继续，以保证调用方总能拿到诊断信息。
pub fn synthesize(src: &str, top: Option<&str>) -> (Netlist, BitDesign, MappedDesign, DiagBag) {
    let (_, net, mut bag) = compile_source(src, top);
    let design = blast(&net, &mut bag);
    let lib = Library::embedded();
    let style = net.options.style.clone();
    let mapped = map::map_with_style(&design, &lib, style.as_deref(), &mut bag);
    (net, design, mapped, bag)
}

/// 一次完成"源码 → 布局布线"，几何问题以 `E5xxx` 写入诊断。
pub fn synthesize_layout(src: &str, top: Option<&str>) -> (Netlist, MappedDesign, Layout, DiagBag) {
    let (net, design, mapped, mut bag) = synthesize(src, top);
    let lib = Library::embedded();
    let lay = layout(&design, &mapped, &lib, &mut bag);
    layout::report_layout_errors(&lay, &mut bag);
    (net, mapped, lay, bag)
}
