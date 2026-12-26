use super::*;
use crate::{Class, Layer, Layout, Units};

fn record(kind: u8, owner: u8, len: usize) -> Vec<u8> {
    let mut r = vec![0; len];
    r[0..8].copy_from_slice(&(len as u64).to_le_bytes());
    r[8] = u8::from(kind != 0);
    r[0x10] = u8::from(matches!(kind, 11 | 122));
    r[0x19] = kind;
    r[0x26] = owner;
    r
}

fn doubles(b: &mut [u8], pos: usize, fields: &[f64]) {
    for (slot, field) in b[pos..].chunks_exact_mut(8).zip(fields) {
        slot.copy_from_slice(&field.to_le_bytes());
    }
}

fn group_tag(owner: u8, tag: &[u8; 4]) -> Vec<u8> {
    let mut record = record(76, owner, 0x54);
    record[8] = 0;
    record[0x50..].copy_from_slice(tag);
    record
}

const IDENTITY: [f64; 9] = [1., 0., 0., 0., 1., 0., 0., 0., 1.];

fn viewport() -> Vec<u8> {
    let mut b = record(122, 3, 0x338 + 6 + 16);
    b[0x1a] = 7;
    b[0x20] = 2;
    doubles(&mut b, 0x68, &[40., -20., 10., 50.]);
    doubles(&mut b, 0x8c, &IDENTITY);
    doubles(&mut b, 0xd4, &[-250., 800.]);
    doubles(&mut b, 0x238, &IDENTITY);
    b[0x298] = 6;
    doubles(&mut b, 0x2cc, &[100.]);
    b[0x33a] = 1;
    b[0x33c] = 1;
    b[0x33e..].copy_from_slice(&[
        9, 0, 0, 0, 2, 0, 1, 255, // layer key 9, gray, raw flags
        3, 0, 0, 0, 255, 255, 1, 0, // class 3, hidden
    ]);
    b
}

fn fixture() -> Vec<Vec<u8>> {
    let mut design = record(31, 1, 0x290);
    design[0x1a] = 9;
    let mut sheet = record(31, 1, 0x290);
    sheet[0x1a] = 12;
    doubles(&mut sheet, 0x246, &[12., 8.]);
    doubles(&mut sheet, 0x26a, &[4., -3.]);
    let mut annotation_meta = group_tag(5, b"mnna");
    annotation_meta[8] = 1;
    let mut crop = record(3, 6, 188);
    doubles(&mut crop, 0x8c, &[1000., -1000., 0., 1., 5000., 2000.]);
    let mut cache = record(11, 4, 0xcc);
    cache[8] = 0;
    vec![
        design,
        record(0, 2, 0x58),
        sheet,
        viewport(),
        record(11, 4, 0xcc),
        group_tag(5, b"onna"),
        annotation_meta,
        record(63, 5, 0x88),
        record(0, 5, 0x58),
        record(11, 4, 0xcc),
        group_tag(6, b"porc"),
        crop,
        record(0, 6, 0x58),
        cache,
        group_tag(7, b"hcac"),
        record(21, 7, 0x90),
        record(0, 7, 0x58),
        record(0, 3, 0x58),
        record(0, 1, 0x58),
    ]
}

fn decode(records: Vec<Vec<u8>>) -> Sheet {
    let encoded = snap::raw::Encoder::new()
        .compress_vec(&records.concat())
        .unwrap();
    let mut data = vec![0; 0x98];
    data[..4].copy_from_slice(&4u32.to_be_bytes());
    data[8..12].copy_from_slice(&0x94u32.to_be_bytes());
    data[0x0e..0x1d].copy_from_slice(b"VectorWorks 214");
    data[0x37] = 214;
    data[0x3a..0x45].copy_from_slice(b"VectorWorks");
    data[0x94..].copy_from_slice(&4u32.to_le_bytes());
    data.extend((encoded.len() as u32).to_le_bytes());
    data.extend(encoded);
    let len = data.len() as u32;
    data[0x54..0x58].copy_from_slice(&len.to_be_bytes());
    let index = IndexedFile::parse(&data).unwrap();
    let tree = Ownership::read(&index, Layout::Export2022, 0x94).unwrap();
    let layer = |id, kind| Layer {
        id,
        name: format!("Layer {id}"),
        kind,
        visibility: Visibility::Visible,
        scale: 1.,
        sheet_title: String::new(),
    };
    let tables = Tables {
        names: BTreeMap::from([(7, "vp".to_owned())]),
        layers: vec![layer(0, LayerKind::Design), layer(2, LayerKind::Sheet)],
        classes: vec![Class {
            id: 3,
            name: None,
            visibility: Visibility::Visible,
        }],
        units: Units {
            name: "mm".to_owned(),
            units_per_inch: 25.4,
            format_code: 0,
            symbol: Some("mm".into()),
        },
        user_origin: [500., 100.],
    };
    read(&index, &tree, &tables).pop().unwrap()
}

