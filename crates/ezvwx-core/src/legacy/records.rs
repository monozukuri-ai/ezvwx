//! Build a private view for the existing ownership and geometry readers.
//! Unknown payloads are never interpreted as a 2022 record just because
//! the object type matches. Only the index retains their source offsets.

use super::tables::Names;
use crate::{Error, IndexedFile, Layout, MAX_STREAM_BYTES};
use std::borrow::Cow;

fn short(b: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes([b[at], b[at + 1]]))
}

// Each source record has already passed the raw profile's minimum size.
// Widen the three link fields, preserving the original name and class keys.
fn header(out: &mut Vec<u8>, b: &[u8], narrow: bool) {
    if narrow {
        for field in b[..12].chunks_exact(4) {
            out.extend_from_slice(field);
            out.extend_from_slice(&[0; 4]);
        }
        out.extend_from_slice(&b[12..30]);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&b[30..40]);
        out.extend_from_slice(&[0; 24]);
    } else {
        out.extend_from_slice(&b[..72]);
        out.extend_from_slice(&[0; 8]);
    }
}

// A legacy framed object has no material word after its saved plan box.
fn frame(out: &mut Vec<u8>, payload: &[u8]) {
    out.extend_from_slice(&payload[..56]);
    out.extend_from_slice(&[0; 4]);
}

fn text(out: &mut Vec<u8>, b: &[u8]) {
    if b.len() < 250 {
        return;
    }
    let styles_at = 250 + 2 * short(b, 0xf4);
    let runs_at = styles_at + 26 * short(b, 0xf6);
    let expected = runs_at + 4 * short(b, 0xf8) + 10 * (short(b, 0x98) + short(b, 0xea));
    if b.len() != expected {
        return;
    }
    frame(out, &b[72..]);
    out.extend_from_slice(&b[128..styles_at]);
    for slot in b[styles_at..runs_at].chunks_exact(26) {
        // Two old point sizes occupy four bytes instead of sixteen. The
        // model size used by the decoder is in the following shared tail.
        out.extend_from_slice(&[0; 16]);
        out.extend_from_slice(&slot[4..]);
    }
    out.extend_from_slice(&b[runs_at..]);
}

fn fonts(out: &mut Vec<u8>, b: &[u8], names: &mut Names) -> Result<(), &'static str> {
    if b.len() < 2 || b.len() != 2 + 262 * short(b, 0) {
        return Err("inconsistent legacy font count");
    }
    out.extend_from_slice(&b[..2]);
    for slot in b[2..].chunks_exact(262) {
        let name = names
            .pascal(&slot[4..260])
            .ok_or("invalid legacy font name")?;
        let mut entry = [0u8; 518];
        for (i, unit) in name.encode_utf16().enumerate() {
            if i >= 255 {
                return Err("legacy font name does not fit a UTF-16 slot");
            }
            entry[4 + 2 * i..6 + 2 * i].copy_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&entry);
    }
    Ok(())
}

fn dimension_2017(out: &mut Vec<u8>, b: &[u8]) {
    // Only automatic labels have been observed. The intervening string
    // buffers use a different encoding from the UTF-16 manual override.
    if b.len() != 596 || b[0x1b0] & 0x80 == 0 {
        return;
    }
    let start = out.len() - 80;
    out.extend_from_slice(&b[72..128]);
    out.resize(start + 0x9c, 0);
    out.extend_from_slice(&b[0x90..0x10e]);
    out.resize(start + 0x24a, 0);
    out.extend_from_slice(&b[0x1ae..0x206]);
    out.resize(start + 0x2e2, 0);
    out.extend_from_slice(&b[0x206..0x254]);
    out.resize(start + 0x350, 0);
}

fn wall(out: &mut Vec<u8>, b: &[u8]) {
    // Keep just the fields checked against the 2022 records. The two
    // layouts differ at several positions inside the object.
    if b.len() < 330 || (b.len() - 330) % 36 != 0 {
        return;
    }
    let start = out.len() - 80;
    out.extend_from_slice(&b[72..128]);
    out.resize(start + 0x9e, 0);
    out.extend_from_slice(&b[0x90..0xb0]);
    out.push(0);
    out.extend_from_slice(&b[0xb0..0xc8]);
    out.resize(start + 0xf7, 0);
    out.extend_from_slice(&b[0xea..0xee]);
}

fn components(out: &mut Vec<u8>, payload: &[u8]) {
    if payload.len() < 2 || payload.len() != 2 + 280 * short(payload, 0) {
        return;
    }
    out.extend_from_slice(&payload[..2]);
    for slot in payload[2..].chunks_exact(280) {
        out.extend_from_slice(&slot[..128]);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&slot[128..]);
    }
}

// In 2018 the 90-byte line type is a reference to a slot in type 30.
// A missing or ambiguous table leaves the reference unresolved. The style
// reader then reports this resource without dropping the rest of the drawing.
fn dash_slots<'a>(index: &'a IndexedFile<'_>) -> Option<&'a [u8]> {
    let mut tables = index
        .records()
        .iter()
        .enumerate()
        .filter(|(_, r)| r.type_code == 30);
    let (id, _) = tables.next()?;
    let b = index.record_bytes(id)?;
    if tables.next().is_some() || b.len() < 74 {
        return None;
    }
    b.get(74..74 + 268 * short(b, 72))
}

