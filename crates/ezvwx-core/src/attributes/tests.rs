use super::*;

fn record(ty: u8, size: usize, key: u32) -> Vec<u8> {
    let mut r = vec![0; size];
    r[..8].copy_from_slice(&(size as u64).to_le_bytes());
    r[0x19] = ty;
    r[0x1a..0x1e].copy_from_slice(&key.to_le_bytes());
    r
}

fn book(records: &[Vec<u8>]) -> StyleBook {
    let compressed = snap::raw::Encoder::new()
        .compress_vec(&records.concat())
        .unwrap();
    let mut data = vec![0; 0x98];
    data[..4].copy_from_slice(&4u32.to_be_bytes());
    data[8..12].copy_from_slice(&0x94u32.to_be_bytes());
    data[0x0e..0x16].copy_from_slice(b"VW27.0.6");
    data[0x3a..0x45].copy_from_slice(b"VectorWorks");
    data[0x94..].copy_from_slice(&4u32.to_le_bytes());
    data.extend((compressed.len() as u32).to_le_bytes());
    data.extend(compressed);
    let size = data.len() as u32;
    data[0x54..0x58].copy_from_slice(&size.to_be_bytes());
    StyleBook::read(&IndexedFile::parse(&data).unwrap())
}

fn class() -> Vec<u8> {
    let mut c = record(94, 0xb8, 42);
    c[0x52..0x5a].copy_from_slice(&[1, 1, 2, 1, 3, 1, 4, 1]);
    c[0x5a..0x5e].copy_from_slice(&(-9i32).to_le_bytes());
    c[0x5e..0x60].copy_from_slice(&[10, 127]);
    c[0x60..0x64].copy_from_slice(&(-18i32).to_le_bytes());
    c[0x65..0x67].copy_from_slice(&[70, 30]);
    c
}

fn drawable(mask: u16) -> Vec<u8> {
    let mut r = record(3, 0x88, 0);
    r[0x24..0x26].copy_from_slice(&mask.to_le_bytes());
    r[0x50] = 2;
    r[0x54..0x56].copy_from_slice(&[5, 248]);
    r[0x56..0x60].copy_from_slice(&[5, 1, 6, 1, 7, 1, 8, 1, 40, 80]);
    r[0x64] = 1;
    r
}

#[test]
fn fields_inherit_independently_and_keep_the_original_mask_and_values() {
    let b = book(&[class()]);
    let get = |bits| b.decode(&drawable(bits), 42).unwrap();
    let original = Style {
        line_style: 2,
        line_weight_mils: 5,
        fill_fore: 261,
        fill_back: 262,
        pen_fore: 263,
        pen_back: 264,
        fill_pattern: 1,
        fill_opacity: 40,
        pen_opacity: 80,
    };
    let source = Style {
        line_style: -9,
        line_weight_mils: 10,
        fill_fore: 257,
        fill_back: 258,
        pen_fore: 259,
        pen_back: 260,
        fill_pattern: -18,
        fill_opacity: 70,
        pen_opacity: 30,
    };
    assert_eq!(b.classes[&42], source);
    assert_eq!(get(0).effective, original);
    let all = get(0xffff);
    assert_eq!(all.local, original);
    assert_eq!(all.effective, source);
    assert_eq!(all.by_class, 0xffff);
    assert_eq!(all.other_flags(), !BY_CLASS_MASK);
    assert_eq!(all.unresolved, 0);
    assert_eq!(source.fill_id(), Some(18));
    assert_eq!(source.line_type_id(), Some(9));
    assert_eq!(source.line_weight_mm(), 0.254);
    for (bits, expected) in [
        (
            0x8,
            Style {
                line_weight_mils: 10,
                ..original
            },
        ),
        (
            0x10,
            Style {
                pen_fore: 259,
                pen_back: 260,
                ..original
            },
        ),
        (
            0x20,
            Style {
                line_style: -9,
                ..original
            },
        ),
        (
            0x40,
            Style {
                fill_fore: 257,
                fill_back: 258,
                ..original
            },
        ),
        (
            0x80,
            Style {
                fill_pattern: -18,
                ..original
            },
        ),
        (
            0x300,
            Style {
                fill_opacity: 70,
                pen_opacity: 30,
                ..original
            },
        ),
    ] {
        let attrs = get(bits);
        assert_eq!(attrs.local, original);
        assert_eq!(attrs.effective, expected);
        assert_eq!(attrs.unresolved, 0);
    }
}

