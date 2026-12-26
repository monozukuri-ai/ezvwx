use super::{decode, decode_markers, Point};

fn real(b: &mut [u8], at: usize, value: f64) {
    b[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn point(b: &mut [u8], at: usize, [x, y]: Point) {
    real(b, at, y);
    real(b, at + 8, x);
}

fn definition(code: u16, a: Point, b: Point, offset: f64, axis: Point) -> Vec<u8> {
    let mut bytes = vec![0; 0x350];
    bytes[0x19] = 63;
    bytes[0x9c..0x9e].copy_from_slice(&code.to_le_bytes());
    point(&mut bytes, 0x9e, a);
    point(&mut bytes, 0xae, b);
    real(&mut bytes, 0xbe, offset);
    point(&mut bytes, 0xc6, axis);
    real(&mut bytes, 0xe6, -1.25);
    real(&mut bytes, 0x10e, 4.75);
    bytes[0x24a] = 255;
    bytes[0x24c] = 0x80;
    bytes
}

#[test]
fn projects_the_points_and_keeps_the_signed_offset() {
    let mut bytes = definition(0, [5.5, 3.25], [47., 11.75], 6.5, [1., 0.]);
    let dim = decode(&bytes).unwrap();
    assert_eq!(dim.measurement, 41.5);
    assert_eq!(dim.line_start, [5.5, 9.75]);
    assert_eq!(dim.line_end, [47., 9.75]);
    assert_eq!(dim.center, None);
    assert_eq!(dim.standard, -1);
    assert_eq!(dim.text_height, 4.75);
    assert_eq!(dim.text_gap, -1.25);

    // Reversing the stored direction does not reflect the dimension line.
    point(&mut bytes, 0xc6, [-1., 0.]);
    assert_eq!(decode(&bytes).unwrap().line_end, dim.line_end);
    let bytes = definition(0, [4., -7.], [11., 2.], -3., [0., -1.]);
    let dim = decode(&bytes).unwrap();
    assert_eq!(dim.measurement, 9.);
    assert_eq!(dim.line_start, [1., -7.]);
    assert_eq!(dim.line_end, [1., 2.]);
}

#[test]
fn ordinate_uses_the_second_point_and_can_be_zero() {
    let mut bytes = definition(2, [4., -10.], [8., 25.], 6., [0., 1.]);
    let dim = decode(&bytes).unwrap();
    assert_eq!(dim.measurement, 35.);
    assert_eq!(dim.line_start, [8., 25.]);
    assert_eq!(dim.line_end, [14., 25.]);
    point(&mut bytes, 0xae, [4., -10.]);
    assert_eq!(decode(&bytes).unwrap().measurement, 0.);
}

#[test]
fn distinguishes_a_radius_from_a_full_diameter() {
    for (code, x, value) in [(3, 10., 10.), (4, 0., 20.)] {
        let bytes = definition(code, [x, 10.], [20., 10.], 5., [1., 0.]);
        let dim = decode(&bytes).unwrap();
        assert_eq!(dim.measurement, value);
        assert_eq!(dim.center, Some([10., 10.]));
        assert_eq!(dim.line_start, [20., 10.]);
        assert_eq!(dim.line_end, [25., 10.]);
    }
}

#[test]
fn angle_follows_the_saved_reflex_arc() {
    let mut bytes = definition(5, [40., 0.], [0., 40.], 25., [0., 1.]);
    let dim = decode(&bytes).unwrap();
    assert_eq!(dim.center, Some([0., 0.]));
    assert_eq!(dim.line_start, [0., 25.]);
    assert_eq!(dim.line_end, [25., 0.]);
    assert_eq!(dim.measurement, 270.);
    point(&mut bytes, 0x9e, [0., 0.]);
    assert!(decode(&bytes).is_err());
    point(&mut bytes, 0xee, [2., 3.]);
    assert!(decode(&bytes).is_err());
}

#[test]
fn overrides_do_not_change_the_measured_value() {
    let mut bytes = definition(0, [0., 0.], [1885.82, 2.], 5., [1., 0.]);
    for (i, u) in "1885\0".encode_utf16().chain([0xd800]).enumerate() {
        bytes[0x11a + 2 * i..0x11c + 2 * i].copy_from_slice(&u.to_le_bytes());
    }
    assert_eq!(decode(&bytes).unwrap().text_override, None);
    bytes[0x24c] = 0;
    let dim = decode(&bytes).unwrap();
    assert_eq!(dim.text_override.as_deref(), Some("1885"));
    assert_eq!(dim.measurement, 1885.82);
    bytes[0x11b] = 0xd8;
    assert!(decode(&bytes).is_err());
}

#[test]
fn rejects_partial_unknown_and_nonfinite_definitions() {
    let bytes = definition(0, [0., 0.], [7., 11.], 3., [1., 0.]);
    for len in 0..bytes.len() {
        assert!(decode(&bytes[..len]).is_err());
    }
    for at in [0x9e, 0xb6, 0xbe, 0xc6, 0xce, 0xe6, 0x10e] {
        let mut bad = bytes.clone();
        real(&mut bad, at, f64::NAN);
        assert!(decode(&bad).is_err());
    }
    let mut bad = bytes.clone();
    bad[0x9d] = 1;
    assert!(decode(&bad).is_err());
    for unit in [[0., 0.], [0.6, 0.8], [0., 2.]] {
        let mut bad = bytes.clone();
        point(&mut bad, 0xc6, unit);
        assert!(decode(&bad).is_err());
    }
    let mut bad = bytes;
    point(&mut bad, 0x9e, [f64::MAX, 0.]);
    point(&mut bad, 0xae, [-f64::MAX, 0.]);
    assert!(decode(&bad).is_err());
}

#[test]
fn markers_retain_both_ends_and_paper_dimensions() {
    let mut bytes = [0; 100];
    bytes[0x19] = 125;
    bytes[0x50..0x5a].copy_from_slice(&[3, 1, 0, 8, 45, 1, 0, 1, 0, 0]);
    bytes[0x5a..].copy_from_slice(&[2, 0, 0, 12, 1, 0, 0, 0, 0, 8]);
    let markers = decode_markers(&bytes).unwrap();
    assert_eq!(markers.start.visible, Some(true));
    assert_eq!(markers.start.style, 0x103);
    assert_eq!(markers.start.size_mm, 3.175);
    assert_eq!(markers.start.angle_deg, 45);
    assert_eq!(markers.end.visible, Some(false));
    assert_eq!(markers.end.style, 2);
    assert!((markers.end.size_mm * 50. - 238.125).abs() < 1e-9);
    assert_eq!(markers.end.width_mm * 50., 158.75);
    assert!(decode_markers(&bytes[..99]).is_err());
    bytes[0x57] = 255;
    bytes[0x61] = 1;
    let mixed = decode_markers(&bytes).unwrap();
    assert_eq!(mixed.start.visibility_code, 255);
    assert_eq!(mixed.start.visible, None);
    assert_eq!(mixed.end.visible, Some(true));
    assert_eq!(mixed.issue(), Some("unrecognized marker visibility"));
    bytes[0x57] = 1;
    bytes[0x53] = 0;
    let empty = decode_markers(&bytes).unwrap();
    assert_eq!(empty.start.visible, None);
    assert_eq!(empty.end.visible, Some(true));
    assert_eq!(empty.issue(), Some("empty visible marker"));
}
