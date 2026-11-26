//! 极简 NBT（Named Binary Tag）读写，用于导出 `.litematic`。
//!
//! 只实现导出所需的大端（Java 版）格式，不依赖任何第三方 NBT 库，
//! 也不引用 Litematica 源码（见 `docs/adr/0004-export.md`）。

use std::fmt;

/// NBT 标签。`Compound` 用有序列表保存，保证导出结果可复现。
#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    ByteArray(Vec<u8>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
    List(Vec<Tag>),
    Compound(Vec<(String, Tag)>),
}

impl Tag {
    /// 构造 compound；键必须唯一，重复键会保留第一次出现的值。
    pub fn compound<I, K>(items: I) -> Tag
    where
        I: IntoIterator<Item = (K, Tag)>,
        K: Into<String>,
    {
        let mut out: Vec<(String, Tag)> = Vec::new();
        for (k, v) in items {
            let k = k.into();
            if !out.iter().any(|(existing, _)| *existing == k) {
                out.push((k, v));
            }
        }
        Tag::Compound(out)
    }

    /// 构造 `Region` 等结构需要的三维坐标 compound。
    pub fn vec3(x: i32, y: i32, z: i32) -> Tag {
        Tag::compound([("x", Tag::Int(x)), ("y", Tag::Int(y)), ("z", Tag::Int(z))])
    }

    fn type_id(&self) -> u8 {
        match self {
            Tag::Byte(_) => 1,
            Tag::Short(_) => 2,
            Tag::Int(_) => 3,
            Tag::Long(_) => 4,
            Tag::Float(_) => 5,
            Tag::Double(_) => 6,
            Tag::String(_) => 8,
            Tag::ByteArray(_) => 7,
            Tag::IntArray(_) => 11,
            Tag::LongArray(_) => 12,
            Tag::List(_) => 9,
            Tag::Compound(_) => 10,
        }
    }

    fn write_payload(&self, out: &mut Vec<u8>) {
        match self {
            Tag::Byte(v) => out.push(*v as u8),
            Tag::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
            Tag::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
            Tag::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
            Tag::Float(v) => out.extend_from_slice(&v.to_bits().to_be_bytes()),
            Tag::Double(v) => out.extend_from_slice(&v.to_bits().to_be_bytes()),
            Tag::String(s) => write_string(s, out),
            Tag::ByteArray(items) => {
                out.extend_from_slice(&(items.len() as i32).to_be_bytes());
                out.extend_from_slice(items);
            }
            Tag::IntArray(items) => {
                out.extend_from_slice(&(items.len() as i32).to_be_bytes());
                for v in items {
                    out.extend_from_slice(&v.to_be_bytes());
                }
            }
            Tag::LongArray(items) => {
                out.extend_from_slice(&(items.len() as i32).to_be_bytes());
                for v in items {
                    out.extend_from_slice(&v.to_be_bytes());
                }
            }
            Tag::List(items) => {
                let elem_type = items.first().map(Tag::type_id).unwrap_or(0);
                out.push(elem_type);
                out.extend_from_slice(&(items.len() as i32).to_be_bytes());
                for item in items {
                    item.write_payload(out);
                }
            }
            Tag::Compound(items) => {
                for (name, value) in items {
                    out.push(value.type_id());
                    write_string(name, out);
                    value.write_payload(out);
                }
                out.push(0);
            }
        }
    }
}

fn write_string(s: &str, out: &mut Vec<u8>) {
    let bytes = s.as_bytes();
    out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    out.extend_from_slice(bytes);
}

/// 把根 compound 序列化为 NBT 字节流（不含 gzip）。
pub fn to_bytes(root_name: &str, root: &Tag) -> Vec<u8> {
    assert!(
        matches!(root, Tag::Compound(_)),
        "NBT 根标签必须是 compound"
    );
    let mut out = Vec::new();
    out.push(root.type_id());
    write_string(root_name, &mut out);
    root.write_payload(&mut out);
    out
}

/// NBT 解析错误。
#[derive(Debug, Clone, PartialEq)]
pub struct NbtError(pub String);

impl fmt::Display for NbtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "NBT 错误: {}", self.0)
    }
}

impl std::error::Error for NbtError {}