#[test]
fn unresolved_class_and_partial_opacity_do_not_fabricate_values() {
    let b = book(&[class()]);
    let missing = b.decode(&drawable(0x8038), 43).unwrap();
    assert_eq!(missing.effective, missing.local);
    assert_eq!(missing.unresolved, 0x38);
    for bit in [0x100, 0x200] {
        let value = b.decode(&drawable(bit | 0x08), 42).unwrap();
        assert_eq!(value.unresolved, bit);
        assert_eq!(value.effective.line_weight_mils, 10);
        assert_eq!(value.effective.pen_opacity, 80);
        assert_eq!(value.effective.fill_opacity, 40);
    }
    assert!(b.decode(&drawable(0)[..0x67], 42).is_none());
    let mut r = drawable(0);
    r[0x64..0x68].copy_from_slice(&i32::MIN.to_le_bytes());
    assert_eq!(b.decode(&r, 42).unwrap().local.fill_id(), Some(1 << 31));
}

fn color_record() -> Vec<u8> {
    let mut b = record(76, 0xa2, 0);
    b[0x50..0x5c].copy_from_slice(b"TDMD\x05\x00NDCD\x0a\x00");
    let mut add = |key: u16, tag: u16, values: &[u8]| {
        let start = (b.len() - 0x60) as u32;
        let field = 0x60 + 6 * (key as usize - 1);
        b[field..field + 2].copy_from_slice(&key.to_le_bytes());
        b[field + 2..field + 6].copy_from_slice(&start.to_le_bytes());
        b.extend(tag.to_le_bytes());
        let n = values.len() / if tag == 1 { 1 } else { 4 };
        b.extend((n as u32).to_le_bytes());
        b.extend(values);
    };
    add(1, 8, &2u32.to_le_bytes());
    // The first colour is red, the second 50% grey. The third slot is unused.
    for (index, (first, second)) in [(0f32, 0f32), (1., 0.), (1., 0.), (0., 0.5)]
        .into_iter()
        .enumerate()
    {
        add(
            index as u16 + 2,
            8,
            &[
                first.to_le_bytes(),
                second.to_le_bytes(),
                f32::NAN.to_le_bytes(),
            ]
            .concat(),
        );
    }
    add(6, 1, &[1, 1, 0]);
    add(7, 8, &[0u32.to_le_bytes(), 4u32.to_le_bytes()].concat());
    add(8, 8, &[4u32.to_le_bytes(), 2u32.to_le_bytes()].concat());
    add(9, 8, &6u32.to_le_bytes());
    add(
        10,
        1,
        &"赤\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let len = b.len();
    b[0x5c..0x60].copy_from_slice(&((len - 0x66) as u32).to_le_bytes());
    b[..8].copy_from_slice(&(len as u64).to_le_bytes());
    b
}

#[test]
fn document_palette_uses_active_slots_cmyk_and_utf16_names() {
    let b = book(&[record(76, 0x50, 0), color_record()]);
    assert!(b.issues.is_empty());
    assert_eq!(b.colors.len(), 2);
    assert_eq!(b.colors[&0].rgb, [255, 0, 0]);
    assert_eq!(b.colors[&0].name.as_deref(), Some("赤"));
    assert_eq!(b.colors[&1].rgb, [128; 3]);
    assert_eq!(b.colors[&1].name, None);
}

#[test]
fn malformed_palette_is_reported_without_blocking_other_resources() {
    let valid = color_record();
    for len in 0..valid.len() {
        assert!(palette::read(&valid[..len]).is_err());
    }
    let section = |key: usize| 0x66 + unsigned(&valid, 0x62 + 6 * (key - 1)) as usize;
    for (offset, value) in [
        (0x62, 1u32),
        (section(1), u32::MAX),
        (section(2), f32::NAN.to_bits()),
        (section(7), 7),
        (section(8), 5),
        (section(9), u32::MAX),
    ] {
        let mut record = valid.clone();
        record[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        let b = book(&[class(), record]);
        assert_eq!(b.issues[0].id, 1);
        assert!(b.classes.contains_key(&42));
        assert!(b.colors.is_empty());
    }
    let duplicate = book(&[color_record(), color_record()]);
    assert!(duplicate.colors.is_empty());
    assert_eq!(duplicate.issues.len(), 1);
}

fn dash() -> Vec<u8> {
    let mut d = record(96, 354, 9);
    d[0x61] = 4;
    // +0x62 may contain uninitialised bytes. Origin is always zero.
    for (slot, pos) in d[0x62..]
        .chunks_exact_mut(8)
        .zip([f64::NAN, 0.1, 0.15, 0.17, 0.22])
    {
        slot.copy_from_slice(&pos.to_le_bytes());
    }
    d
}

#[test]
fn dash_lengths_are_successive_differences_in_inches() {
    let b = book(&[class(), dash()]);
    let id = b.classes[&42].line_type_id().unwrap();
    let d = &b.line_types[&id];
    assert_eq!(d.id, 1);
    assert_eq!(d.dashes_inches.len(), 4);
    for (len, mm) in d.dashes_inches.iter().zip([2.54, 1.27, 0.508, 1.27]) {
        assert!((len * 25.4 - mm).abs() < 1e-10);
    }
    for n in [0, 3, 12, 255] {
        let mut d = dash();
        d[0x61] = n;
        assert!(LineType::read(1, &d).is_err());
    }
    let mut d = dash();
    d[0x72..0x7a].copy_from_slice(&0.09f64.to_le_bytes());
    assert!(LineType::read(1, &d).is_err());
    assert!(LineType::read(1, &d[..0x77]).is_err());
}

fn hatch() -> Vec<u8> {
    let mut h = record(66, 0x58 + 60, 18);
    h[0x51] = 8;
    h[0x54..0x58].copy_from_slice(&[0, 1, 1, 0]);
    for (slot, value) in h[0x58..]
        .chunks_exact_mut(8)
        .zip([0.5f64, 0., 3., -1.25, 0.125, 0.5, 0.4])
    {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    h[0x90..0x94].copy_from_slice(&[1, 1, 2, 254]);
    h
}

#[test]
fn hatch_coordinates_are_xy_and_the_last_byte_is_not_weight() {
    let mut preview = record(119, 0x80, 18);
    preview[0x7b] = 2;
    let b = book(&[
        class(),
        hatch(),
        preview,
        record(108, 0x90, 21),
        record(120, 0x90, 22),
        record(119, 0x90, 23),
    ]);
    assert!(b.issues.is_empty());
    assert_eq!(
        b.fills,
        BTreeMap::from([(18, 66), (21, 108), (22, 120), (23, 119)])
    );
    let h = &b.hatches[&b.classes[&42].fill_id().unwrap()];
    assert_eq!(h.background, 256);
    assert!(!h.paper_space());
    let l = &h.lines[0];
    assert_eq!(l.base_inches, [0.0, 0.5]);
    assert_eq!(l.period_inches, [-1.25, 3.0]);
    assert_eq!(l.offset_inches, [0.5, 0.125]);
    assert_eq!(l.color, 257);
    assert_eq!(l.weight_mils, 2);
    assert_eq!(l.dash_fraction, 0.4);
}

#[test]
fn invalid_and_ambiguous_resources_never_silently_win() {
    let mut broken = hatch();
    broken[0x88..0x90].copy_from_slice(&f64::INFINITY.to_le_bytes());
    let b = book(&[dash(), class(), broken, dash()]);
    assert_eq!(b.issues.iter().map(|i| i.id).collect::<Vec<_>>(), [2, 3]);
    assert!(b.hatches.is_empty());
    assert_eq!(b.fills[&18], 66);
    assert!(b.line_types.is_empty());
    assert!(b.classes.contains_key(&42));
    for len in 0..hatch().len() {
        assert!(Hatch::read(0, &hatch()[..len]).is_err());
    }
}