fn near(x: f64, y: f64) {
    assert!((x - y).abs() < 1e-8, "{x} vs {y}");
}

#[test]
fn sheet_plan_uses_viewport_scale_and_distinct_frames() {
    let s = decode(fixture());
    assert!(s.issues.is_empty(), "{:?}", s.issues);
    assert_eq!(s.child_ids, [3]);
    assert_eq!(s.id, 2);
    near(s.page_size_mm.unwrap()[0], 304.8);
    let [x, y] = s.page_center_mm.unwrap();
    near(x, 101.6);
    near(y, 76.2);
    assert!(s.paper_size_mm.is_none());
    let v = &s.viewports[0];
    assert_eq!(v.name.as_deref(), Some("vp"));
    assert_eq!(
        v.layers[0],
        LayerEntry {
            key: 9,
            layer_id: Some(0),
            visibility: Visibility::Gray,
            flags: 0xff01
        }
    );
    assert_eq!(v.classes[0].visibility, Visibility::Hidden);
    assert_eq!(v.bounds, [-20., 10., 50., 40.]);
    assert_eq!(v.center, [15., 25.]);
    let t = v.model_to_sheet.unwrap();
    let center = t.point(v.model_center.unwrap());
    near(center[0], 15.);
    near(center[1], 25.);
    // Control 19: a 910 mm model line at 1:100 is 9.1 mm on the sheet.
    near(t.point([910., 0.])[0] - t.point([0., 0.])[0], 9.10);
    assert_eq!(v.annotation_to_sheet.point([100., 200.]), [1., 2.]);
    assert_eq!(v.cache_to_sheet.point([100., 200.]), [-1.5, 10.]);
    assert_eq!(v.group_ids, [4, 9, 13]);
    assert_eq!(v.annotation_group_id, Some(4));
    assert_eq!(v.annotation_ids, [7]);
    assert_eq!(v.crop_group_id, Some(9));
    assert_eq!(v.crop_ids, [11]);
    assert_eq!(v.crop_bounds, Some([-10., 10., 40., 30.]));
    assert_eq!(v.cache_group_id, Some(13));
    assert_eq!(v.cache_parent_ids, [13]);
    assert_eq!(v.cache_ids, [15]);
}

#[test]
fn only_model_geometry_takes_the_plan_rotation() {
    let mut r = fixture();
    doubles(&mut r[3], 0x8c, &[0., 1., 0., -1., 0., 0., 50., 30., 1.]);
    let s = decode(r);
    let v = &s.viewports[0];
    let t = v.model_to_sheet.unwrap();
    let [x, y] = t.point([100., 200.]);
    near(x, -4.);
    near(y, 9.3);
    let [x, y] = t.point(v.model_center.unwrap());
    near(x, 15.);
    near(y, 25.);
    assert_eq!(v.cache_to_sheet.point([100., 200.]), [-1.5, 10.]);
}

#[test]
fn non_plan_views_and_invalid_rotations_do_not_project_the_model() {
    for pos in [0x298, 0x29a, 0x238, 0x280, 0x8c] {
        let mut r = fixture();
        match pos {
            0x298 => r[3][pos] = 0,
            0x29a => r[3][pos] = 6,
            0x238 => doubles(&mut r[3], pos, &[1., 0., 0., 0., 0., -1., 0., 1., 0.]),
            _ => doubles(&mut r[3], pos, &[2.]),
        }
        let s = decode(r);
        let v = &s.viewports[0];
        assert!(v.model_to_sheet.is_none() && v.model_center.is_none());
        assert_eq!(v.annotation_ids, [7]);
        assert_eq!(v.cache_ids, [15]);
        assert_eq!(s.issues.is_empty(), pos != 0x8c);
    }
}

#[test]
fn unsupported_clip_keeps_source_reference_and_unresolved_layer() {
    let mut r = fixture();
    doubles(&mut r[11], 0x9c, &[0.6, 0.8]);
    r[3][0x33e] = 8;
    let s = decode(r);
    let v = &s.viewports[0];
    assert_eq!(v.crop_ids, [11]);
    assert!(v.crop_bounds.is_none());
    assert_eq!(v.layers[0].key, 8);
    assert!(v.layers[0].layer_id.is_none());
    assert_eq!(s.issues.len(), 2);
}

