//! M3 导出测试：`.litematic` 结构与内容校验。

use std::io::Read;

use redforge_core::export::DATA_VERSION_1_20;
use redforge_core::nbt::{self, Tag};
use redforge_core::{export_litematic, export_sponge, synthesize_layout, ExportOptions};

fn export(src: &str, name: &str) -> (Vec<u8>, Tag) {
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors(), "errors: {:?}", bag.items);
    let opts = ExportOptions::new(name);
    let gz = export_litematic(&lay, &opts).expect("export");
    assert!(gz.len() > 32);
    assert_eq!(&gz[..2], &[0x1f, 0x8b], "不是 gzip 流");

    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_end(&mut raw)
        .expect("gunzip");
    let (root_name, root) = nbt::from_bytes(&raw).expect("parse nbt");
    assert_eq!(root_name, "");
    (gz, root)
}

fn get<'a>(tag: &'a Tag, key: &str) -> &'a Tag {
    match tag {
        Tag::Compound(items) => {
            &items
                .iter()
                .find(|(k, _)| k == key)
                .unwrap_or_else(|| panic!("缺少字段 {key}"))
                .1
        }
        other => panic!("不是 compound: {other:?}"),
    }
}

fn as_i32(tag: &Tag) -> i32 {
    match tag {
        Tag::Int(v) => *v,
        other => panic!("不是 Int: {other:?}"),
    }
}

#[test]
fn adder8_litematic_has_valid_metadata_and_palette() {
    let src = include_str!("../../../examples/adder8.rf");
    let (raw, root) = export(src, "adder8");
    assert!(!raw.is_empty());

    assert_eq!(
        as_i32(get(&root, "MinecraftDataVersion")),
        DATA_VERSION_1_20
    );
    assert_eq!(as_i32(get(&root, "Version")), 6);
    assert_eq!(as_i32(get(&root, "SubVersion")), 1);

    let meta = get(&root, "Metadata");
    assert_eq!(as_i32(get(meta, "RegionCount")), 1);
    assert!(matches!(get(meta, "Name"), Tag::String(s) if s == "adder8"));
    let enclose = get(meta, "EnclosingSize");

    let regions = get(&root, "Regions");
    let region = get(regions, "main");
    let size = get(region, "Size");
    let (sx, sy, sz) = (
        as_i32(get(size, "x")),
        as_i32(get(size, "y")),
        as_i32(get(size, "z")),
    );
    assert!(sx > 1 && sy > 2 && sz > 1);
    assert_eq!(as_i32(get(enclose, "x")), sx);
    assert_eq!(as_i32(get(enclose, "y")), sy);
    assert_eq!(as_i32(get(enclose, "z")), sz);

    let palette = match get(region, "BlockStatePalette") {
        Tag::List(items) => items,
        other => panic!("palette 不是 list: {other:?}"),
    };
    assert!(palette.len() >= 2);
    let names: Vec<&str> = palette
        .iter()
        .map(|p| match get(p, "Name") {
            Tag::String(s) => s.as_str(),
            _ => panic!("Name 不是字符串"),
        })
        .collect();
    assert_eq!(names[0], "minecraft:air");
    assert!(names.contains(&"minecraft:stone"));
    assert!(names.iter().any(|n| n.ends_with("_concrete")));

    // 中继器必须真的出现在网格里（曾经被同位置线网挡住），且属性完整。
    let repeater_ids: Vec<usize> = names
        .iter()
        .enumerate()
        .filter(|(_, n)| **n == "minecraft:repeater")
        .map(|(i, _)| i)
        .collect();
    assert!(!repeater_ids.is_empty(), "palette 缺少中继器");
    for &id in &repeater_ids {
        let props = get(&palette[id], "Properties");
        for key in ["delay", "facing", "locked", "powered"] {
            assert!(
                matches!(get(props, key), Tag::String(_)),
                "中继器缺少属性 {key}"
            );
        }
    }

    let states = match get(region, "BlockStates") {
        Tag::LongArray(v) => v,
        other => panic!("BlockStates 不是 long[]: {other:?}"),
    };
    let volume = (sx * sy * sz) as usize;
    let bits = if palette.len() <= 1 {
        2
    } else {
        ((64 - ((palette.len() as u64 - 1).leading_zeros())) as usize).max(2)
    };
    assert_eq!(states.len(), (volume * bits).div_ceil(64));

    // 逐项解码，确认所有索引都落在调色板内，且底层是石头基板。
    let mask = (1u64 << bits) - 1;
    let mut non_air = 0usize;
    let mut repeater_count = 0usize;
    for i in 0..volume {
        let start = i * bits;
        let slot = start / 64;
        let off = start % 64;
        let mut v = (states[slot] as u64) >> off;
        if off + bits > 64 {
            v |= (states[slot + 1] as u64) << (64 - off);
        }
        let id = (v & mask) as usize;
        assert!(id < palette.len(), "索引 {id} 超出调色板");
        if id != 0 {
            non_air += 1;
        }
        if repeater_ids.contains(&id) {
            repeater_count += 1;
        }
        if i < (sx * sz) as usize {
            // y=0 的整层。
            assert_ne!(id, 0, "基板缺块");
        }
    }
    assert_eq!(as_i32(get(meta, "TotalBlocks")) as usize, non_air);
    assert!(non_air > (sx * sz) as usize);

    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors());
    let expected: usize = lay.nets.iter().map(|n| n.repeaters.len()).sum();
    assert!(expected > 0);
    assert_eq!(repeater_count, expected, "导出的中继器数量与布局不一致");
}

