//! Validate image boundaries, dimensions and container structure without
//! allocating a pixel buffer or decompressing the stored picture.

use super::Result;

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes(b[..4].try_into().unwrap())
}

fn be16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}

static PNG_CRC: [u32; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut n = 0;
        while n < 8 {
            c = if c & 1 == 0 {
                c >> 1
            } else {
                (c >> 1) ^ 0xedb8_8320
            };
            n += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

fn crc(bytes: &[u8]) -> u32 {
    let mut c = u32::MAX;
    for &b in bytes {
        c = PNG_CRC[usize::from(c as u8 ^ b)] ^ (c >> 8);
    }
    !c
}

pub(super) fn png(data: &[u8], pixels: [u32; 2]) -> Result<()> {
    let mut rest = data
        .strip_prefix(b"\x89PNG\r\n\x1a\n")
        .ok_or("invalid PNG signature")?;
    let mut header = None;
    let mut palette = false;
    let mut has_data = false;
    let mut data_ended = false;
    let mut compressed = 0;
    let mut zlib = [0u8; 2];
    while rest.len() >= 12 {
        let size = be32(rest) as usize;
        if size > rest.len() - 12 {
            return Err("truncated PNG chunk");
        }
        let tag = &rest[4..8];
        let body = &rest[8..8 + size];
        if !tag.iter().all(u8::is_ascii_alphabetic)
            || crc(&rest[4..8 + size]) != be32(&rest[8 + size..])
        {
            return Err("invalid PNG chunk type or CRC");
        }
        rest = &rest[12 + size..];
        if header.is_none() && tag != b"IHDR" {
            return Err("missing PNG header");
        }
        data_ended |= has_data && tag != b"IDAT";
        match tag {
            b"IHDR" => {
                if header.is_some() || size != 13 || [be32(body), be32(&body[4..])] != pixels {
                    return Err("inconsistent PNG dimensions or header");
                }
                let (depth, color) = (body[8], body[9]);
                if !matches!(
                    (color, depth),
                    (0, 1 | 2 | 4 | 8 | 16) | (3, 1 | 2 | 4 | 8) | (2 | 4 | 6, 8 | 16)
                ) || body[10..12] != [0, 0]
                    || body[12] > 1
                {
                    return Err("invalid PNG image format");
                }
                header = Some((color, depth));
            }
            b"PLTE" => {
                let (color, depth) = header.unwrap();
                if palette
                    || has_data
                    || matches!(color, 0 | 4)
                    || !(3..=768).contains(&size)
                    || size % 3 != 0
                    || (color == 3 && size / 3 > 1 << depth)
                {
                    return Err("invalid PNG palette");
                }
                palette = true;
            }
            b"IDAT" => {
                if data_ended || (matches!(header, Some((3, _))) && !palette) {
                    return Err("invalid PNG data sequence");
                }
                // IDAT boundaries may even split the two-byte zlib header.
                if compressed < 2 {
                    let n = size.min(2 - compressed);
                    zlib[compressed..compressed + n].copy_from_slice(&body[..n]);
                }
                compressed += size;
                has_data = true;
            }
            b"IEND" if size == 0 && compressed >= 8 && rest.is_empty() => {
                if zlib[0] & 15 != 8
                    || zlib[0] >> 4 > 7
                    || zlib[1] & 32 != 0
                    || be16(&zlib) % 31 != 0
                {
                    return Err("invalid PNG compression header");
                }
                return Ok(());
            }
            b"IEND" => return Err("invalid PNG end or missing data"),
            _ if tag[0].is_ascii_uppercase() => return Err("unknown critical PNG chunk"),
            _ => {}
        }
    }
    Err("missing PNG end")
}

// DC and AC Huffman tables have 16 code counts, followed by their symbols.
// Quantization tables contain 64 values of the indicated width.
fn jpeg_tables(mut data: &[u8], huffman: bool) -> Result<()> {
    if data.is_empty() {
        return Err("empty JPEG table segment");
    }
    while let Some((&tag, tail)) = data.split_first() {
        if tag & 15 > 3 || tag >> 4 > 1 {
            return Err("invalid JPEG table selector");
        }
        let n = if huffman {
            let counts = tail.get(..16).ok_or("truncated JPEG Huffman table")?;
            let symbols = counts.iter().map(|v| usize::from(*v)).sum::<usize>();
            if !(1..=256).contains(&symbols) {
                return Err("invalid JPEG Huffman table length");
            }
            16 + symbols
        } else {
            64 << (tag >> 4)
        };
        data = tail.get(n..).ok_or("truncated JPEG table")?;
    }
    Ok(())
}

// Scan bytes can contain stuffed 0xff values and restart markers. Only an
// unescaped marker outside that range can start a new segment.
fn scan_end(mut rest: &[u8]) -> Result<&[u8]> {
    let original = rest.len();
    while let Some(i) = rest.iter().position(|b| *b == 0xff) {
        match rest.get(i + 1) {
            Some(0 | 0xd0..=0xd7) => rest = &rest[i + 2..],
            Some(_) if original > rest.len() - i => return Ok(&rest[i..]),
            _ => break,
        }
    }
    Err("empty or truncated JPEG scan")
}

pub(super) fn jpeg(data: &[u8], pixels: [u32; 2]) -> Result<()> {
    let mut rest = data
        .strip_prefix(&[0xff, 0xd8])
        .ok_or("invalid JPEG signature")?;
    let mut components = 0;
    let mut scanned = false;
    while let Some((&0xff, tail)) = rest.split_first() {
        rest = tail;
        while let Some(tail) = rest.strip_prefix(&[0xff]) {
            rest = tail;
        }
        let (&tag, tail) = rest.split_first().ok_or("truncated JPEG marker")?;
        if tag == 0xd9 && tail.is_empty() && scanned {
            return Ok(());
        }
        if tail.len() < 2 || matches!(tag, 0 | 1 | 0xd0..=0xd9) {
            return Err("unexpected JPEG marker");
        }
        let n = usize::from(be16(tail));
        let body = tail.get(2..n).ok_or("invalid JPEG segment length")?;
        rest = &tail[n..];
        match tag {
            0xc0..=0xc2 => {
                if components != 0
                    || body.len() < 6
                    || body[0] != 8
                    || [u32::from(be16(&body[3..])), u32::from(be16(&body[1..]))] != pixels
                {
                    return Err("inconsistent JPEG frame or dimensions");
                }
                components = usize::from(body[5]);
                if !(1..=4).contains(&components) || body.len() != 6 + 3 * components {
                    return Err("invalid JPEG components");
                }
            }
            0xda => {
                if body.is_empty()
                    || body[0] == 0
                    || usize::from(body[0]) > components
                    || body.len() != 4 + 2 * usize::from(body[0])
                {
                    return Err("invalid JPEG scan header");
                }
                rest = scan_end(rest)?;
                scanned = true;
            }
            0xc4 | 0xdb => jpeg_tables(body, tag == 0xc4)?,
            0xdd if body.len() == 2 => {}
            0xe0..=0xef | 0xfe => {}
            _ => return Err("unsupported JPEG segment"),
        }
    }
    Err("missing JPEG end")
}