#[test]
fn unknown_fields_keep_view_settings_and_unclassified_group_ids() {
    let mut r = fixture();
    r[3][0x34a..0x34c].copy_from_slice(&17i16.to_le_bytes());
    r[3][0x130..0x132].copy_from_slice(&0xd800u16.to_le_bytes());
    r[14][0x50..].copy_from_slice(b"????");
    let s = decode(r);
    let v = &s.viewports[0];
    assert_eq!(v.title, None);
    assert_eq!(v.classes[0].visibility, Visibility::Other(17));
    assert_eq!(v.group_ids, [4, 9, 13]);
    assert_eq!(v.annotation_ids, [7]);
    assert!(v.cache_ids.is_empty());
    assert_eq!(
        s.issues.iter().map(|i| i.id).collect::<Vec<_>>(),
        [3, 3, 13]
    );
}

#[test]
fn malformed_viewport_preserves_sheet_and_sibling_ids() {
    for i in 0..8 {
        let mut r = fixture();
        let b = &mut r[3];
        match i {
            0 => doubles(b, 0x2cc, &[0.]),
            1 => doubles(b, 0x8c, &[f64::NAN]),
            2 => doubles(b, 0x68, &[f64::INFINITY]),
            3 => b[0x33a] = 255,
            4 => b[0x338] = 1,
            5 => {
                b.truncate(0x80);
                b[..8].copy_from_slice(&0x80u64.to_le_bytes());
            }
            6 => {
                b[0x33a] = 2;
                b[0x33c] = 0;
                b[0x346] = 9;
            }
            _ => r[10][0x50..].copy_from_slice(b"onna"),
        }
        let s = decode(r);
        assert!(s.viewports.is_empty(), "{i}");
        assert_eq!(s.child_ids, [3]);
        assert!(s.page_size_mm.is_some());
        assert_eq!(s.issues[0].id, 3);
    }
}

#[test]
fn printer_setup_requires_matching_printable_area_and_dpi() {
    let mut b = vec![0; 0x7a];
    for (slot, value) in b[0x56..0x76]
        .chunks_exact_mut(4)
        .zip([-100i32, -50, 900, 1250, 0, 0, 800, 1200])
    {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    b[0x76..].copy_from_slice(&[100, 0, 100, 0]);
    let ([w, h], margins) = paper_size(&b, [304.8, 203.2]).unwrap();
    for (actual, expected) in margins.into_iter().zip([12.7, 25.4, 12.7, 25.4]) {
        near(actual, expected);
    }
    near(w, 330.2);
    near(h, 254.);
    assert!(paper_size(&b, [300., 200.]).is_err());
    assert!(paper_size(&b[..0x79], [304.8, 203.2]).is_err());
    b[0x78] = 0;
    assert!(paper_size(&b, [304.8, 203.2]).is_err());

    let mut r = fixture();
    doubles(&mut r[2], 0x26a, &[f64::MAX, 1.]);
    let s = decode(r);
    assert!(s.page_center_mm.is_none() && s.page_size_mm.is_some());
    assert_eq!(s.issues[0].id, 2);
    assert_eq!(s.viewports.len(), 1);
}

#[test]
fn generation_specific_positions_are_independent() {
    for (name, expected) in [
        ("VectorWorks 195", [0x246, 0x238, 0x2cc, 0x338]),
        ("VW19.0.1 VW23.0.2", [0x246, 0x238, 0x2cc, 0x338]),
        ("VW24.0.6 VW24.0.6", [0x246, 0x238, 0x2cc, 0x338]),
        ("VW24.0.0 VW27.0.6", [0x246, 0x238, 0x2cc, 0x338]),
        ("VectorWorks 217", [0x246, 0x238, 0x2cc, 0x338]),
        ("VectorWorks 220", [0x246, 0x238, 0x2cc, 0x33c]),
        ("VectorWorks 223", [0x258, 0x238, 0x2de, 0x34e]),
        ("VectorWorks 228", [0x256, 0x23e, 0x2e4, 0x354]),
        ("VW24.0.0 VW32.1.0", [0x256, 0x23e, 0x2e4, 0x354]),
    ] {
        let offsets = Offsets::for_version(name).unwrap();
        assert_eq!(
            [offsets.page, offsets.view, offsets.scale, offsets.overrides],
            expected
        );
    }
    assert!(Offsets::for_version("VW24.0.0 VW26.0.5").is_none());
}
