use super::{check_bounds, decode};
use crate::{Geometry, Transform};
use std::sync::Arc;

// Two RGB pixels, red on the left and green on the right.
const PNG: &[u8] = &[
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 1, 8, 2, 0,
    0, 0, 123, 64, 232, 221, 0, 0, 0, 15, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 192, 240,
    159, 1, 0, 7, 255, 1, 255, 1, 127, 137, 167, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];

fn jpeg() -> Vec<u8> {
    // One gray pixel. All DCT coefficients are zero.
    let mut data = vec![255, 216];
    let mut segment = |code, payload: &[u8]| {
        data.extend([255, code]);
        data.extend((payload.len() as u16 + 2).to_be_bytes());
        data.extend(payload);
    };
    let mut quant = [1; 65];
    quant[0] = 0;
    segment(219, &quant);
    segment(192, &[8, 0, 1, 0, 1, 1, 1, 17, 0]);
    let mut huffman = [0; 36];
    huffman[1] = 1;
    huffman[18] = 16;
    huffman[19] = 1;
    segment(196, &huffman);
    segment(218, &[1, 1, 0, 0, 63, 0]);
    data.extend([0x3f, 255, 217]);
    data
}

fn real(b: &mut [u8], offset: usize, value: f64) {
    b[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn record(tag: &[u8; 4], width: u8, payload: &[u8]) -> Vec<u8> {
    let mut b = vec![0; 400];
    b[0x19] = 14;
    for (at, v) in [
        (0x8c, 1.),
        (0xac, 1.),
        (0xcc, 1.),
        (0xd4, 5.),
        (0xdc, 8.),
        (0xec, 6.),
        (0xf4, 3.),
    ] {
        real(&mut b, at, v);
    }
    b[0x128] = width;
    b[0x12c] = 1;
    b[0x130] = if tag == b"gepj" { 8 } else { 24 };
    b[0x13a] = 86;
    b[0x13e..0x142].copy_from_slice(tag);
    b[0x15a] = width;
    b[0x15c] = 1;
    b[0x166..0x16a].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    b[0x18c] = if tag == b"gepj" { 40 } else { 24 };
    b[0x18e..].copy_from_slice(&[255, 255]);
    b.extend(payload);
    if payload.len() % 2 != 0 {
        b.push(0xf0);
    }
    b
}

#[test]
fn preserves_bytes_and_places_the_lower_left() {
    let b = record(b" gnp", 2, PNG);
    let image = decode(&b).unwrap();
    assert_eq!(image.mime_type, "image/png");
    assert_eq!(image.data.as_ref(), PNG);
    assert_eq!(image.pixels, [2, 1]);
    assert_eq!(image.origin, [5., 5.]);
    assert_eq!(image.axis_x, [6., 0.]);
    assert_eq!(image.axis_y, [0., 3.]);
    let bytes = Arc::clone(&image.data);
    let placement = Transform([0., 2., 3., 0., 7., 11.]);
    let Geometry::Image(placed) = Geometry::Image(image).transformed(placement).unwrap() else {
        panic!("expected a placed image");
    };
    assert_eq!(placed.origin, [22., 21.]);
    assert_eq!(placed.axis_x, [0., 12.]);
    assert_eq!(placed.axis_y, [9., 0.]);
    assert!(Arc::ptr_eq(&bytes, &placed.data));
}

#[test]
fn a_rotated_crop_has_its_own_extents() {
    let mut b = record(b" gnp", 2, PNG);
    real(&mut b, 0x8c, 0.);
    real(&mut b, 0x94, 1.);
    real(&mut b, 0xa4, -1.);
    real(&mut b, 0xac, 0.);
    for (j, v) in [11., 5., 8., 8.].into_iter().enumerate() {
        real(&mut b, 0x68 + j * 8, v);
    }
    let image = decode(&b).unwrap();
    assert_eq!(image.origin, [8., 8.]);
    assert_eq!(image.axis_x, [0., 6.]);
    assert_eq!(image.axis_y, [-3., 0.]);
    assert!(check_bounds(&b, &image, [1., 0., 0., 0.5]).is_ok());
    assert!(check_bounds(&b, &image, [1., 0., 0., 1.]).is_err());
}

#[test]
fn rejects_inconsistent_lengths_dimensions_and_checksums() {
    let b = record(b" gnp", 2, PNG);
    for limit in 0..b.len() {
        assert!(decode(&b[..limit]).is_err());
    }
    for at in [
        0x128, 0x12c, 0x13a, 0x13e, 0x15a, 0x15c, 0x166, 0x18c, 400, 422, 450, 471,
    ] {
        let mut bad = b.clone();
        bad[at] ^= 1;
        assert!(decode(&bad).is_err(), "offset {at:#x}");
    }
    for (at, value) in [(0xf4, 0.), (0x8c, 0.), (0x9c, 1.), (0xec, f64::NAN)] {
        let mut bad = b.clone();
        real(&mut bad, at, value);
        assert!(decode(&bad).is_err());
    }
    for at in [0x13a, 0x166, 408, 433] {
        let mut bad = b.clone();
        bad[at..at + 4].fill(255);
        assert!(decode(&bad).is_err());
    }
    assert!(decode(&record(b" gnp", 3, PNG)).is_err());
    assert!(decode(&record(b" gnp", 2, &PNG[..60])).is_err());
    assert!(decode(&record(b"gepj", 2, PNG)).is_err());
}

#[test]
fn compressed_png_header_can_cross_a_chunk_boundary() {
    let mut parts = PNG[..33].to_vec();
    for (data, crc) in [(&PNG[41..42], 0x76e684e6u32), (&PNG[42..56], 0x796ca9e5)] {
        parts.extend((data.len() as u32).to_be_bytes());
        parts.extend(b"IDAT");
        parts.extend(data);
        parts.extend(crc.to_be_bytes());
    }
    parts.extend(&PNG[60..]);
    assert!(decode(&record(b" gnp", 2, &parts)).is_ok());
    let mut bad = PNG.to_vec();
    bad[41] = 1;
    bad[56..60].copy_from_slice(&0x71514464u32.to_be_bytes());
    assert_eq!(
        decode(&record(b" gnp", 2, &bad)).unwrap_err(),
        "invalid PNG compression header"
    );
}

#[test]
fn jpeg_frame_and_scan_define_the_payload_boundary() {
    let payload = jpeg();
    let mut b = record(b"gepj", 1, &payload);
    let image = decode(&b).unwrap();
    assert_eq!(image.mime_type, "image/jpeg");
    assert_eq!(image.data.as_ref(), payload);
    assert_eq!(image.pixels, [1, 1]);
    b.pop();
    assert!(decode(&b).is_err());
    for n in 0..payload.len() {
        assert!(decode(&record(b"gepj", 1, &payload[..n])).is_err());
    }
    assert!(decode(&record(b"gepj", 2, &payload)).is_err());
    let mut bad = payload;
    bad[6] = 0x10;
    assert_eq!(
        decode(&record(b"gepj", 1, &bad)).unwrap_err(),
        "truncated JPEG table"
    );
    bad[6] = 0;
    bad[4..6].copy_from_slice(&[0, 1]);
    assert!(decode(&record(b"gepj", 1, &bad)).is_err());
}
