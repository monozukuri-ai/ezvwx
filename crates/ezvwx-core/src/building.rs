//! Saved wall data and record attachments. No plug-in code is loaded or run.
use std::collections::{BTreeMap, HashMap};

use crate::ownership::Ownership;
use crate::placement::{point_yx, real};
use crate::{IndexedFile, Tables};

type Result<T> = std::result::Result<T, &'static str>;

pub(crate) fn word(b: &[u8], pos: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(pos..pos + 4)
            .ok_or("truncated reference")?
            .try_into()
            .unwrap(),
    ))
}

fn short(b: &[u8], pos: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        b.get(pos..pos + 2)
            .ok_or("truncated field")?
            .try_into()
            .unwrap(),
    ))
}

fn string(bytes: &[u8]) -> Result<String> {
    if bytes.len() % 2 != 0 {
        return Err("odd length of UTF-16 field");
    }
    let units = bytes
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .take_while(|&u| u != 0);
    char::decode_utf16(units)
        .collect::<std::result::Result<String, _>>()
        .map_err(|_| "invalid field text")
}

#[derive(Debug, Clone, PartialEq)]
pub struct Component {
    pub name: String,
    pub class_id: u32,
    pub left: f64,
    pub right: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Wall {
    pub start: [f64; 2],
    pub end: [f64; 2],
    pub thickness: f64,
    pub bottom: f64,
    pub top: f64,
    pub style_key: u32,
    pub components: Vec<Component>,
}

impl Wall {
    pub(crate) fn decode(b: &[u8]) -> Result<Self> {
        let thickness = real(b, 0xbf)?;
        if thickness <= 0. {
            return Err("invalid wall thickness");
        }
        Ok(Self {
            start: point_yx(b, 0x9e)?,
            end: point_yx(b, 0xae)?,
            thickness,
            top: real(b, 0xc7)?,
            bottom: real(b, 0xcf)?,
            style_key: word(b, 0xf7)?,
            components: Vec::new(),
        })
    }

    pub(crate) fn components(&mut self, b: &[u8]) -> Result<()> {
        let count = usize::from(short(b, 0x50)?);
        // 2022 component slots are 284 bytes. Bytes after each name's NUL
        // may be uninitialised and are never exposed.
        if b.len() != 0x52 + count * 284 {
            return Err("unknown wall component layout");
        }
        let mut components = Vec::with_capacity(count);
        for item in b[0x52..].chunks_exact(284) {
            components.push(Component {
                name: string(&item[..128])?,
                class_id: word(item, 0x86)?,
                left: real(item, 0x8e)?,
                right: real(item, 0x96)?,
            });
        }
        self.components = components;
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Integer(i32),
    Number(f64),
    Boolean(bool),
    Color(u16),
    String(String),
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub field_type: u16,
    pub value: Value,
}

#[derive(Debug)]
pub struct Attachment {
    pub id: usize,
    pub format_id: usize,
    pub key: u32,
    pub name: Option<String>,
    pub parametric: bool,
    /// An unreadable field does not discard the object's saved 2D geometry.
    pub fields: Result<Vec<Field>>,
}

fn decode_fields(format: &[u8], b: &[u8], budget: &mut usize) -> Result<Vec<Field>> {
    let count = usize::from(short(format, 0x50)?);
    let flags = usize::from(short(b, 0x54)?);
    if (flags != 0 && flags != count) || format.len() != 0x60 + 136 * count {
        return Err("inconsistent record field count");
    }
    let data = b.get(0x56 + flags..).ok_or("missing record field values")?;
    // Bound expansion in case multiple fields refer to a shared string.
    *budget = budget
        .checked_sub(136 * count)
        .ok_or("record field budget exceeded")?;
    let mut fields = Vec::with_capacity(count);
    for slot in format[0x60..].chunks_exact(136) {
        let field_type = short(slot, 0)?;
        let p = usize::from(short(slot, 2)?);
        let value = match field_type {
            1 | 16 | 23..=27 | 29 | 30 => Value::Integer(word(data, p)? as i32),
            2 => Value::Boolean(short(data, p)? != 0),
            28 => Value::Color(short(data, p)?),
            3 | 7 | 10 | 11 | 20..=22 => Value::Number(real(data, p)?),
            4 | 8 | 9 | 14 | 18 | 19 => {
                let size = word(data, p)? as usize;
                let start = word(data, p + 4)? as usize;
                let bytes = data
                    .get(start..)
                    .and_then(|s| s.get(..size))
                    .ok_or("record string outside pool")?;
                *budget = budget
                    .checked_sub(size)
                    .ok_or("record string budget exceeded")?;
                Value::String(string(bytes)?)
            }
            _ => return Err("unknown record field type"),
        };
        fields.push(Field {
            name: string(&slot[8..])?,
            field_type,
            value,
        });
    }
    Ok(fields)
}

/// Only type-48 records attached to actual objects are included. Format
/// defaults and unrelated resources are not object parameters.
#[derive(Debug, Default)]
pub struct Attachments {
    pub items: BTreeMap<usize, Attachment>,
}

impl Attachments {
    pub(crate) fn read(index: &IndexedFile<'_>, tables: &Tables, tree: &Ownership) -> Self {
        let mut formats = HashMap::new();
        let mut items = BTreeMap::new();
        let mut budget = 128 * 1024 * 1024;
        for (id, rec) in index.records().iter().enumerate() {
            if rec.type_code == 47 {
                let b = index.record_bytes(id).unwrap();
                let key = word(b, 0x1a).unwrap();
                formats
                    .entry(key)
                    .and_modify(|id| *id = None)
                    .or_insert(Some(id));
            }
        }
        for (parent, r) in index.records().iter().enumerate() {
            if !matches!(r.type_code, 15 | 68 | 86) {
                continue;
            }
            for &id in tree.aux(parent) {
                if index.records()[id].type_code != 48 {
                    continue;
                }
                let b = index.record_bytes(id).unwrap();
                let Ok(key) = word(b, 0x50) else { continue };
                let Some(&Some(format_id)) = formats.get(&key) else {
                    continue;
                };
                let format = index.record_bytes(format_id).unwrap();
                items.insert(
                    id,
                    Attachment {
                        id,
                        format_id,
                        key,
                        name: tables.names.get(&key).cloned(),
                        parametric: short(format, 0x58) == Ok(1),
                        fields: decode_fields(format, b, &mut budget),
                    },
                );
            }
        }
        Self { items }
    }
}
