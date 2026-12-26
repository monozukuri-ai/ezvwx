use super::*;
use std::f64::consts::{FRAC_PI_8, TAU};

fn doubles(b: &mut [u8], start: usize, fields: &[f64]) {
    for (slot, value) in b[start..].chunks_exact_mut(8).zip(fields) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

fn framed(fields: &[f64]) -> Vec<u8> {
    let mut b = vec![0; 0x8c + 8 * fields.len()];
    doubles(&mut b, 0x8c, fields);
    b
}

fn circular(start: f64, sweep: f64) -> Vec<u8> {
    let mut b = vec![0; 210];
    for (pos, angle) in [(0x90, start), (0xa0, start + sweep)] {
        let (s, c) = angle.to_radians().sin_cos();
        doubles(&mut b, pos, &[170. + 75. * s, 230. + 75. * c]);
    }
    doubles(&mut b, 0xb0, &[170., 230., 90. - start - sweep, sweep]);
    b
}

fn poly(controls: &[(Point, u8, u8, f64)]) -> Vec<u8> {
    let mut b = vec![0; 144 + 36 * controls.len()];
    b[142..144].copy_from_slice(&(controls.len() as u16).to_le_bytes());
    for (slot, &([x, y], kind, flags, r)) in b[144..].chunks_exact_mut(36).zip(controls) {
        doubles(slot, 0, &[y, x]);
        slot[16] = flags;
        slot[17] = kind;
        doubles(slot, 20, &[r]);
    }
    b
}

fn close(a: Point, b: Point) {
    assert!(distance(a, b) < 1e-9, "{a:?} vs {b:?}");
}

#[test]
fn rectangle_origin_rotation_and_signed_width() {
    for (fields, expected) in [
        (
            [0., 0., 0., 1., 370., 125.],
            [[0., 125.], [370., 125.], [370., 0.], [0., 0.]],
        ),
        (
            [5., 2., 1., 0., -6., 4.],
            [[-2., 5.], [-2., -1.], [2., -1.], [2., 5.]],
        ),
    ] {
        let Shape::Path {
            vertices,
            closed: true,
            approximation: None,
            ..
        } = decode_shape(3, &framed(&fields)).unwrap()
        else {
            panic!()
        };
        assert_eq!(vertices, expected.map(Vertex::line));
    }
}

#[test]
fn atypical_rectangles_are_checked_and_diagnosed() {
    let mut b = framed(&[2., 1., 0., 90., 5., 6.]);
    assert!(decode_shape(3, &b).is_err());
    doubles(&mut b, 0x68, &[8., 1., 2., 6.]);
    assert!(matches!(
        decode_shape(3, &b),
        Ok(Shape::Path {
            approximation: Some(_),
            ..
        })
    ));
    let b = framed(&[2., 1., 0., 1., 0., 6.]);
    let Shape::Path {
        vertices,
        closed: false,
        approximation: Some(_),
        ..
    } = decode_shape(3, &b).unwrap()
    else {
        panic!()
    };
    assert_eq!(vertices, [[1., 2.], [1., 8.]].map(Vertex::line));
    assert!(decode_shape(4, &b).is_err());
}

#[test]
fn circle_and_rotated_oval_keep_their_axes() {
    let circle = Shape::Ellipse {
        center: [230., 170.],
        axis_x: [75., 0.],
        axis_y: [0., 75.],
        start_deg: 0.,
        sweep_deg: 360.,
    };
    assert_eq!(
        decode_shape(4, &framed(&[95., 155., 0., 1., 150., 150.])),
        Ok(circle.clone())
    );
    let mut b = circular(0., 360.);
    doubles(&mut b, 0x68, &[245., 155., 95., 305.]);
    assert_eq!(decode_shape(6, &b), Ok(circle));
    doubles(&mut b, 0x68, &[210.]);
    assert!(decode_shape(6, &b).is_err());
    let b = framed(&[5., 2., 1., 0., -6., 4.]);
    assert_eq!(
        decode_shape(4, &b),
        Ok(Shape::Ellipse {
            center: [0., 2.],
            axis_x: [0., 3.],
            axis_y: [-2., 0.],
            start_deg: 0.,
            sweep_deg: 360.
        })
    );
}

#[test]
fn circular_sweeps_cross_zero_and_check_both_endpoints() {
    for (start, sweep) in [(350., 40.), (30., -40.), (17.5, 233.25)] {
        let mut b = circular(start, sweep);
        let Shape::Ellipse {
            center,
            axis_x,
            start_deg,
            sweep_deg,
            ..
        } = decode_shape(6, &b).unwrap()
        else {
            panic!()
        };
        close(center, [230., 170.]);
        close(axis_x, [75., 0.]);
        assert_eq!((start_deg, sweep_deg), (start, sweep));
        doubles(&mut b, 0xa0, &[170., 230.]);
        assert!(decode_shape(6, &b).is_err());
    }
}

#[test]
fn polygon_preserves_order_and_closes_once() {
    let mut b = vec![0; 144 + 5 * 16];
    b[141] = 1;
    b[142] = 5;
    doubles(&mut b, 144, &[0., 0., 0., 90., 50., 65., 20., 0., 0., 0.]);
    let Shape::Path {
        vertices,
        closed: true,
        ..
    } = decode_shape(5, &b).unwrap()
    else {
        panic!()
    };
    assert_eq!(
        vertices,
        [[0., 0.], [90., 0.], [65., 50.], [0., 20.]].map(Vertex::line)
    );
    b[141] = 0;
    let Shape::Path {
        vertices,
        closed: false,
        ..
    } = decode_shape(5, &b).unwrap()
    else {
        panic!()
    };
    assert_eq!(vertices.len(), 5);
    b[141] = 2;
    assert!(decode_shape(5, &b).is_err());
}

#[test]
fn fillets_have_tangent_points_and_retain_source_radius() {
    for r in [20., 0., 150.] {
        let b = poly(&[
            ([0., 0.], 0, 128, 0.),
            ([100., 0.], 3, 128, r),
            ([100., 100.], 0, 0, 0.),
        ]);
        let Shape::Path {
            vertices,
            closed: false,
            controls,
            approximation: None,
        } = decode_shape(21, &b).unwrap()
        else {
            panic!()
        };
        assert_eq!((controls[1].kind, controls[1].radius), (3, r));
        let (n, lo, hi) = if r == 20. {
            (4, 80., 20.)
        } else {
            (2, 0., 100.)
        };
        assert_eq!(vertices.len(), n);
        let i = n / 2 - 1;
        close(vertices[i].point, [lo, 0.]);
        close(vertices[i + 1].point, [100., hi]);
        assert!((vertices[i].bulge - FRAC_PI_8.tan()).abs() < 1e-12);
    }
}

#[test]
fn visibility_is_attached_to_the_outgoing_edge() {
    let mut b = poly(&[
        ([0., 0.], 0, 192, f64::NAN),
        ([1., 0.], 0, 32, 0.),
        ([1., 2.], 0, 128, 0.),
    ]);
    let Shape::Path {
        vertices,
        closed: true,
        controls,
        ..
    } = decode_shape(21, &b).unwrap()
    else {
        panic!()
    };
    assert!(vertices[0].visible && !vertices[1].visible && vertices[2].visible);
    assert_eq!((controls[0].flags, controls[0].radius), (192, 0.));
    assert_eq!(controls[1].flags, 32);
    b[144 + 36 * 2 + 16] = 0;
    b[141] = 1;
    assert!(matches!(
        decode_shape(21, &b),
        Ok(Shape::Path { closed: false, .. })
    ));
}

#[test]
fn four_bends_form_a_closed_curve_without_a_closure_byte() {
    let b = poly(&[
        ([0., 0.], 3, 128, 0.),
        ([0., 8.], 3, 128, 0.),
        ([8., 8.], 3, 128, 0.),
        ([8., 0.], 3, 128, 0.),
    ]);
    let Shape::Path {
        vertices,
        closed: true,
        ..
    } = decode_shape(21, &b).unwrap()
    else {
        panic!()
    };
    assert_eq!(vertices.len(), 4);
    for v in vertices {
        assert!((v.bulge + FRAC_PI_8.tan()).abs() < 1e-12);
        assert_eq!(distance([4., 4.], v.point), 4.);
    }
}

#[test]
fn three_points_choose_the_major_arc_and_flag_a_stale_radius() {
    for sign in [-1., 1.] {
        let b = poly(&[
            ([1., 0.], 0, 128, 0.),
            ([-1., 0.], 4, 128, 8.),
            ([0., -sign], 0, 0, 0.),
        ]);
        let Shape::Path {
            vertices,
            closed: false,
            approximation: Some(_),
            ..
        } = decode_shape(21, &b).unwrap()
        else {
            panic!()
        };
        assert_eq!(vertices.len(), 2);
        assert!((vertices[0].bulge - sign * (3. * FRAC_PI_8).tan()).abs() < 1e-12);
    }
}

// Evaluate distance to a finite line or arc from the decoded DXF-style bulge.
fn segment_distance(q: Point, a: Vertex, b: Vertex) -> f64 {
    let ([x, y], [u, v]) = (a.point, b.point);
    let (dx, dy) = (u - x, v - y);
    let bulge = a.bulge;
    if bulge == 0. {
        let t = (((q[0] - x) * dx + (q[1] - y) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        return distance(q, [x + t * dx, y + t * dy]);
    }
    let k = (1. / bulge - bulge) / 4.;
    let o = [(x + u) * 0.5 - k * dy, (y + v) * 0.5 + k * dx];
    let angle = |p: Point| (p[1] - o[1]).atan2(p[0] - o[0]);
    let delta = ((angle(q) - angle(a.point)) * bulge.signum()).rem_euclid(TAU);
    if delta <= 4. * bulge.abs().atan() {
        (distance(q, o) - distance(a.point, o)).abs()
    } else {
        distance(q, a.point).min(distance(q, b.point))
    }
}

fn check_distance(q: Point, vertices: &[Vertex]) {
    let error = vertices
        .windows(2)
        .map(|v| segment_distance(q, v[0], v[1]))
        .fold(f64::INFINITY, f64::min);
    assert!(error <= TOLERANCE, "{q:?} error {error}");
}

#[test]
fn mixed_bends_match_the_rosetta_tangencies_and_quadratic() {
    let b = poly(&[
        ([5.5, 3.25], 0, 128, 0.),
        ([44., 9.75], 3, 128, 7.5),
        ([38.25, 31.], 1, 128, 0.),
        ([12.75, 24.5], 0, 128, 3.25),
        ([-2.5, 14.], 0, 0, 0.),
    ]);
    let Shape::Path {
        vertices,
        approximation: Some(_),
        ..
    } = decode_shape(21, &b).unwrap()
    else {
        panic!()
    };
    close(vertices[1].point, [35.8500730766246, 8.374038311637918]);
    close(vertices[2].point, [41.84115412991889, 17.72834343290845]);
    close(vertices[3].point, [41.125, 20.375]);
    assert!(vertices[3..].iter().any(|v| v.bulge != 0.));
    for i in 0..=1024 {
        let t = i as f64 / 1024.;
        let s = 1. - t;
        check_distance(
            [
                41.125 * s * s + 76.5 * s * t + 12.75 * t * t,
                20.375 * s * s + 62. * s * t + 24.5 * t * t,
            ],
            &vertices,
        );
    }
}

#[test]
fn cubic_vertex_preserves_the_saved_handle_and_knot_separately() {
    let mut b = poly(&[
        ([0., 0.], 0, 128, 0.),
        ([2., 3.], 2, 128, 6.),
        ([6., 0.], 0, 0, 0.),
    ]);
    doubles(&mut b, 144 + 36 + 28, &[1.]);
    let Shape::Path {
        vertices,
        controls,
        approximation: Some(_),
        ..
    } = decode_shape(21, &b).unwrap()
    else {
        panic!()
    };
    assert_eq!(controls[1].control, Some([1., 6.]));
    assert_eq!(controls[1].point, [2., 3.]);
    check_distance([2., 3.], &vertices);
}

#[test]
fn rounded_corners_use_diameters_and_signed_sweeps() {
    for width in [10., -10., 4.] {
        let b = framed(&[0., 0., 0., 1., width, 4., 4., 4.]);
        let Shape::Path {
            vertices,
            closed: true,
            approximation: None,
            ..
        } = decode_shape(13, &b).unwrap()
        else {
            panic!()
        };
        assert_eq!(vertices.len(), if width == 4. { 4 } else { 6 });
        assert_eq!(vertices.iter().filter(|v| v.bulge != 0.).count(), 4);
        close(vertices[0].point, [width - 2. * width.signum(), 4.]);
        assert_eq!(vertices[0].bulge, -width.signum() * FRAC_PI_8.tan());
    }
    let b = framed(&[0., 0., 0., 1., 10., 4., 0., 4.]);
    assert!(matches!(
        decode_shape(13, &b),
        Ok(Shape::Path {
            approximation: Some(_),
            ..
        })
    ));
}

#[test]
fn elliptical_corners_meet_the_local_chord_tolerance() {
    let b = framed(&[18.25, -12., 0., 1., 39.75, 22.25, 4.25, 6.5]);
    let Shape::Path {
        vertices,
        closed: true,
        approximation: Some(_),
        ..
    } = decode_shape(13, &b).unwrap()
    else {
        panic!()
    };
    for i in 0..=256 {
        let angle = i as f64 * TAU / 1024.;
        check_distance(
            [24.5 + 3.25 * angle.cos(), 38.375 + 2.125 * angle.sin()],
            &vertices,
        );
    }
}

#[test]
fn malformed_lengths_unsupported_bends_and_subdivision_limits() {
    let b = poly(&[
        ([0., 0.], 0, 128, 0.),
        ([1., 2.], 1, 128, 0.),
        ([2., 0.], 0, 0, 0.),
    ]);
    for (kind, expected) in [
        (3, 188),
        (4, 188),
        (5, 192),
        (6, 210),
        (13, 204),
        (21, b.len()),
    ] {
        for len in 0..expected {
            assert!(decode_shape(kind, &b[..len]).is_err());
        }
    }
    for (index, value) in [(142, 4), (160, 0), (197, 99), (198, 1)] {
        let mut bad = b.clone();
        bad[index] = value;
        assert!(decode_shape(21, &bad).is_err());
    }
    let mut bad = b;
    doubles(&mut bad, 144 + 36, &[f64::NAN]);
    assert!(decode_shape(21, &bad).is_err());
    doubles(&mut bad, 144 + 36, &[1e28, 1e28]);
    doubles(&mut bad, 144 + 72, &[0., 2e28]);
    assert!(decode_shape(21, &bad).is_err());
    let b = framed(&[0., 0., 0., 1., 1e18, 1e18, 1e16, 1e17]);
    assert!(decode_shape(13, &b).is_err());
    assert!(decode_shape(99, &b).is_err());
}
