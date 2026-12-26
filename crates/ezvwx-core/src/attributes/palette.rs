use super::{unsigned, word};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct Color {
    /// An RGB approximation for drawing, without colour-profile correction.
    pub rgb: [u8; 3],
    /// The original document colour in cyan, magenta, yellow, black order.
    pub cmyk: [f32; 4],
    pub name: Option<String>,
}

/// The ten sections of TDMD/NDCD, indexed by the one-based section number.
/// Each directory entry points to a six-byte element-type and count header.
fn sections(bytes: &[u8]) -> Result<[&[u8]; 11], &'static str> {
    let data = bytes.get(0x60..).ok_or("truncated colour table")?;
    if word(bytes, 0x5a) != 10
        || data.len() < 66
        || unsigned(bytes, 0x5c) as usize != data.len() - 6
    {
        return Err("unsupported colour table directory");
    }
    let mut result: [Option<&[u8]>; 11] = [None; 11];
    let mut previous_end = 66;
    for entry in data[..60].chunks_exact(6) {
        let key = usize::from(word(entry, 0));
        let start = unsigned(entry, 2) as usize;
        if !(1..=10).contains(&key) || result[key].is_some() || start < previous_end {
            return Err("invalid colour table section index or overlap");
        }
        let field = data
            .get(start..)
            .filter(|s| s.len() >= 6)
            .ok_or("colour section outside record")?;
        let (tag, size) = if key == 6 || key == 10 {
            (1, 1)
        } else {
            (8, 4)
        };
        let count = unsigned(field, 2) as usize;
        if word(field, 0) != tag || count > (field.len() - 6) / size {
            return Err("invalid colour section type or count");
        }
        let end = 6 + count * size;
        result[key] = Some(&field[6..end]);
        previous_end = start + end;
    }
    Ok(result.map(|s| s.unwrap_or_default()))
}

fn name(pool: &[u8], offset: usize, len: usize) -> Result<Option<String>, &'static str> {
    if offset % 2 != 0 || len % 2 != 0 || len < 2 {
        return Err("invalid colour name offset or length");
    }
    let text = pool
        .get(offset..)
        .and_then(|tail| tail.get(..len))
        .and_then(|field| field.strip_suffix(&[0, 0]))
        .ok_or("colour name outside string pool or unterminated")?;
    if text.is_empty() {
        return Ok(None);
    }
    let units = text
        .chunks_exact(2)
        .map(|x| u16::from_le_bytes([x[0], x[1]]));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map(Some)
        .map_err(|_| "invalid UTF-16 colour name")
}

pub(super) fn read(bytes: &[u8]) -> Result<BTreeMap<u16, Color>, &'static str> {
    read_colors(bytes, false)
}

/// The 2014/2017 pools contain byte ranges without a UTF-16 terminator.
/// Only ASCII names have been verified in these palettes.
pub(super) fn read_compact(bytes: &[u8]) -> Result<BTreeMap<u16, Color>, &'static str> {
    read_colors(bytes, true)
}

fn read_colors(bytes: &[u8], compact: bool) -> Result<BTreeMap<u16, Color>, &'static str> {
    let parts = sections(bytes)?;
    if parts[1].len() != 4 || parts[9].len() != 4 {
        return Err("invalid colour table size fields");
    }
    let count = unsigned(parts[1], 0) as usize;
    if count > usize::from(u16::MAX) + 1
        || [2, 3, 4, 5, 7, 8]
            .into_iter()
            .any(|key| parts[key].len() < count * 4)
        || parts[6].len() < count
    {
        return Err("invalid document colour count");
    }
    let pool = parts[10]
        .get(..unsigned(parts[9], 0) as usize)
        .ok_or("truncated colour name pool")?;
    let mut colors = BTreeMap::new();
    // Reused empty names are common. Bound total non-empty string expansion
    // separately so repeated references to a long name cannot multiply memory.
    let mut remaining = pool.len();
    for i in 0..count {
        let index = i * 4;
        let cmyk = [2, 3, 4, 5].map(|key| f32::from_bits(unsigned(parts[key], index)));
        if !cmyk.iter().all(|x| (0.0..=1.0).contains(x)) {
            return Err("invalid CMYK component");
        }
        let [c, m, y, k] = cmyk;
        let rgb = [c, m, y]
            .map(|ink| (255.0 * (1.0 - f64::from(ink)) * (1.0 - f64::from(k))).round() as u8);
        let start = unsigned(parts[7], index) as usize;
        let len = unsigned(parts[8], index) as usize;
        let used = if compact { len } else { len.saturating_sub(2) };
        remaining = remaining
            .checked_sub(used)
            .ok_or("excessive colour name references")?;
        let name = if compact {
            let bytes = pool
                .get(start..)
                .and_then(|tail| tail.get(..len))
                .ok_or("legacy colour name outside string pool")?;
            if bytes.is_empty() {
                None
            } else if bytes.is_ascii() {
                Some(String::from_utf8(bytes.to_vec()).unwrap())
            } else {
                Some(bytes.escape_ascii().to_string())
            }
        } else {
            name(pool, start, len)?
        };
        colors.insert(i as u16, Color { rgb, cmyk, name });
    }
    Ok(colors)
}
