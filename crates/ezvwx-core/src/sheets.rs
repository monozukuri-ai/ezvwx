//! Sheet layers, viewport overrides and coordinate frames.
//!
//! Sheet coordinates are millimetres. A viewport's saved bounds can include
//! annotations or be stale. Only an explicit crop object describes a clip.

use std::collections::{BTreeMap, BTreeSet};

use crate::ownership::Ownership;
use crate::placement::real;
use crate::{IndexedFile, LayerKind, Tables, Transform, Visibility};

mod links;
mod viewport;

pub use links::{DesignViewport, LayerLink, Links};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetIssue {
    pub id: usize,
    pub message: &'static str,
}

#[derive(Debug, Clone)]
pub struct Sheet {
    /// Record ordinal of the type 31 layer.
    pub id: usize,
    pub name: String,
    pub title: String,
    /// Saved drawing area (width, height) in mm, excluding the printer margins.
    pub page_size_mm: Option<[f64; 2]>,
    /// Center of the saved drawing area, in unshifted sheet mm (Y up).
    pub page_center_mm: Option<[f64; 2]>,
    /// Physical medium derived independently from the printer record.
    pub paper_size_mm: Option<[f64; 2]>,
    /// Printer margins in left, bottom, right, top order (mm).
    pub margins_mm: Option<[f64; 4]>,
    /// All direct objects in drawing order, including viewport records.
    pub child_ids: Vec<usize>,
    pub viewports: Vec<Viewport>,
    pub issues: Vec<SheetIssue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayerEntry {
    /// Key from the saved viewport list. It is not the layer record ordinal.
    pub key: u32,
    pub layer_id: Option<usize>,
    pub visibility: Visibility,
    pub flags: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassEntry {
    pub class_id: u32,
    pub visibility: Visibility,
    pub flags: u16,
}

#[derive(Clone, Debug)]
pub struct Viewport {
    pub id: usize,
    pub name: Option<String>,
    pub title: Option<String>,
    pub class_id: u32,
    /// Scale denominator. A scale of 100 places 910 model mm at 9.10 mm.
    pub scale: f64,
    /// Saved extent in sheet mm (min x, min y, max x, max y).
    pub bounds: [f64; 4],
    pub center: [f64; 2],
    /// Design point at the saved extent's center, for supported plan views.
    pub model_center: Option<[f64; 2]>,
    /// View-space x, y offsets before scaling.
    pub shift: [f64; 2],
    pub plan_matrix: [f64; 9],
    pub view_matrix: [f64; 9],
    pub view_translation: [f64; 3],
    pub projection: u16,
    pub render_mode: u16,
    /// Inferred from the ndpv settings. If the value is unknown,
    /// conflicting class overrides stay hidden.
    pub use_embedded_classes: Option<bool>,
    /// Only verified flat Top/Plan views get a 2D model placement.
    pub model_to_sheet: Option<Transform>,
    /// Annotation and crop objects use scaled sheet coordinates.
    pub annotation_to_sheet: Transform,
    /// Saved view geometry already incorporates the viewing direction.
    pub cache_to_sheet: Transform,
    pub layers: Vec<LayerEntry>,
    pub classes: Vec<ClassEntry>,
    /// All type 11 auxiliary groups, including unhandled groups.
    pub group_ids: Vec<usize>,
    pub annotation_group_id: Option<usize>,
    pub crop_group_id: Option<usize>,
    /// Only present when a single cache group exists.
    pub cache_group_id: Option<usize>,
    pub annotation_ids: Vec<usize>,
    pub crop_ids: Vec<usize>,
    /// A checked, axis-aligned rectangular crop in sheet mm. If crop_ids is
    /// non-empty and this is None, the clipping geometry remains unresolved.
    pub crop_bounds: Option<[f64; 4]>,
    pub cache_ids: Vec<usize>,
    /// One parent group per cache object, in cache_ids order.
    pub cache_parent_ids: Vec<usize>,
}

type Decode<T> = Result<T, &'static str>;

fn word(b: &[u8], p: usize) -> u16 {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap())
}

fn key(b: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap())
}

/// These are separate layout changes, not a single shift of the whole record.
#[derive(Clone, Copy)]
struct Offsets {
    page: usize,
    view: usize,
    scale: usize,
    overrides: usize,
}

impl Offsets {
    fn for_version(version: &str) -> Option<Self> {
        let saved = version.split_ascii_whitespace().last()?;
        let (page, view, scale, overrides) = match saved.split('.').next()? {
            // The legacy reader has already widened 2018/19 record frames.
            "VW23" | "195" | "VW24" | "VW27" | "214" | "VW28" | "217" => {
                (0x246, 0x238, 0x2cc, 0x338)
            }
            "VW29" | "220" => (0x246, 0x238, 0x2cc, 0x33c),
            "VW30" | "223" => (0x258, 0x238, 0x2de, 0x34e),
            "VW31" | "228" | "VW32" | "232" => (0x256, 0x23e, 0x2e4, 0x354),
            _ => return None,
        };
        Some(Self {
            page,
            view,
            scale,
            overrides,
        })
    }
}

fn page_size(b: &[u8], start: usize) -> Decode<[f64; 2]> {
    let size = [real(b, start)? * 25.4, real(b, start + 8)? * 25.4];
    if size.iter().all(|&v| v.is_finite() && v > 0.) {
        Ok(size)
    } else {
        Err("invalid sheet drawing area")
    }
}