fn shared_frame(kind: u8, layout: Layout, len: usize) -> bool {
    let recent = matches!(
        layout,
        Layout::Native2018 | Layout::Export2018 | Layout::Native2019
    );
    match kind {
        5 | 21 => true,
        3 | 4 | 6 | 11 | 13 => layout != Layout::Native2014,
        15 => layout != Layout::Native2014 && len == 268,
        14 => recent && len >= 388,
        31 | 122 => recent,
        63 => recent && len == 836,
        86 => recent && len == 344,
        _ => false,
    }
}

fn body(
    out: &mut Vec<u8>,
    b: &[u8],
    kind: u8,
    layout: Layout,
    names: &mut Names,
    dashes: Option<&[u8]>,
) -> Result<(), &'static str> {
    let narrow = layout == Layout::Native2014;
    let pascal = narrow || layout == Layout::Export2017;
    let payload = &b[if narrow { 40 } else { 72 }..];
    match kind {
        0 if narrow && payload.len() == 4 => {
            out.extend_from_slice(payload);
            out.extend_from_slice(&[0; 4]);
        }
        0 if !narrow && payload.len() == 8 => out.extend_from_slice(payload),
        0 => return Err("unexpected legacy list terminator length"),
        2 if payload.len() == 60 => out.extend_from_slice(payload),
        21 if matches!(layout, Layout::Native2018 | Layout::Export2018)
            && payload.len() >= 60
            && payload.len() == 60 + 36 * short(payload, 58) =>
        {
            frame(out, payload);
            out.extend_from_slice(&payload[56..60]);
            // In 2018 the high two bytes of the type/flags word can be
            // uninitialised. Paired 2022 records confirm the two low bytes
            // and all active control slots, including the radius at +20.
            for v in payload[60..].chunks_exact(36) {
                out.extend_from_slice(&v[..18]);
                out.extend_from_slice(&[0; 2]);
                out.extend_from_slice(&v[20..]);
            }
        }
        _ if payload.len() >= 56 && shared_frame(kind, layout, b.len()) => {
            frame(out, payload);
            out.extend_from_slice(&payload[56..]);
        }
        10 if !narrow => text(out, b),
        47 if !pascal && payload.len() >= 16 && payload.len() == 16 + 136 * short(payload, 0) => {
            out.extend_from_slice(&payload[..9]);
            // The parametric flag is a byte. The next byte can be padding.
            out.push(0);
            out.extend_from_slice(&payload[10..]);
        }
        48 if !pascal && payload.len() >= 6 => {
            out.extend_from_slice(&payload[..4]);
            // There is no per-field flag array here. Data begins at +0x4e.
            out.extend_from_slice(&[0; 2]);
            out.extend_from_slice(&payload[6..]);
        }
        63 if layout == Layout::Export2017 => dimension_2017(out, b),
        66 if !pascal && payload.len() >= 8 => {
            // Legacy hatch count precedes the colour index.
            out.extend_from_slice(&payload[..4]);
            out.extend_from_slice(&payload[6..8]);
            out.extend_from_slice(&payload[4..6]);
            out.extend_from_slice(&payload[8..]);
        }
        68 if !pascal => wall(out, b),
        69 if !pascal => components(out, payload),
        74 if pascal => fonts(out, payload, names)?,
        74 | 94 | 128 => out.extend_from_slice(payload),
        // Only these auxiliary records participate in plan decoding.
        76 if payload.len() == 4
            || payload.starts_with(b"TDMD\x05\0NDCD")
            || (narrow && payload.starts_with(b"TDMD\x02\0NDCD")) =>
        {
            out.extend_from_slice(payload)
        }
        96 if !pascal && b.len() == 346 => out.extend_from_slice(payload),
        96 if b.len() == 90 => {
            let key = short(b, 88);
            let slot = dashes.and_then(|s| s.get(268 * key..268 * (key + 1)));
            if let Some(slot) = slot.filter(|b| short(b, 258) == key) {
                out.extend_from_slice(&payload[..16]);
                out.extend_from_slice(&slot[..258]);
            }
        }
        112 if !pascal && payload.len() >= 42 => out.extend_from_slice(&payload[..42]),
        119 if !pascal => out.extend_from_slice(&payload[..payload.len().min(44)]),
        125 if !narrow && b.len() == 92 => out.extend_from_slice(payload),
        _ => {}
    }
    Ok(())
}

pub(super) fn translate(
    index: &IndexedFile<'_>,
    layout: Layout,
    names: &mut Names,
) -> Result<IndexedFile<'static>, Error> {
    let mut stream = Vec::new();
    let mut starts = Vec::with_capacity(index.records().len() + 1);
    let dashes = if matches!(layout, Layout::Native2018 | Layout::Export2018) {
        dash_slots(index)
    } else {
        None
    };
    for (i, r) in index.records().iter().enumerate() {
        let b = index.record_bytes(i).unwrap();
        let offset = stream.len();
        starts.push(offset);
        header(&mut stream, b, layout == Layout::Native2014);
        body(&mut stream, b, r.type_code, layout, names, dashes)
            .map_err(|reason| Error::stream(r.offset, reason))?;
        if stream.len() > MAX_STREAM_BYTES {
            return Err(Error::stream(r.offset, "legacy view exceeds stream limit"));
        }
        let len = stream.len() - offset;
        stream[offset..offset + 8].copy_from_slice(&(len as u64).to_le_bytes());
    }
    starts.push(stream.len());
    Ok(IndexedFile {
        stream: Cow::Owned(stream),
        records: index.records().to_vec(),
        inspection: index.inspection().clone(),
        translated: Some(starts),
    })
}
