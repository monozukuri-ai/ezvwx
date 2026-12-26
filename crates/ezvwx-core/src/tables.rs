//! Names, classes, layers and display units in the supported Snappy layouts.
use crate::{Error, IndexedFile, Layout};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    Hidden,
    Gray,
    Other(i16),
}

impl From<i16> for Visibility {
    fn from(code: i16) -> Self {
        match code {
            0 => Self::Visible,
            -1 => Self::Hidden,
            2 => Self::Gray,
            code => Self::Other(code),
        }
    }
}

fn class_visibility(layout: Layout, value: i16) -> Visibility {
    // These are class-specific observed byte pairs. Layer and viewport
    // visibility fields still use the signed word convention.
    match (layout, value) {
        (Layout::Native2027, 0x00ff) => Visibility::Hidden,
        (Layout::Native2021, 0x0202) => Visibility::Gray,
        _ => value.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerKind {
    Design,
    Sheet,
    Other(u8),
}

#[derive(Debug, Clone)]
pub struct Layer {
    /// Ordinal in the uncompressed record stream, starting at zero.
    pub id: usize,
    /// Design layer name or sheet number.
    pub name: String,
    pub kind: LayerKind,
    pub visibility: Visibility,
    /// Layer scale denominator.
    pub scale: f64,
    pub sheet_title: String,
}

#[derive(Debug, Clone)]
pub struct Class {
    /// Native index into the document name table.
    pub id: u32,
    pub name: Option<String>,
    pub visibility: Visibility,
}

#[derive(Debug, Clone)]
pub struct Units {
    pub name: String,
    /// Display setting, independent of the coordinates stored in the model.
    pub units_per_inch: f64,
    pub format_code: u16,
    pub symbol: Option<String>,
}

impl Units {
    /// The saved label can be stale after switching to feet and inches.
    /// The model and all measurements remain in millimetres.
    pub fn display_name(&self) -> &str {
        if self.format_code == 2
            && self.units_per_inch == 1.
            && self.symbol.as_deref() == Some("\"")
        {
            "Feet & Inches"
        } else {
            &self.name
        }
    }
}

pub(crate) fn unit_symbol(field: &[u8]) -> Option<String> {
    let end = field.chunks_exact(2).position(|pair| pair == [0, 0])?;
    utf16_le(&field[..2 * end]).filter(|name| !name.is_empty())
}

#[derive(Debug, Clone)]
pub struct Tables {
    pub names: BTreeMap<u32, String>,
    pub layers: Vec<Layer>,
    pub classes: Vec<Class>,
    pub units: Units,
    /// Internal coordinates of the drawing's user origin, in model mm.
    pub user_origin: [f64; 2],
}

pub(crate) fn utf16_le(bytes: &[u8]) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .ok()
}

fn units(settings: &[u8], start: usize) -> Result<Units, Error> {
    const SCALE: usize = 0x118;
    const NAME: usize = 0x132;
    let field = settings
        .get(NAME..NAME + 42)
        .ok_or_else(|| Error::file(start + settings.len(), "truncated 2022 unit settings"))?;
    let units_per_inch = f64::from_le_bytes(settings[SCALE..SCALE + 8].try_into().unwrap());
    if !units_per_inch.is_finite() || units_per_inch <= 0.0 {
        return Err(Error::file(
            start + SCALE,
            "invalid document units per inch",
        ));
    }
    // Fixed-width buffer. The bytes after its first zero can contain an old name.
    let end = field
        .chunks_exact(2)
        .position(|u| u == [0, 0])
        .ok_or_else(|| Error::file(start + NAME, "unterminated document unit name"))?;
    let name = utf16_le(&field[..2 * end])
        .ok_or_else(|| Error::file(start + NAME, "invalid UTF-16 document unit name"))?;
    Ok(Units {
        name,
        units_per_inch,
        format_code: u16::from_le_bytes(settings[NAME - 2..NAME].try_into().unwrap()),
        symbol: settings.get(NAME + 42..NAME + 60).and_then(unit_symbol),
    })
}

fn word(record: &[u8], pos: usize, offset: usize) -> Result<u32, Error> {
    let bytes = record
        .get(pos..pos + 4)
        .ok_or_else(|| Error::stream(offset + pos, "truncated table field"))?;
    Ok(u32::from_le_bytes(bytes.try_into().unwrap()))
}

/// Each field counts bytes of UTF-16LE, with no terminating code unit.
pub(crate) fn read_name(record: &[u8], pos: &mut usize, offset: usize) -> Result<String, Error> {
    let length = word(record, *pos, offset)? as usize;
    *pos += 4;
    let bytes = record[*pos..]
        .get(..length)
        .ok_or_else(|| Error::stream(offset + *pos, "name extends past record"))?;
    let name =
        utf16_le(bytes).ok_or_else(|| Error::stream(offset + *pos, "invalid UTF-16 name"))?;
    *pos += length;
    Ok(name)
}

fn name_table(
    record: &[u8],
    offset: usize,
    names: &mut BTreeMap<u32, String>,
) -> Result<(), Error> {
    let count = word(record, 0x58, offset)? as usize;
    let mut pos = 0x5c;
    if count > (record.len() - pos) / 8 || count > crate::MAX_RECORDS.saturating_sub(names.len()) {
        return Err(Error::stream(offset + 0x58, "invalid name table count"));
    }
    for _ in 0..count {
        let field = pos;
        let id = word(record, pos, offset)?;
        pos += 4;
        let name = read_name(record, &mut pos, offset)?;
        if names.insert(id, name).is_some() {
            return Err(Error::stream(
                offset + field,
                format!("duplicate name index {id}"),
            ));
        }
    }
    Ok(())
}

fn layer(record: &[u8], id: usize, offset: usize, layout: Layout) -> Result<Layer, Error> {
    // Both strings follow fixed fields. Check their bounds before indexing below.
    let shift = match layout {
        Layout::Export2025 => 0x12,
        Layout::Native2026 | Layout::Export2026 | Layout::Native2027 => 0x10,
        _ => 0,
    };
    let mut pos = 0x292 + shift;
    let name = read_name(record, &mut pos, offset)?;
    let sheet_title = read_name(record, &mut pos, offset)?;
    let kind = match record[0x23c + shift] {
        1 => LayerKind::Design,
        2 => LayerKind::Sheet,
        code => LayerKind::Other(code),
    };
    let scale = f64::from_le_bytes(record[0xf8..0x100].try_into().unwrap());
    if !scale.is_finite() || scale <= 0.0 {
        return Err(Error::stream(offset + 0xf8, "invalid layer scale"));
    }
    let visibility = i16::from_le_bytes(record[0xd8..0xda].try_into().unwrap()).into();
    Ok(Layer {
        id,
        name,
        kind,
        visibility,
        scale,
        sheet_title,
    })
}

pub(crate) fn read(index: &IndexedFile<'_>, data: &[u8], layout: Layout) -> Result<Tables, Error> {
    // IndexedFile::parse checked both ends of this settings block.
    let start = u32::from_be_bytes(data[8..12].try_into().unwrap()) as usize;
    let settings = &data[start..index.inspection().body_offset];
    let units = units(settings, start)?;
    // This is relative to the document settings, not to the file start.
    // World to user coordinates subtracts these values once, in model mm.
    let user_origin = crate::placement::point_yx(settings, 0x882)
        .map_err(|_| Error::file(start + 0x882, "invalid user origin"))?;
    let mut names = BTreeMap::new();
    let mut layers = Vec::new();
    let mut classes = Vec::new();
    let mut class_ids = BTreeSet::new();
    for (ordinal, rec) in index.records().iter().enumerate() {
        match rec.type_code {
            55 => name_table(index.record_bytes(ordinal).unwrap(), rec.offset, &mut names)?,
            31 => layers.push(layer(
                index.record_bytes(ordinal).unwrap(),
                ordinal,
                rec.offset,
                layout,
            )?),
            94 => {
                let record = index.record_bytes(ordinal).unwrap();
                let visibility = record
                    .get(0xb6..0xb8)
                    .ok_or_else(|| Error::stream(rec.offset + 0xb6, "missing class visibility"))?;
                let id = word(record, 0x1a, rec.offset)?;
                if !class_ids.insert(id) {
                    return Err(Error::stream(
                        rec.offset + 0x1a,
                        format!("duplicate class index {id}"),
                    ));
                }
                classes.push(Class {
                    id,
                    name: None,
                    visibility: class_visibility(
                        layout,
                        i16::from_le_bytes(visibility.try_into().unwrap()),
                    ),
                });
            }
            _ => {}
        }
    }
    // An object's class is identified by its native index, even with no matching name.
    for class in &mut classes {
        class.name = names.get(&class.id).cloned();
    }
    Ok(Tables {
        names,
        classes,
        layers,
        units,
        user_origin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(value: &str) -> Vec<u8> {
        let raw: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        [(raw.len() as u32).to_le_bytes().as_slice(), &raw].concat()
    }

    #[test]
    fn preserves_sparse_and_non_bmp_names() {
        let mut record = vec![0; 0x58];
        record.extend(2u32.to_le_bytes());
        record.extend(70_100u32.to_le_bytes());
        record.extend(field("建具𠮷"));
        record.extend(3u32.to_le_bytes());
        record.extend(field(""));
        let mut names = BTreeMap::new();
        name_table(&record, 32, &mut names).unwrap();
        assert_eq!(names[&70_100], "建具𠮷");
        assert_eq!(names[&3], "");
        assert!(matches!(
            name_table(&record[..record.len() - 2], 32, &mut BTreeMap::new()),
            Err(Error::Stream { .. })
        ));
    }

    #[test]
    fn class_visibility_pairs_are_version_specific() {
        assert_eq!(
            class_visibility(Layout::Native2027, 255),
            Visibility::Hidden
        );
        assert_eq!(class_visibility(Layout::Native2021, 514), Visibility::Gray);
        assert_eq!(
            class_visibility(Layout::Native2022, 255),
            Visibility::Other(255)
        );
        assert_eq!(
            class_visibility(Layout::Native2027, 514),
            Visibility::Other(514)
        );
        assert_eq!(class_visibility(Layout::Native2021, -1), Visibility::Hidden);
        assert_eq!(Visibility::from(255), Visibility::Other(255));
    }

    #[test]
    fn layer_reads_both_strings_and_preserves_unknown_visibility() {
        let mut record = vec![0; 0x292];
        record[0x23c] = 2;
        record[0xf8..0x100].copy_from_slice(&1f64.to_le_bytes());
        record[0xd8..0xda].copy_from_slice(&17i16.to_le_bytes());
        record.extend(field("Sht-1"));
        record.extend(field("平面図"));
        let layer = layer(&record, 9, 2048, Layout::Native2022).unwrap();
        assert_eq!(layer.id, 9);
        assert_eq!(layer.name, "Sht-1");
        assert_eq!(layer.sheet_title, "平面図");
        assert_eq!(layer.kind, LayerKind::Sheet);
        assert_eq!(layer.visibility, Visibility::Other(17));
        assert_eq!(Visibility::from(2), Visibility::Gray);
    }

    #[test]
    fn unit_name_stops_at_its_aligned_terminator() {
        let mut settings = vec![0; 0x16e];
        settings[0x118..0x120].copy_from_slice(&1f64.to_le_bytes());
        let name = field("inch\0残");
        settings[0x132..0x132 + name.len() - 4].copy_from_slice(&name[4..]);
        let result = units(&settings, 0x94).unwrap();
        assert_eq!(result.name, "inch");
        assert_eq!(result.units_per_inch, 1.0);
        assert_eq!(result.display_name(), "inch");
        settings[0x130] = 2;
        settings[0x15c] = b'"';
        let result = units(&settings, 0x94).unwrap();
        assert_eq!(result.name, "inch");
        assert_eq!(result.display_name(), "Feet & Inches");
        settings[0x118..0x120].copy_from_slice(&f64::NAN.to_le_bytes());
        assert!(matches!(
            units(&settings, 0x94),
            Err(Error::File { offset: 0x1ac, .. })
        ));
    }
}
