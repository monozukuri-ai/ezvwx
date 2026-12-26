//! Embedded PNG and JPEG pictures (type 14), including saved crop boundaries.
//! The compressed image is retained verbatim. Decoding pixels is left to the
//! consumer.

use crate::ownership::Ownership;
use crate::placement::real;
use crate::shapes::{decode_shape, Shape};
use crate::{Geometry, IndexedFile, Transform};
use std::sync::Arc;

mod formats;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, PartialEq)]
pub struct Raster {
    pub mime_type: &'static str,
    /// Complete compressed file, excluding the VWX descriptor and padding.
    pub data: Arc<[u8]>,
    pub pixels: [u32; 2],
    /// Lower left corner of the entire image in the owner's coordinates.
    pub origin: [f64; 2],
    /// Vectors covering the entire width and height, in millimetres.
    pub axis_x: [f64; 2],
    pub axis_y: [f64; 2],
    /// Crop relative to the original image. Lower left is (0,0), upper
    /// right is (1,1). A boundary can extend beyond the image.
    pub crop: Option<Shape>,
}

impl std::fmt::Debug for Raster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Raster")
            .field("mime_type", &self.mime_type)
            .field("bytes", &self.data.len())
            .field("pixels", &self.pixels)
            .field("origin", &self.origin)
            .field("axis_x", &self.axis_x)
            .field("axis_y", &self.axis_y)
            .field("crop", &self.crop)
            .finish()
    }
}

// Both helpers are used within the length-checked fixed header.
fn short(b: &[u8], pos: usize) -> u16 {
    u16::from_le_bytes(b[pos..pos + 2].try_into().unwrap())
}

fn word(b: &[u8], pos: usize) -> u32 {
    u32::from_le_bytes(b[pos..pos + 4].try_into().unwrap())
}

fn descriptor(b: &[u8], pixels: [u32; 2]) -> Result<(&'static str, &[u8])> {
    let size = word(b, 0x13a) as usize;
    let depth = short(b, 0x130);
    let stored_depth = short(b, 0x18c);
    if pixels.contains(&0)
        || depth == 0
        || pixels != [u32::from(short(b, 0x15a)), u32::from(short(b, 0x15c))]
        || !(depth == stored_depth || (depth == 8 && stored_depth == 40))
    {
        return Err("inconsistent raster descriptor");
    }
    match (size, short(b, 0x18e)) {
        (86, 0xffff) => {}
        // Indexed images additionally carry an 8-byte color table header and
        // 256 entries of eight bytes. The count is stored minus one.
        (2142, 0) if b.len() >= 0x998 && depth == 8 && short(b, 0x196) == 255 => {}
        _ => return Err("unsupported raster descriptor or color table"),
    }
    let n = word(b, 0x166) as usize;
    let payload = &b[0x13a + size..];
    // An odd byte count has one extra storage byte of unspecified value.
    if n == 0 || n > payload.len() || payload.len() - n != n % 2 {
        return Err("raster payload length does not match record");
    }
    let data = &payload[..n];
    let mime = match &b[0x13e..0x142] {
        b" gnp" => {
            formats::png(data, pixels)?;
            "image/png"
        }
        b"gepj" => {
            formats::jpeg(data, pixels)?;
            "image/jpeg"
        }
        _ => return Err("unsupported raster codec"),
    };
    Ok((mime, data))
}