fn page_center(b: &[u8], start: usize) -> Decode<[f64; 2]> {
    // This pair is stored in inches with Y pointing down.
    let point = [
        real(b, start + 0x24)? * 25.4,
        -real(b, start + 0x2c)? * 25.4,
    ];
    if point.iter().all(|v| v.is_finite()) {
        Ok(point)
    } else {
        Err("invalid sheet page center")
    }
}

fn paper_size(b: &[u8], page: [f64; 2]) -> Decode<([f64; 2], [f64; 4])> {
    b.get(..0x7a).ok_or("truncated printer setup")?;
    let dpi = word(b, 0x76);
    if dpi == 0 || word(b, 0x78) != dpi {
        return Err("unsupported printer resolution");
    }
    let mm = 25.4 / f64::from(dpi);
    let edge = |pos| f64::from(key(b, pos) as i32);
    // Two rectangles, each top, left, bottom, right in printer pixels.
    // Convert each signed edge before taking differences to avoid overflow.
    let dimensions = |p| {
        [
            (edge(p + 12) - edge(p + 4)) * mm,
            (edge(p + 8) - edge(p)) * mm,
        ]
    };
    let physical = dimensions(0x56);
    let printable = dimensions(0x66);
    if (0..2).any(|i| {
        (printable[i] - page[i]).abs() > 1e-6 || physical[i] < printable[i] || physical[i] <= 0.
    }) {
        return Err("printer setup does not match sheet drawing area");
    }
    let margins = [
        (edge(0x6a) - edge(0x5a)) * mm,
        (edge(0x5e) - edge(0x6e)) * mm,
        (edge(0x62) - edge(0x72)) * mm,
        (edge(0x66) - edge(0x56)) * mm,
    ];
    if margins.iter().any(|&edge| edge < 0.) {
        return Err("printer drawing area extends past paper");
    }
    Ok((physical, margins))
}

struct Resources<'a> {
    tables: &'a Tables,
    layers: BTreeMap<u32, Option<usize>>,
    classes: BTreeSet<u32>,
    // Limit repeated expansion of potentially very long name-table strings.
    remaining_name_bytes: usize,
}

impl<'a> Resources<'a> {
    fn new(index: &IndexedFile<'_>, tables: &'a Tables) -> Self {
        let mut layers = BTreeMap::new();
        for layer in &tables.layers {
            if layer.kind == LayerKind::Design {
                let id = key(index.record_bytes(layer.id).unwrap(), 0x1a);
                layers
                    .entry(id)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(layer.id));
            }
        }
        Self {
            tables,
            layers,
            classes: tables.classes.iter().map(|class| class.id).collect(),
            remaining_name_bytes: index.inspection().stream_bytes.saturating_mul(2),
        }
    }
}

pub(crate) fn read(index: &IndexedFile<'_>, tree: &Ownership, tables: &Tables) -> Vec<Sheet> {
    if !tables
        .layers
        .iter()
        .any(|layer| layer.kind == LayerKind::Sheet)
    {
        return Vec::new();
    }
    let offsets = Offsets::for_version(&index.inspection().version_text);
    let mut resources = Resources::new(index, tables);
    let mut sheets = Vec::new();
    let kind = |id: usize| index.records()[id].type_code;
    for layer in tables.layers.iter().filter(|l| l.kind == LayerKind::Sheet) {
        let id = layer.id;
        let mut sheet = Sheet {
            id,
            name: layer.name.clone(),
            title: layer.sheet_title.clone(),
            page_size_mm: None,
            page_center_mm: None,
            paper_size_mm: None,
            margins_mm: None,
            child_ids: tree.children(id).to_vec(),
            viewports: Vec::new(),
            issues: Vec::new(),
        };
        let Some(offsets) = offsets else {
            sheet.issues.push(SheetIssue {
                id,
                message: "unsupported sheet layout",
            });
            sheets.push(sheet);
            continue;
        };
        let data = index.record_bytes(id).unwrap();
        match page_center(data, offsets.page) {
            Ok(center) => sheet.page_center_mm = Some(center),
            Err(message) => sheet.issues.push(SheetIssue { id, message }),
        }
        match page_size(data, offsets.page) {
            Ok(page) => {
                sheet.page_size_mm = Some(page);
                let mut printer = tree.aux(id).iter().copied().filter(|&j| kind(j) == 112);
                if let Some(j) = printer.next() {
                    if printer.next().is_some() {
                        sheet.issues.push(SheetIssue {
                            id,
                            message: "multiple printer setups",
                        });
                    } else {
                        match paper_size(index.record_bytes(j).unwrap(), page) {
                            Ok((size, margins)) => {
                                sheet.paper_size_mm = Some(size);
                                sheet.margins_mm = Some(margins);
                            }
                            Err(message) => sheet.issues.push(SheetIssue { id: j, message }),
                        }
                    }
                }
            }
            Err(message) => sheet.issues.push(SheetIssue { id, message }),
        }
        for &child in &sheet.child_ids {
            if kind(child) == 122 {
                match viewport::read(
                    index,
                    tree,
                    child,
                    offsets,
                    &mut resources,
                    &mut sheet.issues,
                ) {
                    Ok(vp) => sheet.viewports.push(vp),
                    Err(message) => sheet.issues.push(SheetIssue { id: child, message }),
                }
            }
        }
        sheets.push(sheet);
    }
    sheets
}
