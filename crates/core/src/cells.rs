//! 标准单元库。
//!
//! 单元以 JSON 描述，内置一份 MVP 库；后续可替换为社区优化库或用户自定义库。
//! 字段含义见方案书 10.2 节。

use std::collections::BTreeMap;

use serde::Deserialize;

/// 单元的逻辑类型。映射器按类型选单元，不按 ID 选。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CellKind {
    Not,
    Buf,
    And2,
    Or2,
    Xor2,
    Nand2,
    Nor2,
    Mux2,
    Dff,
}

impl CellKind {
    pub fn as_str(self) -> &'static str {
        match self {
            CellKind::Not => "not",
            CellKind::Buf => "buf",
            CellKind::And2 => "and2",
            CellKind::Or2 => "or2",
            CellKind::Xor2 => "xor2",
            CellKind::Nand2 => "nand2",
            CellKind::Nor2 => "nor2",
            CellKind::Mux2 => "mux2",
            CellKind::Dff => "dff",
        }
    }

    /// 该类型允许的输入端口数量。
    fn arity(self) -> (usize, usize) {
        match self {
            CellKind::Not | CellKind::Buf => (1, 1),
            CellKind::And2 | CellKind::Or2 | CellKind::Xor2 | CellKind::Nand2 | CellKind::Nor2 => {
                (2, 2)
            }
            CellKind::Mux2 => (3, 3),
            CellKind::Dff => (2, 3),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct CellDef {
    pub id: String,
    pub kind: CellKind,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    #[serde(default = "default_delay")]
    pub delay: u32,
    #[serde(default = "default_footprint")]
    pub footprint: [u32; 3],
    #[serde(default)]
    pub area: u32,
    #[serde(default)]
    pub styles: Vec<String>,
}

fn default_delay() -> u32 {
    1
}

fn default_footprint() -> [u32; 3] {
    [1, 1, 1]
}

impl CellDef {
    /// 体积：优先用显式 area，否则由 footprint 计算。
    pub fn volume(&self) -> u32 {
        if self.area > 0 {
            self.area
        } else {
            self.footprint[0] * self.footprint[1] * self.footprint[2]
        }
    }

    /// 该单元是否支持指定布局风格。
    pub fn supports_style(&self, style: &str) -> bool {
        self.styles.iter().any(|s| s == style)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LibraryFile {
    pub name: String,
    pub version: String,
    pub cells: Vec<CellDef>,
}

#[derive(Debug, Clone)]
pub struct Library {
    pub name: String,
    pub version: String,
    pub cells: Vec<CellDef>,
    by_kind: BTreeMap<CellKind, usize>,
}

impl Library {
    /// 内置 MVP 单元库。
    pub fn embedded() -> Self {
        let text = include_str!("../cells/standard.json");
        Self::from_json(text).expect("内置单元库 JSON 必须合法")
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let file: LibraryFile =
            serde_json::from_str(text).map_err(|e| format!("单元库 JSON 解析失败: {}", e))?;
        Self::from_file(file)
    }

    pub fn from_file(file: LibraryFile) -> Result<Self, String> {
        if file.cells.is_empty() {
            return Err("单元库为空".to_string());
        }
        let mut by_kind = BTreeMap::new();
        let mut seen = std::collections::HashSet::new();
        for (i, c) in file.cells.iter().enumerate() {
            if !seen.insert(c.id.clone()) {
                return Err(format!("单元 ID 重复: {}", c.id));
            }
            let (lo, hi) = c.kind.arity();
            if c.inputs.len() < lo || c.inputs.len() > hi {
                return Err(format!(
                    "单元 {} 的输入端口数量 {} 不匹配类型 {}",
                    c.id,
                    c.inputs.len(),
                    c.kind.as_str()
                ));
            }
            if c.outputs.len() != 1 {
                return Err(format!("单元 {} 必须恰好有 1 个输出", c.id));
            }
            by_kind.entry(c.kind).or_insert(i);
        }
        Ok(Library {
            name: file.name,
            version: file.version,
            cells: file.cells,
            by_kind,
        })
    }

    pub fn pick(&self, kind: CellKind) -> Option<&CellDef> {
        self.by_kind.get(&kind).map(|i| &self.cells[*i])
    }

    pub fn pick_style(&self, kind: CellKind, style: &str) -> Option<&CellDef> {
        self.cells
            .iter()
            .find(|c| c.kind == kind && c.supports_style(style))
            .or_else(|| self.pick(kind))
    }

    pub fn cell_count(&self) -> usize {
        self.cells.len()
    }

    pub fn kinds(&self) -> impl Iterator<Item = &CellDef> {
        self.cells.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_library_loads() {
        let lib = Library::embedded();
        assert_eq!(lib.cell_count(), 9);
        for k in [
            CellKind::Not,
            CellKind::And2,
            CellKind::Or2,
            CellKind::Xor2,
            CellKind::Mux2,
            CellKind::Dff,
        ] {
            assert!(lib.pick(k).is_some(), "缺少 {}", k.as_str());
        }
    }

    #[test]
    fn rejects_duplicate_ids() {
        let text = r#"{"name":"x","version":"1","cells":[
            {"id":"a","kind":"not","inputs":["a"],"outputs":["y"]},
            {"id":"a","kind":"buf","inputs":["a"],"outputs":["y"]}
        ]}"#;
        assert!(Library::from_json(text).is_err());
    }

    #[test]
    fn rejects_wrong_arity() {
        let text = r#"{"name":"x","version":"1","cells":[
            {"id":"a","kind":"and2","inputs":["a"],"outputs":["y"]}
        ]}"#;
        assert!(Library::from_json(text).is_err());
    }

    #[test]
    fn volume_uses_area_or_footprint() {
        let lib = Library::embedded();
        let n = lib.pick(CellKind::Not).unwrap();
        assert_eq!(n.volume(), 1);
        let d = lib.pick(CellKind::Dff).unwrap();
        assert_eq!(d.volume(), 30);
    }
}
