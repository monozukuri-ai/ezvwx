//! Saved worksheet images. No evaluation of formulas or database criteria.
//! A type 56 placement names a type 18 definition. One optional type 60
//! auxiliary record replaces its database header with saved detail rows.
use crate::ownership::Ownership;
use crate::placement::{point_yx, real};
use crate::{IndexedFile, Tables};
use std::collections::HashMap;
use std::sync::Arc;

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid worksheet directory";
const CELL: &str = "unsupported worksheet cell";
const ROWS: &str = "unsupported worksheet rows";

#[derive(Clone, Debug, PartialEq)]
pub struct Worksheet {
    /// Upper left corner, full width to the right and full height downwards.
    pub origin: [f64; 2],
    pub axis_x: [f64; 2],
    pub axis_y: [f64; 2],
    pub table: Arc<Table>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub definition_id: usize,
    pub database_id: Option<usize>,
    pub name: Option<String>,
    pub column_widths_pt: Vec<u16>,
    pub row_heights_pt: Vec<u16>,
    pub cells: Vec<Cell>,
}

impl Table {
    pub(crate) fn units(&self) -> usize {
        let grid = (1 + self.column_widths_pt.len()) * (1 + self.row_heights_pt.len());
        grid * 8
            + self
                .cells
                .iter()
                .map(|c| 16 + c.text.as_ref().map_or(0, String::len))
                .sum::<usize>()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    /// All indices are one-based. Row refers to the displayed grid.
    pub row: usize,
    pub column: usize,
    pub column_span: usize,
    pub font_index: u16,
    pub raw_font_index: u16,
    pub size_pt: u16,
    pub source_row: usize,
    pub subrow: Option<usize>,
    pub kind: &'static str,
    pub text: Option<String>,
    pub number: Option<f64>,
}

fn short(b: &[u8], p: usize) -> Result<u16> {
    Ok(u16::from_le_bytes(
        b.get(p..p + 2).ok_or(INVALID)?.try_into().unwrap(),
    ))
}

fn word(b: &[u8], p: usize) -> Result<u32> {
    Ok(u32::from_le_bytes(
        b.get(p..p + 4).ok_or(INVALID)?.try_into().unwrap(),
    ))
}

// Skip sparse entries only. The final offset must consume the record exactly.
// Index zero in the row-major grid is the unused top left corner.
struct Grid<'a> {
    width: usize,
    height: usize,
    slots: Vec<Option<&'a [u8]>>,
}

impl<'a> Grid<'a> {
    fn read(b: &'a [u8], size: usize, base: usize) -> Result<Self> {
        let width = short(b, size)? as usize;
        let height = short(b, size + 2)? as usize;
        let count = (width + 1).checked_mul(height + 1).ok_or(INVALID)?;
        if width == 0 || height == 0 || count > 16_384 {
            return Err(INVALID);
        }
        let data = b.get(base..).ok_or(INVALID)?;
        let header = 8 + count * 8;
        if data.len() < header || word(data, header - 4)? as usize != data.len() {
            return Err(INVALID);
        }
        let mut slots = vec![None; count];
        let mut end = data.len();
        for k in (1..count).rev() {
            let pos = word(data, 8 * k + 4)? as usize;
            if pos != 0 {
                if pos < header || pos >= end {
                    return Err(INVALID);
                }
                slots[k] = Some(&data[pos..end]);
                end = pos;
            }
        }
        if end != header {
            return Err(INVALID);
        }
        Ok(Self {
            width,
            height,
            slots,
        })
    }

    fn row(&self, r: usize) -> &[Option<&'a [u8]>] {
        &self.slots[r * (self.width + 1)..(r + 1) * (self.width + 1)]
    }
}

fn string(b: &[u8], n: usize) -> Result<Option<String>> {
    if n == 0 && (b.is_empty() || b == [0, 0]) {
        return Ok(None);
    }
    if n > 32_768 || b.len() != 2 * n {
        return Err(CELL);
    }
    let text = char::decode_utf16(b.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])))
        .collect::<std::result::Result<String, _>>()
        .map_err(|_| CELL)?;
    if text.contains('\0') {
        return Err(CELL);
    }
    Ok(Some(text))
}

