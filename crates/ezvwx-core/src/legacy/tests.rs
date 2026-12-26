use super::*;
use crate::Geometry;

fn word(b: &mut [u8], at: usize, value: usize) {
    b[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
}

fn doubles(b: &mut [u8], at: usize, fields: &[f64]) {
    for (slot, n) in b[at..].chunks_exact_mut(8).zip(fields) {
        slot.copy_from_slice(&n.to_le_bytes());
    }
}

fn utf16(b: &mut Vec<u8>, name: &str) {
    let bytes: Vec<_> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    b.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    b.extend_from_slice(&bytes);
}

// Minimal source records, including real file-relative backlinks. Keep the
// legacy positions explicit here, independent of the translation code.
fn drawing(layout: Layout, kind: u8) -> Vec<u8> {
    let (tag, code, size) = match layout {
        Layout::Native2014 => ("VW19.0.4", 176, 0x880),
        Layout::Export2017 => ("VectorWorks 191", 191, 0x8b8),
        Layout::Native2018 => ("VW19.0.1 VW23.0.2", 195, 0x9c0),
        Layout::Export2018 => ("VectorWorks 195", 195, 0x9c0),
        Layout::Native2019 => ("VW24.0.6", 199, 0x9d4),
        _ => unreachable!(),
    };
    let narrow = code == 176;
    let export = tag.starts_with("VectorWorks");
    let start = 0x94;
    let header = if narrow { 40 } else { 72 };
    let mut data = vec![0; start + size];
    for (pos, value) in [(0, size), (8, start), (0x34, code)] {
        data[pos..pos + 4].copy_from_slice(&(value as u32).to_be_bytes());
    }
    data[14..14 + tag.len()].copy_from_slice(tag.as_bytes());
    data[0x3a..0x45].copy_from_slice(b"VectorWorks");
    let settings = &mut data[start..];
    word(settings, 0, size);
    doubles(settings, if narrow { 0xe4 } else { 0x10c }, &[25.4]);
    if narrow {
        settings[0xfe..0x101].copy_from_slice(b"\x02mm");
    } else if code == 191 {
        settings[0x126..0x133]
            .copy_from_slice(b"\x0c\x83\x7e\x83\x8a\x83\x81\x81\x5b\x83\x67\x83\x8b");
    } else {
        settings[0x126..0x12a].copy_from_slice(b"m\0m\0");
    }
    doubles(
        settings,
        match code {
            176 => 0x736,
            191 => 0x76e,
            _ => 0x876,
        },
        &[64., -11.],
    );

    let record = |len, ty, owner| {
        let mut b = vec![0; len];
        word(&mut b, 0, len);
        if ty != 0 {
            word(&mut b, if narrow { 4 } else { 8 }, 1)
        }
        b[if narrow { 13 } else { 25 }] = ty;
        word(&mut b, if narrow { 20 } else { 32 }, 7);
        word(&mut b, if narrow { 26 } else { 38 }, owner);
        b
    };
    let end = |owner, parent| {
        let mut b = record(if narrow { 44 } else { 80 }, 0, owner);
        word(&mut b, header, if export { owner } else { parent });
        b
    };

    let mut names = if code <= 191 {
        let mut b = record(header + 80 + 68, 55, 11);
        word(&mut b, header + 80, 7);
        b[header + 84..header + 89].copy_from_slice(if narrow {
            b"\x04Base"
        } else {
            b"\x04\x88\xea\x94\xca"
        });
        b
    } else {
        let mut b = record(0x70, 55, 11);
        word(&mut b, 0x60, 7);
        utf16(&mut b, "一般");
        b
    };
    let length = names.len();
    word(&mut names, 0, length);
    word(&mut names, header + 8, 1);
    data.extend(names);
    let mut class = record(if narrow { 112 } else { 180 }, 94, 11);
    word(&mut class, if narrow { 14 } else { 26 }, 7);
    data.extend(class);
    let layer_at = data.len();
    let (scale, layer_kind, field) = match code {
        176 => (0xfc, 0x236, 0x9c),
        191 => (0x124, 0x268, 0xc4),
        _ => (0xec, 0x230, 0x286),
    };
    let mut layer = record(
        match code {
            176 => 764,
            191 => 814,
            _ => 0x286,
        },
        31,
        11,
    );
    layer[layer_kind] = 1;
    doubles(&mut layer, scale, &[50.]);
    if code <= 191 {
        layer[field..field + 5].copy_from_slice(b"\x04Plan");
    } else {
        utf16(&mut layer, "Plan");
        utf16(&mut layer, "");
        utf16(&mut layer, "");
        let length = layer.len();
        word(&mut layer, 0, length);
    }
    data.extend(layer);
    let object_at = data.len();
    if kind == 2 {
        let mut line = record(header + 60, kind, 22);
        doubles(&mut line, header + 24, &[200., 100., 200., 1010.]);
        data.extend(line);
    } else {
        // No payload. Unsupported placements must not be read as identity.
        data.extend(record(header, kind, 22));
        if kind == 86 {
            data.extend(end(33, object_at))
        }
    }
    data.extend(end(22, layer_at));
    data.extend(end(11, start));
    let size = data.len() as u32;
    data[0x54..0x58].copy_from_slice(&size.to_be_bytes());
    data
}

#[test]
fn uncompressed_variants_keep_ids_offsets_tables_and_local_coordinates() {
    for layout in [
        Layout::Native2014,
        Layout::Export2017,
        Layout::Native2018,
        Layout::Export2018,
        Layout::Native2019,
    ] {
        let bytes = drawing(layout, 2);
        let index = IndexedFile::parse(&bytes).unwrap();
        let doc = Document::parse(&bytes).unwrap();
        assert_eq!(doc.layout, layout);
        assert_eq!(
            doc.tables.names[&7],
            if layout == Layout::Native2014 {
                "Base"
            } else {
                "一般"
            }
        );
        assert_eq!(doc.tables.layers[0].name, "Plan");
        assert_eq!(doc.tables.layers[0].scale, 50.);
        assert_eq!(doc.tables.user_origin, [-11., 64.]);
        assert_eq!(doc.tables.units.units_per_inch, 25.4);
        let layer = &doc.contents[&2];
        assert_eq!(layer.entities.len(), 1);
        let entity = &layer.entities[0];
        assert_eq!(entity.source.path, [2, 3]);
        assert_eq!(entity.source.class_id, 7);
        assert_eq!(entity.source.offset, index.records()[3].offset);
        assert_eq!(
            entity.world_geometry().unwrap(),
            Geometry::Line {
                start: [100., 200.],
                end: [1010., 200.]
            }
        );
    }
}

#[test]
fn skips_untranslated_primitives_and_placements_at_their_source_offsets() {
    for kind in [3, 4, 5, 6, 10, 13, 14, 15, 21, 86] {
        let data = drawing(Layout::Native2018, kind);
        let index = IndexedFile::parse(&data).unwrap();
        let doc = Document::parse(&data).unwrap();
        let layer = &doc.contents[&2];
        assert!(layer.entities.is_empty());
        assert!(layer.diagnostics().any(|d| d.type_code == kind
            && d.action == "skipped"
            && d.first_id == 3
            && d.offset == index.records()[3].offset));
    }
}

#[test]
fn rejects_bad_generation_links_and_name_lengths() {
    let mut b = drawing(Layout::Native2018, 2);
    b[55] = 199;
    assert!(matches!(
        Document::parse(&b),
        Err(Error::UnsupportedVersion { .. })
    ));
    for layout in [Layout::Native2014, Layout::Native2018, Layout::Export2018] {
        let mut b = drawing(layout, 2);
        let end = b.len();
        b[end - if layout == Layout::Native2014 { 4 } else { 8 }] ^= 1;
        assert!(matches!(Document::parse(&b), Err(Error::Stream { .. })));
    }
    let mut b = drawing(Layout::Native2018, 2);
    word(&mut b, 0x94 + 0x9c0 + 0x70, 0xffff_ffff);
    assert!(matches!(Document::parse(&b), Err(Error::Stream { .. })));
}

#[test]
fn unknown_byte_encoding_is_reported_and_reversible() {
    let mut b = drawing(Layout::Export2017, 2);
    b[0x94 + 0x126..0x94 + 0x129].copy_from_slice(b"\x02mm");
    let doc = Document::parse(&b).unwrap();
    assert_eq!(doc.tables.names[&7], r"\x88\xea\x94\xca");
    assert!(doc.contents[&2]
        .diagnostics()
        .any(|d| d.code == "legacy_encoding" && d.action == "preserved"));
}

#[test]
fn short_dash_lookup_requires_a_matching_table_slot() {
    let mut data = drawing(Layout::Native2018, 2);
    let end = data.split_off(data.len() - 80);
    let table = data.len();
    data.resize(table + 74 + 268, 0);
    word(&mut data, table, 74 + 268);
    word(&mut data, table + 8, 1);
    word(&mut data, table + 38, 11);
    data[table + 25] = 30;
    data[table + 72] = 1;
    data[table + 74..table + 76].copy_from_slice(&[1, 2]);
    doubles(&mut data, table + 84, &[0.125, 0.1875]);
    let resource = data.len();
    data.resize(resource + 90, 0);
    word(&mut data, resource, 90);
    word(&mut data, resource + 8, 1);
    word(&mut data, resource + 38, 11);
    data[resource + 25] = 96;
    word(&mut data, resource + 26, 44);
    data.extend(end);
    let len = data.len() as u32;
    data[0x54..0x58].copy_from_slice(&len.to_be_bytes());
    let doc = Document::parse(&data).unwrap();
    assert_eq!(doc.styles.line_types[&44].dashes_inches, [0.125, 0.0625]);
    for pos in [table + 72, table + 74 + 258, resource + 88] {
        let mut bad = data.clone();
        bad[pos] = 2;
        let doc = Document::parse(&bad).unwrap();
        assert_eq!(doc.contents[&2].entities.len(), 1);
        assert!(!doc.styles.line_types.contains_key(&44));
        assert_eq!(doc.styles.issues.len(), 1);
    }
}
