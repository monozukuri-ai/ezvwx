//! 2022 planar geometry in the owning object's local coordinate system.
//! All record lengths are checked before fixed-offset access. The document
//! reader handles visibility, the owning transform and diagnostic locations.

#[path = "shapes/polyline.rs"]
mod polyline;
#[cfg(test)]
#[path = "shapes/tests.rs"]
mod tests;

type Point = [f64; 2];
type ShapeResult = Result<Shape, &'static str>;

// The tolerance is in local model mm, before an instance scales the path.
const TOLERANCE: f64 = 0.001;
const MAX_VERTICES: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Vertex {
    pub point: Point,
    /// tan(signed sweep / 4) for the segment to the following vertex.
    pub bulge: f64,
    /// Visibility of the outgoing segment, ignored at the end of an open path.
    pub visible: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControlVertex {
    pub point: Point,
    pub kind: u8,
    pub flags: u8,
    pub visible: bool,
    /// Saved radius for arc and point-on-arc vertices. Inactive slots are zero.
    pub radius: f64,
    /// Saved quadratic control for a cubic vertex.
    pub control: Option<Point>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    Path {
        vertices: Vec<Vertex>,
        closed: bool,
        /// Original type-21 vertices, including the ones replaced by bends.
        controls: Vec<ControlVertex>,
        approximation: Option<&'static str>,
    },
    /// Point at t is center + axis_x * cos(t) + axis_y * sin(t).
    Ellipse {
        center: Point,
        axis_x: Point,
        axis_y: Point,
        start_deg: f64,
        sweep_deg: f64,
    },
}

fn real(b: &[u8], pos: usize) -> f64 {
    f64::from_le_bytes(b[pos..pos + 8].try_into().unwrap())
}

fn point(b: &[u8], pos: usize) -> Point {
    [real(b, pos + 8), real(b, pos)]
}

fn finite(p: Point) -> bool {
    p[0].is_finite() && p[1].is_finite()
}

fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn bounds_match(b: &[u8], bounds: [f64; 4]) -> bool {
    bounds
        .iter()
        .enumerate()
        .all(|(i, v)| (v - real(b, 0x68 + 8 * i)).abs() <= TOLERANCE)
}

impl Vertex {
    fn line(point: Point) -> Self {
        Self {
            point,
            bulge: 0.0,
            visible: true,
        }
    }
}

fn path(
    mut vertices: Vec<Vertex>,
    closed: bool,
    controls: Vec<ControlVertex>,
    approximation: Option<&'static str>,
) -> ShapeResult {
    // DXF closed polylines already have an implicit last-to-first segment.
    if closed && vertices.len() > 1 && vertices[0].point == vertices.last().unwrap().point {
        vertices.pop();
    }
    if vertices.len() < 2 || vertices.iter().all(|v| v.point == vertices[0].point) {
        return Err("degenerate path");
    }
    if vertices
        .iter()
        .any(|v| !finite(v.point) || !v.bulge.is_finite())
    {
        return Err("non-finite path vertex");
    }
    Ok(Shape::Path {
        vertices,
        closed,
        controls,
        approximation,
    })
}

/// Decode one complete 2022 record. `kind` comes from the checked record index.
pub fn decode_shape(kind: u8, bytes: &[u8]) -> ShapeResult {
    match kind {
        3 | 4 | 13 => frame(kind, bytes),
        5 | 21 => polyline::decode(kind, bytes),
        6 => arc(bytes),
        _ => Err("unsupported shape type"),
    }
}

// The saved direction is measured clockwise from +Y at the *second*
// endpoint. Both endpoint radii and the directed sweep must agree. In
// particular, a partial arc's bounding box cannot determine its radius.
fn arc(b: &[u8]) -> ShapeResult {
    if b.len() != 210 {
        return Err("unexpected arc record length");
    }
    let first = point(b, 0x90);
    let last = point(b, 0xa0);
    let center = point(b, 0xb0);
    let end = 90.0 - real(b, 0xc0);
    let sweep = real(b, 0xc8);
    let radius = distance(first, center);
    if !finite(last) || !radius.is_finite() || radius <= 0.0 {
        return Err("invalid arc endpoints or center");
    }
    if !end.is_finite() || !sweep.is_finite() || sweep == 0.0 || sweep.abs() > 360.0 + 1e-9 {
        return Err("invalid arc angles");
    }
    let start = (end - sweep).rem_euclid(360.0);
    let matches = |angle: f64, p: Point| {
        let (s, c) = angle.to_radians().sin_cos();
        let expected = [center[0] + radius * c, center[1] + radius * s];
        distance(expected, p) <= 1e-7_f64.max(radius * 1e-10)
    };
    if !matches(start, first) || !matches(end, last) {
        return Err("arc endpoints disagree with the circle and angles");
    }
    let full = (sweep.abs() - 360.0).abs() < 1e-9;
    if full && b[0x68..0x88].iter().any(|&v| v != 0) {
        // Equal endpoints alone do not rule out a full elliptical arc.
        let [x, y] = center;
        if !bounds_match(b, [y + radius, x - radius, y - radius, x + radius]) {
            return Err("full circle disagrees with saved bounds");
        }
    }
    Ok(Shape::Ellipse {
        center,
        axis_x: [radius, 0.0],
        axis_y: [0.0, radius],
        start_deg: if full { 0.0 } else { start },
        sweep_deg: if full { 360.0 } else { sweep },
    })
}

fn frame(kind: u8, b: &[u8]) -> ShapeResult {
    if b.len() != if kind == 13 { 204 } else { 188 } {
        return Err("unexpected rectangle or oval record length");
    }
    let [x, y] = point(b, 0x8c);
    let [cos, sin] = point(b, 0x9c);
    let w = real(b, 0xac);
    let h = real(b, 0xb4);
    let length = cos.hypot(sin);
    if !finite([x, y]) || !finite([w, h]) || !length.is_finite() || length == 0.0 {
        return Err("invalid rectangle or oval frame");
    }
    let (cos, sin) = (cos / length, sin / length);
    let place = |u: f64, v: f64| [x + cos * u - sin * v, y + sin * u + cos * v];
    let corners = [place(0.0, h), place(w, h), place(w, 0.0), [x, y]];
    if !corners.iter().copied().all(finite) {
        return Err("non-finite frame coordinates");
    }
    let mut note = None;
    if (length - 1.0).abs() > 1e-6 {
        // Some type-3 frames have (sin, cos) = (0, 90). Require an
        // independent match after normalization, including signed sizes.
        let mut bounds = [y, x, y, x];
        for [cx, cy] in corners {
            bounds[0] = bounds[0].max(cy);
            bounds[1] = bounds[1].min(cx);
            bounds[2] = bounds[2].min(cy);
            bounds[3] = bounds[3].max(cx);
        }
        if kind != 3 || !bounds_match(b, bounds) {
            return Err("invalid rectangle or oval direction");
        }
        note = Some("normalized non-unit rectangle direction using saved bounds");
    }
    if w == 0.0 || h == 0.0 {
        if kind != 3 || (w == 0.0 && h == 0.0) {
            return Err("degenerate rectangle or oval");
        }
        return path(
            vec![Vertex::line([x, y]), Vertex::line(place(w, h))],
            false,
            vec![],
            Some("zero-area rectangle reduced to a segment"),
        );
    }
    match kind {
        4 => Ok(Shape::Ellipse {
            center: place(w * 0.5, h * 0.5),
            axis_x: [cos * w.abs() * 0.5, sin * w.abs() * 0.5],
            axis_y: [-sin * h.abs() * 0.5, cos * h.abs() * 0.5],
            start_deg: 0.0,
            sweep_deg: 360.0,
        }),
        13 => {
            let [dx, dy] = point(b, 0xbc);
            if !finite([dx, dy]) || dx < 0.0 || dy < 0.0 || dx > w.abs() || dy > h.abs() {
                return Err("invalid rounded rectangle corner diameters");
            }
            if dx > 0.0 && dy > 0.0 {
                return rounded(w, h, dx * 0.5, dy * 0.5, place);
            }
            path(
                corners.map(Vertex::line).to_vec(),
                true,
                vec![],
                Some("zero corner diameter represented by square corners"),
            )
        }
        _ => path(corners.map(Vertex::line).to_vec(), true, vec![], note),
    }
}

fn rounded(w: f64, h: f64, rx: f64, ry: f64, place: impl Fn(f64, f64) -> Point) -> ShapeResult {
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_8};
    let sx = w.signum();
    let sy = h.signum();
    let (w, h) = (w.abs(), h.abs());
    let circular = rx == ry;
    // Linear interpolation error <= max(|second derivative|) * dt² / 8.
    let steps = if circular {
        1
    } else {
        (FRAC_PI_2 * (rx.max(ry) / (8.0 * TOLERANCE)).sqrt()).ceil() as usize
    };
    if steps == 0 || steps > MAX_VERTICES / 4 - 1 {
        return Err("rounded rectangle exceeds subdivision limit");
    }
    let mut vertices = Vec::with_capacity(4 * (steps + 1));
    let axes = [(0.0, 1.0), (1.0, 0.0), (0.0, -1.0), (-1.0, 0.0)];
    // Start on the top edge and follow each corner clockwise in frame space.
    for (i, (cx, cy)) in [(w - rx, h - ry), (w - rx, ry), (rx, ry), (rx, h - ry)]
        .into_iter()
        .enumerate()
    {
        for j in 0..=steps {
            let (cos, sin) = if j == 0 {
                axes[i]
            } else if j == steps {
                axes[(i + 1) % 4]
            } else {
                let angle = (1.0 - i as f64 - j as f64 / steps as f64) * FRAC_PI_2;
                (angle.cos(), angle.sin())
            };
            let p = place((cx + rx * cos) * sx, (cy + ry * sin) * sy);
            let bulge = if circular && j == 0 {
                -sx * sy * FRAC_PI_8.tan()
            } else {
                0.0
            };
            let v = Vertex {
                point: p,
                bulge,
                visible: true,
            };
            // A diameter can span the whole side, eliminating a straight edge.
            if j == 0
                && !vertices.is_empty()
                && ((i % 2 == 0 && w == 2.0 * rx) || (i % 2 == 1 && h == 2.0 * ry))
            {
                vertices.pop();
            }
            vertices.push(v);
        }
    }
    if w == 2.0 * rx {
        vertices.pop();
    }
    let approximation = (!circular).then_some("elliptical corners flattened to 0.001 local mm");
    path(vertices, true, vec![], approximation)
}
