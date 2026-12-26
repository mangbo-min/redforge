//! 多文件工程支持。
//!
//! 编译器内部仍然只接受一个源码字符串。这里把工程里的 `.rf` 文件按顺序拼接成
//! 一个编译单元，并记录每个文件在合并源码中的行号范围；诊断行号再通过
//! [`FileMap`] 映射回「文件 + 文件内行号」。这样词法、语法、语义、位级展开和
//! 布局阶段的诊断都能落到具体文件，而不需要给每个 AST 节点加文件号。

use crate::ast::Module;
use crate::bitblast::{blast, BitDesign};
use crate::cells::Library;
use crate::compile_source;
use crate::diag::DiagBag;
use crate::ir::Netlist;
use crate::layout::{layout, report_layout_errors, Layout};
use crate::map::{map_with_style as tech_map, MappedDesign};

/// 工程里的一个源文件。`name` 是给用户看的相对路径，不参与编译语义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFile {
    pub name: String,
    pub source: String,
}

impl ProjectFile {
    pub fn new(name: impl Into<String>, source: impl Into<String>) -> Self {
        ProjectFile {
            name: name.into(),
            source: source.into(),
        }
    }
}

/// 一个文件在合并源码里的 1-based 行号范围（闭区间）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileRange {
    pub first_line: u32,
    pub last_line: u32,
}

/// 合并源码的行号 → 文件映射。
#[derive(Debug, Clone, Default)]
pub struct FileMap {
    files: Vec<(String, FileRange)>,
}

impl FileMap {
    pub fn files(&self) -> impl Iterator<Item = (&str, FileRange)> {
        self.files
            .iter()
            .map(|(name, range)| (name.as_str(), *range))
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// 把合并源码的行号映射为（文件名，文件内行号）。
    pub fn locate(&self, line: u32) -> Option<(&str, u32)> {
        self.files
            .iter()
            .find(|(_, range)| line >= range.first_line && line <= range.last_line)
            .map(|(name, range)| (name.as_str(), line - range.first_line + 1))
    }
}

/// 拼接工程源码，并生成行号映射。
///
/// 每个文件之间只补一个换行，不插入额外空行；文件末尾的换行会被保留，因此
/// 文件内行号和用户编辑器完全一致。空文件也会占一行，避免下一个文件的行号
/// 与前一个文件重叠。
pub fn join(files: &[ProjectFile]) -> (String, FileMap) {
    let mut combined = String::new();
    let mut ranges = Vec::with_capacity(files.len());

    for file in files {
        if !combined.is_empty() && !combined.ends_with('\n') {
            combined.push('\n');
        }
        let first_line = combined.matches('\n').count() as u32 + 1;
        combined.push_str(&file.source);
        if !combined.ends_with('\n') {
            combined.push('\n');
        }

        let newlines = file.source.matches('\n').count() as u32;
        let trailing = u32::from(newlines > 0 && file.source.ends_with('\n'));
        let last_line = first_line + newlines - trailing;
        ranges.push((
            file.name.clone(),
            FileRange {
                first_line,
                last_line,
            },
        ));
    }

    (combined, FileMap { files: ranges })
}

/// 编译整个工程：文件拼接 → 词法/语法 → 语义 → 网表。
pub fn compile(
    files: &[ProjectFile],
    top: Option<&str>,
) -> (Vec<Module>, Netlist, DiagBag, FileMap) {
    if files.is_empty() {
        return (
            Vec::new(),
            Netlist::default(),
            DiagBag::default(),
            FileMap::default(),
        );
    }
    let (source, map) = join(files);
    let (modules, net, bag) = compile_source(&source, top);
    (modules, net, bag, map)
}

/// 工程版技术映射：编译 → 位级展开 → 标准单元映射。
pub fn synthesize(
    files: &[ProjectFile],
    top: Option<&str>,
) -> (Netlist, BitDesign, MappedDesign, DiagBag, FileMap) {
    let (_, net, mut bag, map) = compile(files, top);
    let design = blast(&net, &mut bag);
    let lib = Library::embedded();
    let style = net.options.style.clone();
    let mapped = tech_map(&design, &lib, style.as_deref(), &mut bag);
    (net, design, mapped, bag, map)
}

/// 工程版布局布线：编译 → 映射 → 布局，几何问题以 `E5xxx` 写入诊断。
pub fn synthesize_layout(
    files: &[ProjectFile],
    top: Option<&str>,
) -> (Netlist, MappedDesign, Layout, DiagBag, FileMap) {
    let (net, design, mapped, mut bag, map) = synthesize(files, top);
    let lib = Library::embedded();
    let lay = layout(&design, &mapped, &lib, &mut bag);
    report_layout_errors(&lay, &mut bag);
    (net, mapped, lay, bag, map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_keeps_file_line_numbers() {
        let files = vec![
            ProjectFile::new("a.rf", "module a {\n}\n"),
            ProjectFile::new("b.rf", "module b {\n  // two\n}\n"),
            ProjectFile::new("c.rf", "module c { }"),
        ];
        let (source, map) = join(&files);
        assert_eq!(map.locate(1), Some(("a.rf", 1)));
        assert_eq!(map.locate(3), Some(("b.rf", 1)));
        assert_eq!(map.locate(4), Some(("b.rf", 2)));
        assert_eq!(map.locate(6), Some(("c.rf", 1)));
        assert_eq!(source.lines().count(), 6);
    }

    #[test]
    fn join_handles_missing_trailing_newline() {
        let files = vec![
            ProjectFile::new("a.rf", "module a { }"),
            ProjectFile::new("b.rf", "module b { }"),
        ];
        let (_, map) = join(&files);
        assert_eq!(map.locate(1), Some(("a.rf", 1)));
        assert_eq!(map.locate(2), Some(("b.rf", 1)));
    }

    #[test]
    fn compile_merges_modules_from_separate_files() {
        let files = vec![
            ProjectFile::new(
                "child.rf",
                "module child(input x, output y) { assign y = ~x; }\n",
            ),
            ProjectFile::new(
                "top.rf",
                "module top(input a, output z) { cell child u(.x(a), .y(z)); }\n",
            ),
        ];
        let (modules, net, bag, map) = compile(&files, Some("top"));
        assert!(!bag.has_errors(), "{:?}", bag.items);
        assert_eq!(modules.len(), 2);
        assert_eq!(net.name, "top");
        let top = modules.iter().find(|m| m.name == "top").unwrap();
        assert_eq!(map.locate(top.span.line), Some(("top.rf", 1)));
    }

    #[test]
    fn diagnostics_map_back_to_the_offending_file() {
        let files = vec![
            ProjectFile::new(
                "good.rf",
                "module good(input a, output y) { assign y = a; }\n",
            ),
            ProjectFile::new("bad.rf", "module bad(input a\n{\n}\n"),
        ];
        let (_, _, bag, map) = compile(&files, None);
        assert!(bag.has_errors());
        let diag = bag
            .items
            .iter()
            .find(|d| d.level == crate::diag::Level::Error)
            .unwrap();
        let span = diag.span.unwrap();
        let (file, line) = map.locate(span.line).unwrap();
        assert_eq!(file, "bad.rf");
        assert_eq!(line, 2);
    }

    #[test]
    fn empty_project_compiles_to_an_empty_netlist() {
        let (modules, net, bag, map) = compile(&[], None);
        assert!(modules.is_empty());
        assert!(net.is_empty());
        assert!(!bag.has_errors());
        assert!(map.is_empty());
    }
}
