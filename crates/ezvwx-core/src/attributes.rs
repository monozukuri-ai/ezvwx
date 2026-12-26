//! Common drawing attributes and resource references in the 2022 layout.
//!
//! Colour indices and signed resource references are document-local. Keep the
//! original values even after resolving class defaults.

use std::collections::{BTreeMap, BTreeSet};

use crate::{IndexedFile, Profile};

mod palette;
mod resources;
#[cfg(test)]
mod tests;
pub use palette::Color;
pub use resources::{Hatch, HatchLine, LineType};

pub const BY_CLASS_LINE_WEIGHT: u16 = 0x08;
pub const BY_CLASS_PEN_COLOR: u16 = 0x10;
pub const BY_CLASS_LINE_STYLE: u16 = 0x20;
pub const BY_CLASS_FILL_COLOR: u16 = 0x40;
pub const BY_CLASS_FILL_PATTERN: u16 = 0x80;
pub const BY_CLASS_FILL: u16 = BY_CLASS_FILL_COLOR | BY_CLASS_FILL_PATTERN;
/// Only both opacity flags together have been checked against a styled class.
pub const BY_CLASS_OPACITY: u16 = 0x300;
pub const BY_CLASS_MASK: u16 = BY_CLASS_LINE_WEIGHT
    | BY_CLASS_PEN_COLOR
    | BY_CLASS_LINE_STYLE
    | BY_CLASS_FILL
    | BY_CLASS_OPACITY;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    /// 0: no outline, 2: solid, negative: line type reference.
    pub line_style: i32,
    pub line_weight_mils: u16,
    pub pen_fore: u16,
    pub pen_back: u16,
    pub fill_fore: u16,
    pub fill_back: u16,
    /// 0: none, 1: solid background, positive: pattern, negative: fill resource.
    pub fill_pattern: i32,
    pub pen_opacity: u8,
    pub fill_opacity: u8,
}

impl Style {
    pub fn line_weight_mm(&self) -> f64 {
        f64::from(self.line_weight_mils) * 0.0254
    }

    pub fn line_type_id(&self) -> Option<u32> {
        (self.line_style < 0).then(|| self.line_style.unsigned_abs())
    }

    pub fn fill_id(&self) -> Option<u32> {
        (self.fill_pattern < 0).then(|| self.fill_pattern.unsigned_abs())
    }

    /// The class record has a different field order from the drawable.
    fn class(bytes: &[u8]) -> Option<Self> {
        bytes.get(..0x67)?;
        Some(Self {
            fill_fore: word(bytes, 0x52),
            fill_back: word(bytes, 0x54),
            pen_fore: word(bytes, 0x56),
            pen_back: word(bytes, 0x58),
            line_style: signed(bytes, 0x5a),
            line_weight_mils: u16::from(bytes[0x5e]),
            fill_pattern: signed(bytes, 0x60),
            fill_opacity: bytes[0x65],
            pen_opacity: bytes[0x66],
        })
    }

