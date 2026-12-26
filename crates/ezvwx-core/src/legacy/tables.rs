use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use crate::placement::{point_yx, real};
use crate::tables::{read_name, utf16_le};
use crate::{Class, Error, IndexedFile, Layer, LayerKind, Layout, Tables, Units};

/// The 2014 and 2017 name fields have a byte count but no proven code page
/// field. The localized unit label provides an independent language signal.
pub(super) struct Names {
    japanese: bool,
    pub escaped: bool,
}

impl Names {
    pub fn pascal(&mut self, slot: &[u8]) -> Option<String> {
        let (&length, rest) = slot.split_first()?;
        let bytes = rest.get(..usize::from(length))?;
        if bytes.is_ascii() {
            return Some(String::from_utf8(bytes.to_vec()).unwrap());
        }
        if self.japanese {
            if let Some(name) =
                encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(bytes)
            {
                return Some(name.into_owned());
            }
        }
        self.escaped = true;
        let mut name = String::new();
        for &b in bytes {
            if b.is_ascii_graphic() && b != b'\\' || b == b' ' {
                name.push(char::from(b));
            } else {
                write!(&mut name, "\\x{b:02x}").unwrap();
            }
        }
        Some(name)
    }
}

fn settings(b: &[u8], layout: Layout, start: usize) -> Result<(Units, [f64; 2], Names), Error> {
    let (scale, origin) = match layout {
        Layout::Native2014 => (0xe4, 0x736),
        Layout::Export2017 => (0x10c, 0x76e),
        _ => (0x10c, 0x876),
    };
    let units_per_inch = real(b, scale)
        .ok()
        .filter(|&v| v > 0.)
        .ok_or_else(|| Error::file(start + scale, "invalid legacy units per inch"))?;
    let name_at = scale + 26;
    let bad_name = || Error::file(start + name_at, "invalid legacy unit name");
    let mut names = Names {
        japanese: false,
        escaped: false,
    };
    let name = if matches!(layout, Layout::Native2014 | Layout::Export2017) {
        let field = b.get(name_at..name_at + 22).ok_or_else(bad_name)?;
        // Only select Shift JIS when the encoded Japanese metric label and
        // the numeric unit agree. ASCII-only fields do not need a code page.
        let label = field
            .get(1..1 + usize::from(field[0]))
            .ok_or_else(bad_name)?;
        let localized =
            encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(label);
        names.japanese = matches!(
            (localized.as_deref(), units_per_inch),
            (Some("ミリメートル"), 25.4)
                | (Some("センチメートル"), 2.54)
                | (Some("メートル"), 0.0254)
        );
        names.pascal(field).ok_or_else(bad_name)?
    } else {
        let field = b.get(name_at..name_at + 42).ok_or_else(bad_name)?;
        let end = field
            .chunks_exact(2)
            .position(|pair| pair == [0, 0])
            .ok_or_else(bad_name)?;
        utf16_le(&field[..2 * end]).ok_or_else(bad_name)?
    };
    let symbol = if matches!(layout, Layout::Native2014 | Layout::Export2017) {
        b.get(name_at + 22..name_at + 32)
            .and_then(|v| names.pascal(v))
            .filter(|s| !s.is_empty())
    } else {
        b.get(name_at + 42..name_at + 60)
            .and_then(crate::tables::unit_symbol)
    };
    let user_origin = point_yx(b, origin)
        .map_err(|_| Error::file(start + origin, "invalid legacy user origin"))?;
    Ok((
        Units {
            name,
            units_per_inch,
            format_code: u16::from_le_bytes(b[name_at - 2..name_at].try_into().unwrap()),
            symbol,
        },
        user_origin,
        names,
    ))
}

fn word(b: &[u8], pos: usize, offset: usize) -> Result<u32, Error> {
    let field = b
        .get(pos..pos + 4)
        .ok_or_else(|| Error::stream(offset + pos, "truncated legacy table"))?;
    Ok(u32::from_le_bytes(field.try_into().unwrap()))
}