/// Decode the full image. A type 14 record alone cannot identify a crop.
pub(crate) fn decode(b: &[u8]) -> Result<Raster> {
    if b.len() < 0x190 {
        return Err("truncated raster header");
    }
    // X, Y, Z directions and the top left corner, followed by the two lengths.
    let mut frame = [0.; 14];
    for (i, v) in frame.iter_mut().enumerate() {
        *v = real(b, 0x8c + i * 8)?;
    }
    let [xx, xy, xz, yx, yy, yz, zx, zy, _, x, y, _, width, height] = frame;
    if width <= 0. || height <= 0. || [xz, yz, zx, zy].iter().any(|z| z.abs() > 1e-8) {
        return Err("invalid or non-planar raster frame");
    }
    let axis_x = [xx * width, xy * width];
    let axis_y = [yx * height, yy * height];
    let origin = [x - axis_y[0], y - axis_y[1]];
    Transform([
        axis_x[0], axis_x[1], axis_y[0], axis_y[1], origin[0], origin[1],
    ])
    .checked()?;
    let pixels = [word(b, 0x128), word(b, 0x12c)];
    let (mime_type, data) = descriptor(b, pixels)?;
    Ok(Raster {
        mime_type,
        data: Arc::from(data),
        pixels,
        origin,
        axis_x,
        axis_y,
        crop: None,
    })
}

fn bounds(b: &[u8]) -> Result<[f64; 4]> {
    Ok([
        real(b, 0x68)?,
        real(b, 0x70)?,
        real(b, 0x78)?,
        real(b, 0x80)?,
    ])
}

// VWX saves the transformed corners of the local crop box, even for a circle.
fn check_bounds(b: &[u8], image: &Raster, rect: [f64; 4]) -> Result<()> {
    let [top, left, bottom, right] = rect;
    if top <= bottom || right <= left {
        return Err("empty raster crop");
    }
    let [xx, xy] = image.axis_x;
    let [yx, yy] = image.axis_y;
    let [x, y] = image.origin;
    let t = Transform([xx, xy, yx, yy, x, y]);
    let mut projected = [
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ];
    for u in [left, right] {
        for v in [bottom, top] {
            let [x, y] = t.point([u, v]);
            if !x.is_finite() || !y.is_finite() {
                return Err("non-finite raster corner");
            }
            projected[0] = projected[0].max(y);
            projected[1] = projected[1].min(x);
            projected[2] = projected[2].min(y);
            projected[3] = projected[3].max(x);
        }
    }
    let saved = bounds(b)?;
    if saved != [0.; 4]
        && saved
            .into_iter()
            .zip(projected)
            .any(|(s, p)| (s - p).abs() > 0.001)
    {
        return Err("raster frame or crop disagrees with saved bounds");
    }
    Ok(())
}

pub(crate) fn decode_record(
    index: &IndexedFile<'_>,
    tree: &Ownership,
    id: usize,
) -> Result<Raster> {
    let bytes = |i| index.record_bytes(i).ok_or("missing raster record");
    let b = bytes(id)?;
    let mut image = decode(b)?;
    let kind = |i: usize| index.records()[i].type_code;
    let mut groups = tree.aux(id).iter().copied().filter(|&i| kind(i) == 11);
    let mut rect = [1., 0., 0., 1.];
    if let Some(group) = groups.next() {
        let &[child] = tree.children(group) else {
            return Err("unsupported raster crop group");
        };
        if groups.next().is_some() || !matches!(kind(child), 3 | 6) {
            return Err("unsupported raster crop shape");
        }
        let crop = bytes(child)?;
        let shape = decode_shape(kind(child), crop)?;
        if matches!(shape, Shape::Ellipse { sweep_deg, .. } if (sweep_deg.abs() - 360.).abs() > 1e-9)
        {
            return Err("open raster crop");
        }
        // Crop coordinates are local mm relative to the top left corner.
        let w = real(b, 0xec)?;
        let h = real(b, 0xf4)?;
        let [top, left, bottom, right] = bounds(crop)?;
        rect = [1. + top / h, left / w, 1. + bottom / h, right / w];
        let normalize = Transform([1. / w, 0., 0., 1. / h, 0., 1.]);
        let Geometry::Shape(shape) = Geometry::Shape(shape).transformed(normalize)? else {
            unreachable!();
        };
        image.crop = Some(shape);
    }
    check_bounds(b, &image, rect)?;
    Ok(image)
}