impl Table {
    fn add_row(
        &mut self,
        row: &[Option<&[u8]>],
        source_row: usize,
        subrow: Option<usize>,
        header: &[Option<&[u8]>],
    ) -> Result<()> {
        let head = row[0].ok_or(ROWS)?;
        let detail = subrow.is_some();
        let expected = if detail { (3, 12) } else { (2, 8) };
        let height = short(head, 2)?;
        if (short(head, 0)?, head.len()) != expected || height == 0 {
            return Err(ROWS);
        }
        self.row_heights_pt.push(height);
        let mut merged_end = 0;
        for (column, slot) in row.iter().enumerate().skip(1) {
            let Some(b) = slot else { continue };
            let tag = *b.get(106).ok_or(CELL)?;
            let n = word(b, 108)? as usize;
            let mut column_span = 1;
            if b[17] != 0 {
                let first = short(b, 22)? as usize;
                let last = short(b, 24)? as usize;
                if b[17] != 1
                    || detail
                    || first == 0
                    || first > column
                    || column > last
                    || last >= row.len()
                    || short(b, 18)? as usize != source_row
                    || short(b, 20)? as usize != source_row
                {
                    return Err(CELL);
                }
                if column == first {
                    if row[first..=last]
                        .iter()
                        .any(|entry| entry.and_then(|p| p.get(17..26)) != Some(&b[17..26]))
                    {
                        return Err(CELL);
                    }
                    column_span = last - first + 1;
                    merged_end = last;
                } else if column > merged_end || tag != 0 || n != 0 {
                    return Err(CELL);
                }
            }
            let raw_font_index = short(b, 4)?;
            // Type 60 detail rows use 0xffff for the font inherited from the
            // corresponding database formula cell in the type 18 header.
            let font_index = if detail && raw_font_index == u16::MAX {
                header
                    .get(column)
                    .copied()
                    .flatten()
                    .and_then(|h| short(h, 4).ok())
                    .unwrap_or(raw_font_index)
            } else {
                raw_font_index
            };
            let mut cell = Cell {
                row: self.row_heights_pt.len(),
                column,
                column_span,
                font_index,
                raw_font_index,
                size_pt: short(b, 6)?,
                source_row,
                subrow,
                kind: "text",
                text: None,
                number: None,
            };
            match (detail, tag) {
                (true, 5) => {
                    let data = b[112..].strip_suffix(&[0, 0]).ok_or(CELL)?;
                    cell.text = string(data, n)?;
                }
                (true, 0) if b.len() == 116 => {
                    cell.kind = "number";
                    cell.number = Some(real(b, 108)?);
                }
                (false, 0) => cell.text = string(b.get(146..).ok_or(CELL)?, n)?,
                (false, 1 | 2) if n > 0 && b.len().checked_sub(146) == Some(n) => {
                    cell.kind = if tag == 1 { "formula" } else { "number" };
                    cell.number = Some(match b[112] {
                        0 => real(b, 114)?,
                        7 => f64::from(word(b, 114)? as i32),
                        _ => return Err(CELL),
                    });
                }
                _ => return Err(CELL),
            }
            if cell.text.is_some() || cell.number.is_some() {
                self.cells.push(cell);
            }
        }
        Ok(())
    }

    fn read(
        definition_id: usize,
        name: Option<String>,
        b: &[u8],
        database: Option<(usize, &[u8])>,
    ) -> Result<Self> {
        let grid = Grid::read(b, 0xc0, 0x222)?;
        let mut result = Self {
            definition_id,
            name,
            database_id: database.map(|x| x.0),
            column_widths_pt: Vec::new(),
            row_heights_pt: Vec::new(),
            cells: Vec::new(),
        };
        for slot in &grid.row(0)[1..] {
            let col = slot.ok_or(INVALID)?;
            let width = short(col, 2)?;
            if col.len() != 6 || short(col, 0)? != 1 || width == 0 {
                return Err(INVALID);
            }
            result.column_widths_pt.push(width);
        }
        let mut details = database;
        for r in 1..=grid.height {
            let row = grid.row(r);
            if short(row[0].ok_or(ROWS)?, 0)? == 4 {
                let (_, data) = details.take().ok_or(ROWS)?;
                let db = Grid::read(data, 0x8c, 0x90)?;
                if db.width != grid.width {
                    return Err(ROWS);
                }
                for j in 1..=db.height {
                    result.add_row(db.row(j), r, Some(j), row)?;
                }
            } else {
                result.add_row(row, r, None, &[])?;
            }
        }
        if details.is_some() {
            return Err(ROWS);
        }
        Ok(result)
    }
}

#[derive(Default)]
pub(crate) struct Catalog {
    definitions: HashMap<u32, Option<usize>>,
    cache: HashMap<usize, Result<Arc<Table>>>,
}

impl Catalog {
    pub(crate) fn register(&mut self, id: usize, b: &[u8]) {
        if let Ok(key @ 1..) = word(b, 0x1a) {
            self.definitions
                .entry(key)
                .and_modify(|slot| *slot = None)
                .or_insert(Some(id));
        }
    }

    pub(crate) fn decode(
        &mut self,
        index: &IndexedFile<'_>,
        tree: &Ownership,
        tables: &Tables,
        b: &[u8],
    ) -> Result<Worksheet> {
        const PLACEMENT: &str = "unsupported worksheet placement";
        if b.len() != 0xc0
            || b[0x68..0x88] != b[0x90..0xb0]
            || real(b, 0xb0)? != 1.
            || real(b, 0xb8)? != 0.
        {
            return Err(PLACEMENT);
        }
        let key = word(b, 0x8c)?;
        let id = self
            .definitions
            .get(&key)
            .copied()
            .flatten()
            .ok_or("missing or ambiguous worksheet definition")?;
        let table = self
            .cache
            .entry(id)
            .or_insert_with(|| {
                let mut aux = tree
                    .aux(id)
                    .iter()
                    .copied()
                    .filter(|&j| index.records()[j].type_code == 60);
                let db = aux.next().map(|j| (j, index.record_bytes(j).unwrap()));
                if aux.next().is_some() {
                    return Err(ROWS);
                }
                Table::read(
                    id,
                    tables.names.get(&key).cloned(),
                    index.record_bytes(id).unwrap(),
                    db,
                )
                .map(Arc::new)
            })
            .clone()?;
        let origin = point_yx(b, 0x68)?;
        let other = point_yx(b, 0x78)?;
        let width = other[0] - origin[0];
        let height = origin[1] - other[1];
        let total = |sizes: &[u16]| sizes.iter().map(|&x| f64::from(x)).sum::<f64>();
        let expected = width * (total(&table.row_heights_pt) / total(&table.column_widths_pt));
        if width <= 0.
            || height <= 0.
            || !width.is_finite()
            || !height.is_finite()
            || (expected - height).abs() > 1e-6
        {
            return Err("worksheet size does not match saved grid");
        }
        Ok(Worksheet {
            origin,
            axis_x: [width, 0.],
            axis_y: [0., -height],
            table,
        })
    }
}