fn table(
    b: &[u8],
    offset: usize,
    layout: Layout,
    names: &mut Names,
    out: &mut BTreeMap<u32, String>,
) -> Result<(), Error> {
    let base = if layout == Layout::Native2014 {
        0x28
    } else {
        0x48
    };
    let count = word(b, base + 8, offset)? as usize;
    let short = matches!(layout, Layout::Native2014 | Layout::Export2017);
    // Bound counts before computing any derived byte offsets.
    let first = base + if short { 80 } else { 24 };
    let stride = if short { 68 } else { 12 };
    if count > crate::MAX_RECORDS.saturating_sub(out.len())
        || count > b.len().saturating_sub(first) / stride
    {
        return Err(Error::stream(
            offset + base + 8,
            "invalid legacy name count",
        ));
    }
    let mut cursor = first + count * stride + if short { 0 } else { 4 };
    for i in 0..count {
        let slot = first + i * stride;
        let key = word(b, slot, offset)?;
        let name = if short {
            names
                .pascal(&b[slot + 4..slot + 68])
                .ok_or_else(|| Error::stream(offset + slot, "invalid legacy name length"))?
        } else {
            read_name(b, &mut cursor, offset)?
        };
        if out.insert(key, name).is_some() {
            return Err(Error::stream(offset + slot, "duplicate legacy name index"));
        }
    }
    if cursor != b.len() {
        return Err(Error::stream(offset, "unexpected legacy name table size"));
    }
    Ok(())
}

fn layer(
    b: &[u8],
    id: usize,
    offset: usize,
    layout: Layout,
    names: &mut Names,
) -> Result<Layer, Error> {
    let (visibility, scale, kind, name_at) = match layout {
        Layout::Native2014 => (0xdc, 0xfc, 0x236, 0x9c),
        Layout::Export2017 => (0x104, 0x124, 0x268, 0xc4),
        _ => (0xcc, 0xec, 0x230, 0x286),
    };
    let &code = b
        .get(kind)
        .ok_or_else(|| Error::stream(offset + kind, "truncated legacy layer"))?;
    let kind = match code {
        1 => LayerKind::Design,
        2 => LayerKind::Sheet,
        code => LayerKind::Other(code),
    };
    let visibility = i16::from_le_bytes(b[visibility..visibility + 2].try_into().unwrap()).into();
    let scale = real(b, scale)
        .ok()
        .filter(|&v| v > 0.)
        .ok_or_else(|| Error::stream(offset + scale, "invalid legacy layer scale"))?;
    let (name, sheet_title) = if matches!(layout, Layout::Native2014 | Layout::Export2017) {
        let name = names
            .pascal(&b[name_at..name_at + 64])
            .ok_or_else(|| Error::stream(offset + name_at, "invalid legacy layer name"))?;
        (name, String::new())
    } else {
        let mut pos = name_at;
        (
            read_name(b, &mut pos, offset)?,
            read_name(b, &mut pos, offset)?,
        )
    };
    Ok(Layer {
        id,
        name,
        kind,
        visibility,
        scale,
        sheet_title,
    })
}

pub(super) fn read(
    index: &IndexedFile<'_>,
    layout: Layout,
    b: &[u8],
    start: usize,
) -> Result<(Tables, Names), Error> {
    let (units, user_origin, mut names) = settings(b, layout, start)?;
    let mut lookup = BTreeMap::new();
    let mut layers = Vec::new();
    let mut classes = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, rec) in index.records().iter().enumerate() {
        let raw = index.record_bytes(i).unwrap();
        match rec.type_code {
            55 => table(raw, rec.offset, layout, &mut names, &mut lookup)?,
            31 => layers.push(layer(raw, i, rec.offset, layout, &mut names)?),
            94 => {
                let (key, pos) = if layout == Layout::Native2014 {
                    (0xe, 0x6a)
                } else {
                    (0x1a, 0xae)
                };
                let id = word(raw, key, rec.offset)?;
                if !seen.insert(id) {
                    return Err(Error::stream(
                        rec.offset + key,
                        "duplicate legacy class index",
                    ));
                }
                let vis = raw.get(pos..pos + 2).ok_or_else(|| {
                    Error::stream(rec.offset + pos, "truncated legacy class visibility")
                })?;
                classes.push(Class {
                    id,
                    name: None,
                    visibility: i16::from_le_bytes(vis.try_into().unwrap()).into(),
                });
            }
            _ => {}
        }
    }
    for class in &mut classes {
        class.name = lookup.get(&class.id).cloned()
    }
    Ok((
        Tables {
            names: lookup,
            layers,
            classes,
            units,
            user_origin,
        },
        names,
    ))
}