    fn drawable(bytes: &[u8]) -> Option<Self> {
        bytes.get(..0x68)?;
        Some(Self {
            line_style: signed(bytes, 0x50),
            // The adjacent +0x55 varies even on zero-weight placeholders.
            line_weight_mils: u16::from(bytes[0x54]),
            fill_fore: word(bytes, 0x56),
            fill_back: word(bytes, 0x58),
            pen_fore: word(bytes, 0x5a),
            pen_back: word(bytes, 0x5c),
            fill_opacity: bytes[0x5e],
            pen_opacity: bytes[0x5f],
            fill_pattern: signed(bytes, 0x64),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attributes {
    /// Complete saved mask, including flags not interpreted here.
    pub by_class: u16,
    pub local: Style,
    /// For each unresolved field this retains the saved placeholder.
    pub effective: Style,
    /// Subset of BY_CLASS_MASK that could not be resolved.
    pub unresolved: u16,
}

impl Attributes {
    pub fn other_flags(&self) -> u16 {
        self.by_class & !BY_CLASS_MASK
    }

    fn resolve(local: Style, by_class: u16, class: Option<&Style>) -> Self {
        let mut effective = local;
        let mut unresolved = by_class & BY_CLASS_MASK;
        if let Some(src) = class {
            if by_class & BY_CLASS_LINE_WEIGHT != 0 {
                effective.line_weight_mils = src.line_weight_mils;
            }
            if by_class & BY_CLASS_PEN_COLOR != 0 {
                effective.pen_fore = src.pen_fore;
                effective.pen_back = src.pen_back;
            }
            if by_class & BY_CLASS_LINE_STYLE != 0 {
                effective.line_style = src.line_style;
            }
            if by_class & BY_CLASS_FILL_COLOR != 0 {
                effective.fill_fore = src.fill_fore;
                effective.fill_back = src.fill_back;
            }
            if by_class & BY_CLASS_FILL_PATTERN != 0 {
                effective.fill_pattern = src.fill_pattern;
            }
            unresolved &= BY_CLASS_OPACITY;
            if unresolved == BY_CLASS_OPACITY {
                effective.pen_opacity = src.pen_opacity;
                effective.fill_opacity = src.fill_opacity;
                unresolved = 0;
            }
        }
        Self {
            by_class,
            local,
            effective,
            unresolved,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StyleIssue {
    /// Record ordinal in the expanded stream.
    pub id: usize,
    pub message: &'static str,
}

/// All maps except the palette use name-table keys, not record ordinals.
#[derive(Debug, Default)]
pub struct StyleBook {
    pub colors: BTreeMap<u16, Color>,
    pub classes: BTreeMap<u32, Style>,
    pub line_types: BTreeMap<u32, LineType>,
    pub hatches: BTreeMap<u32, Hatch>,
    /// Resource type numbers, including undecoded tile, image and gradient fills.
    pub fills: BTreeMap<u32, u8>,
    pub issues: Vec<StyleIssue>,
}

impl StyleBook {
    /// Read resources from a supported Snappy layout or a translated legacy view.
    /// Use `Document::parse` to read styles in uncompressed drawings.
    /// A broken or ambiguous resource does not suppress unrelated geometry.
    pub fn read(index: &IndexedFile<'_>) -> Self {
        let mut book = Self::default();
        if index.inspection().profile != Profile::Snappy64 && index.translated.is_none() {
            return book;
        }
        let compact_names = index.translated.is_some()
            && (index.inspection().profile == Profile::Raw32
                || index.inspection().version_text == "VectorWorks 191");
        let mut seen = BTreeSet::new();
        let mut palette_seen = false;
        for (id, rec) in index.records().iter().enumerate() {
            let kind = rec.type_code;
            if !matches!(kind, 66 | 76 | 94 | 96 | 108 | 119 | 120) {
                continue;
            }
            let bytes = index.record_bytes(id).unwrap();
            let result = if kind == 76 {
                let signature = bytes.get(0x50..0x5a);
                if signature != Some(b"TDMD\x05\x00NDCD")
                    && !(compact_names && signature == Some(b"TDMD\x02\x00NDCD"))
                {
                    continue;
                }
                if palette_seen {
                    book.colors.clear();
                    Err("multiple document colour tables")
                } else {
                    palette_seen = true;
                    let read = if compact_names {
                        palette::read_compact
                    } else {
                        palette::read
                    };
                    read(bytes).map(|colors| book.colors = colors)
                }
            } else {
                let key = unsigned(bytes, 0x1a);
                // Type 119 is also used for resource thumbnails (1 and 2).
                if kind == 119 && (key == 0 || bytes.get(0x7b) != Some(&0)) {
                    continue;
                }
                if !seen.insert(key) {
                    book.line_types.remove(&key);
                    book.classes.remove(&key);
                    book.hatches.remove(&key);
                    book.fills.remove(&key);
                    Err("ambiguous style resource name index")
                } else {
                    book.resource(id, key, kind, bytes)
                }
            };
            if let Err(message) = result {
                book.issues.push(StyleIssue { id, message });
            }
        }
        book
    }

    fn resource(
        &mut self,
        id: usize,
        key: u32,
        kind: u8,
        bytes: &[u8],
    ) -> Result<(), &'static str> {
        match kind {
            94 => {
                let style = Style::class(bytes).ok_or("truncated class attributes")?;
                self.classes.insert(key, style);
            }
            96 => {
                self.line_types.insert(key, LineType::read(id, bytes)?);
            }
            66 | 108 | 119 | 120 => {
                self.fills.insert(key, kind);
                if kind == 66 {
                    self.hatches.insert(key, Hatch::read(id, bytes)?);
                }
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// Decode the common attributes of a known drawable, using its own class.
    /// Resources and metadata have different payloads and must not be passed in.
    pub fn decode(&self, bytes: &[u8], class_id: u32) -> Option<Attributes> {
        let local = Style::drawable(bytes)?;
        Some(Attributes::resolve(
            local,
            word(bytes, 0x24),
            self.classes.get(&class_id),
        ))
    }
}

// Helpers used only within bounds-checked record prefixes and table sections.
fn word(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn signed(bytes: &[u8], offset: usize) -> i32 {
    i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn unsigned(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}