#[test]
fn seven_seg_export_is_deterministic() {
    let src = include_str!("../../../examples/seven_seg.rf");
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors());
    let mut opts = ExportOptions::new("seven_seg");
    opts.time_millis = Some(0);
    let a = export_litematic(&lay, &opts).expect("export a");
    let b = export_litematic(&lay, &opts).expect("export b");
    assert_eq!(a, b);
}

#[test]
fn export_refuses_invalid_layout() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, _, mut lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors());
    lay.placements[0].pos = lay.placements[1].pos;
    let err = export_litematic(&lay, &ExportOptions::new("bad")).unwrap_err();
    assert!(matches!(err, redforge_core::ExportError::InvalidLayout(_)));
    let err = export_sponge(&lay, &ExportOptions::new("bad")).unwrap_err();
    assert!(matches!(err, redforge_core::ExportError::InvalidLayout(_)));
}

fn as_i16(tag: &Tag) -> i16 {
    match tag {
        Tag::Short(v) => *v,
        other => panic!("不是 Short: {other:?}"),
    }
}

fn parse_sponge(gz: &[u8]) -> Tag {
    let mut raw = Vec::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_end(&mut raw)
        .expect("gunzip");
    let (_, root) = nbt::from_bytes(&raw).expect("parse nbt");
    get(&root, "Schematic").clone()
}

fn decode_varints(bytes: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut value = 0u32;
    let mut shift = 0;
    for &b in bytes {
        value |= ((b & 0x7f) as u32) << shift;
        if b & 0x80 == 0 {
            out.push(value);
            value = 0;
            shift = 0;
        } else {
            shift += 7;
        }
    }
    assert_eq!(shift, 0, "varint 流以不完整的分组结束");
    out
}

#[test]
fn adder8_sponge_has_valid_structure() {
    let src = include_str!("../../../examples/adder8.rf");
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors());

    let mut opts = ExportOptions::new("adder8");
    opts.time_millis = Some(0);
    let gz = export_sponge(&lay, &opts).expect("export schem");
    assert_eq!(&gz[..2], &[0x1f, 0x8b]);

    let sch = parse_sponge(&gz);
    assert_eq!(as_i32(get(&sch, "Version")), 3);
    assert_eq!(as_i32(get(&sch, "DataVersion")), DATA_VERSION_1_20);
    let (w, h, l) = (
        as_i16(get(&sch, "Width")) as usize,
        as_i16(get(&sch, "Height")) as usize,
        as_i16(get(&sch, "Length")) as usize,
    );
    assert!(w > 1 && h > 2 && l > 1);

    let blocks = get(&sch, "Blocks");
    let palette = match get(blocks, "Palette") {
        Tag::Compound(items) => items,
        other => panic!("Sponge palette 不是 compound: {other:?}"),
    };
    assert!(palette.len() >= 2);
    assert!(palette
        .iter()
        .any(|(k, v)| k == "minecraft:air" && matches!(v, Tag::Int(0))));

    let data = match get(blocks, "Data") {
        Tag::ByteArray(v) => v,
        other => panic!("Data 不是 byte[]: {other:?}"),
    };
    let ids = decode_varints(data);
    assert_eq!(ids.len(), w * h * l);
    assert!(ids.iter().all(|&id| (id as usize) < palette.len()));

    // 底层（y=0）应铺满石头。
    let air = match palette
        .iter()
        .find(|(k, _)| k == "minecraft:air")
        .map(|(_, v)| v)
    {
        Some(Tag::Int(v)) => *v,
        _ => unreachable!(),
    };
    assert!(ids[..w * l].iter().all(|&id| id as i32 != air));
    assert!(ids.iter().filter(|&&id| id as i32 != air).count() > w * l);
}

#[test]
fn sponge_export_is_deterministic() {
    let src = include_str!("../../../examples/password_lock.rf");
    let (_, _, lay, bag) = synthesize_layout(src, None);
    assert!(!bag.has_errors());
    let mut opts = ExportOptions::new("password_lock");
    opts.time_millis = Some(0);
    let a = export_sponge(&lay, &opts).expect("export a");
    let b = export_sponge(&lay, &opts).expect("export b");
    assert_eq!(a, b);
}