/// 解析 NBT 字节流，返回（根名称, 根 compound）。
pub fn from_bytes(bytes: &[u8]) -> Result<(String, Tag), NbtError> {
    let mut r = Reader { bytes, pos: 0 };
    let id = r.u8()?;
    if id != 10 {
        return Err(NbtError(format!("根标签必须是 compound，实际是 {id}")));
    }
    let name = r.string()?;
    let tag = r.tag(id)?;
    Ok((name, tag))
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], NbtError> {
        if self.pos + n > self.bytes.len() {
            return Err(NbtError("数据提前结束".into()));
        }
        let s = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, NbtError> {
        Ok(self.take(1)?[0])
    }

    fn i16(&mut self) -> Result<i16, NbtError> {
        Ok(i16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn i32(&mut self) -> Result<i32, NbtError> {
        Ok(i32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn i64(&mut self) -> Result<i64, NbtError> {
        Ok(i64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn f32(&mut self) -> Result<f32, NbtError> {
        Ok(f32::from_bits(u32::from_be_bytes(
            self.take(4)?.try_into().unwrap(),
        )))
    }

    fn f64(&mut self) -> Result<f64, NbtError> {
        Ok(f64::from_bits(u64::from_be_bytes(
            self.take(8)?.try_into().unwrap(),
        )))
    }

    fn string(&mut self) -> Result<String, NbtError> {
        let len = self.i16()?;
        if len < 0 {
            return Err(NbtError("字符串长度为负".into()));
        }
        let bytes = self.take(len as usize)?;
        String::from_utf8(bytes.to_vec()).map_err(|e| NbtError(format!("字符串不是 UTF-8: {e}")))
    }

    fn tag(&mut self, id: u8) -> Result<Tag, NbtError> {
        Ok(match id {
            1 => Tag::Byte(self.u8()? as i8),
            2 => Tag::Short(self.i16()?),
            3 => Tag::Int(self.i32()?),
            4 => Tag::Long(self.i64()?),
            5 => Tag::Float(self.f32()?),
            6 => Tag::Double(self.f64()?),
            7 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(NbtError("ByteArray 长度为负".into()));
                }
                Tag::ByteArray(self.take(len as usize)?.to_vec())
            }
            8 => Tag::String(self.string()?),
            9 => {
                let elem = self.u8()?;
                let len = self.i32()?;
                if len < 0 {
                    return Err(NbtError("List 长度为负".into()));
                }
                let mut items = Vec::with_capacity(len as usize);
                for _ in 0..len {
                    items.push(self.tag(elem)?);
                }
                Tag::List(items)
            }
            10 => {
                let mut items = Vec::new();
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let name = self.string()?;
                    items.push((name, self.tag(t)?));
                }
                Tag::Compound(items)
            }
            11 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(NbtError("IntArray 长度为负".into()));
                }
                let mut items = Vec::with_capacity(len as usize);
                for _ in 0..len {
                    items.push(self.i32()?);
                }
                Tag::IntArray(items)
            }
            12 => {
                let len = self.i32()?;
                if len < 0 {
                    return Err(NbtError("LongArray 长度为负".into()));
                }
                let mut items = Vec::with_capacity(len as usize);
                for _ in 0..len {
                    items.push(self.i64()?);
                }
                Tag::LongArray(items)
            }
            other => return Err(NbtError(format!("未知标签类型 {other}"))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compound_roundtrip_preserves_values_and_order() {
        let root = Tag::compound([
            ("Version", Tag::Int(6)),
            ("Name", Tag::String("红石".into())),
            (
                "Pos",
                Tag::compound([("x", Tag::Int(1)), ("y", Tag::Int(2)), ("z", Tag::Int(-3))]),
            ),
            ("Empty", Tag::List(Vec::new())),
            ("States", Tag::LongArray(vec![1, -1, i64::MAX])),
        ]);

        let bytes = to_bytes("", &root);
        let (name, parsed) = from_bytes(&bytes).expect("parse");
        assert_eq!(name, "");
        assert_eq!(parsed, root);
    }

    #[test]
    fn empty_list_uses_end_type() {
        let root = Tag::compound([("L", Tag::List(Vec::new()))]);
        let bytes = to_bytes("root", &root);
        // 10, "root", 9, 0(元素类型), 0 长度, 0(compound 结束)
        assert_eq!(&bytes[..4], &[10, 0, 4, b'r']);
        assert!(bytes.contains(&0));
        let (_, parsed) = from_bytes(&bytes).expect("parse");
        assert_eq!(parsed, root);
    }

    #[test]
    fn rejects_truncated_input() {
        let root = Tag::compound([("A", Tag::Long(9))]);
        let mut bytes = to_bytes("", &root);
        bytes.pop();
        assert!(from_bytes(&bytes).is_err());
    }
}
