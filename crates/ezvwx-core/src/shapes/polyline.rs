//! Polygon points and polyline controls. A control is generally not an
//! endpoint: keep the source sequence alongside the editable path.

use super::{
    distance, finite, path, point, real, ControlVertex, Point, ShapeResult, Vertex, MAX_VERTICES,
    TOLERANCE,
};

pub(super) fn decode(kind: u8, b: &[u8]) -> ShapeResult {
    let data = b
        .get(0x90..)
        .ok_or("truncated polygon or polyline header")?;
    let count = u16::from_le_bytes([b[0x8e], b[0x8f]]) as usize;
    let stride = if kind == 5 { 16 } else { 36 };
    if count < 2 || count * stride != data.len() {
        return Err("inconsistent polygon or polyline vertex count");
    }
    if kind == 5 {
        let closed = match b[0x8d] {
            0 => false,
            1 => true,
            _ => return Err("unknown polygon closure"),
        };
        let vertices = data
            .chunks_exact(stride)
            .map(|v| Vertex::line(point(v, 0)))
            .collect();
        return path(vertices, closed, vec![], None);
    }

    let controls = data
        .chunks_exact(stride)
        .map(read_control)
        .collect::<Result<Vec<_>, _>>()?;
    // In type 21 the final outgoing edge determines visible closure. The
    // polygon closure byte can be clear on a loop with four filleted corners.
    let closed = controls[count - 1].visible;
    let mut outline = Outline::default();
    for i in 0..count {
        let prev = controls[(i + count - 1) % count];
        let v = controls[i];
        let next = controls[(i + 1) % count];
        if v.kind == 0 {
            outline.to(v.point, 0.0, prev.visible)?;
            continue;
        }
        if !prev.visible || !v.visible {
            return Err("polyline bend adjacent to a hidden edge");
        }
        let p = v.handle();
        let a = prev.boundary(p);
        let b = next.boundary(p);
        match v.kind {
            1 | 2 => outline.quadratic(a, p, b)?,
            3 => outline.fillet(a, p, b, v.radius)?,
            4 if prev.kind == 0 && next.kind == 0 => outline.through(a, p, b, v.radius)?,
            _ => return Err("unsupported polyline vertex combination"),
        }
    }
    let approximation = match (outline.quadratic_bends, outline.radius_mismatch) {
        (true, false) => Some("quadratic polyline bends approximated to 0.001 local mm"),
        (false, true) => Some("used three points because the saved arc radius disagrees"),
        (true, true) => Some("quadratic bends approximated to 0.001 local mm and inconsistent arc radius replaced using three points"),
        _ => None,
    };
    path(outline.vertices, closed, controls, approximation)
}

fn read_control(v: &[u8]) -> Result<ControlVertex, &'static str> {
    let kind = v[17];
    if kind > 4 || v[18..20] != [0, 0] {
        return Err("unsupported polyline vertex type");
    }
    let xy = point(v, 0);
    // Inactive slots can contain unrelated bytes. A cubic uses *both*
    // slots as a saved point, not as a radius and an unused value.
    let control = (kind == 2).then(|| point(v, 20));
    let radius = if matches!(kind, 3 | 4) {
        real(v, 20)
    } else {
        0.0
    };
    if !finite(xy) || control.is_some_and(|q| !finite(q)) || !radius.is_finite() || radius < 0.0 {
        return Err("invalid polyline control or radius");
    }
    Ok(ControlVertex {
        point: xy,
        kind,
        flags: v[16],
        visible: v[16] & 0x80 != 0,
        radius,
        control,
    })
}

impl ControlVertex {
    fn handle(self) -> Point {
        self.control.unwrap_or(self.point)
    }

    // Adjacent bends share the point halfway between their handles.
    fn boundary(self, current: Point) -> Point {
        if self.kind == 0 {
            self.point
        } else {
            midpoint(self.handle(), current)
        }
    }
}

fn midpoint(a: Point, b: Point) -> Point {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

fn turn(a: Point, p: Point, b: Point) -> Result<f64, &'static str> {
    let (ax, ay) = (p[0] - a[0], p[1] - a[1]);
    let (bx, by) = (b[0] - p[0], b[1] - p[1]);
    let angle = (ax * by - ay * bx).atan2(ax * bx + ay * by);
    if !angle.is_finite() || angle.sin().abs() < 1e-12 {
        return Err("degenerate polyline arc");
    }
    Ok(angle)
}

// Fit either a line or the minor arc through the midpoint of a quadratic.
// With u = 2t - 1, the curve relative to the chord midpoint is
// u*H + (1-u²)*D.
fn fit_bulge(a: Point, p: Point, b: Point) -> Option<f64> {
    let m = midpoint(a, b);
    let (hx, hy) = ((b[0] - a[0]) * 0.5, (b[1] - a[1]) * 0.5);
    let (dx, dy) = ((p[0] - m[0]) * 0.5, (p[1] - m[1]) * 0.5);
    let d = dx.hypot(dy);
    if d <= TOLERANCE {
        return Some(0.0);
    }
    let half = hx.hypot(hy);
    // Keep the entire control triangle within the strip between the
    // endpoint normals. Projections then stay on the finite segment or arc.
    if 2.0 * d > half || !half.is_finite() {
        return None;
    }
    let normal = (hx * dy - hy * dx) / half;
    if normal.abs() <= TOLERANCE {
        return Some(0.0);
    }
    let offset = (d * d - half * half) / (2.0 * normal);
    let radius = offset.hypot(half);
    // Upper bound on |squared distance to center - radius²|. Dividing by
    // radius bounds the radial error everywhere, not just at sample points.
    let residual = 0.77 * (hx * dx + hy * dy).abs() + 0.25 * d * d;
    if radius.is_finite() && residual <= radius * TOLERANCE {
        Some(half.copysign(offset) / (offset.abs() + radius))
    } else {
        None
    }
}

#[derive(Default)]
struct Outline {
    vertices: Vec<Vertex>,
    quadratic_bends: bool,
    radius_mismatch: bool,
}

impl Outline {
    // Store attributes on the *start* of an edge. This also avoids inserting
    // a zero-length link at the shared boundary of two adjacent bends.
    fn to(&mut self, point: Point, bulge: f64, visible: bool) -> Result<(), &'static str> {
        if let Some(last) = self.vertices.last_mut() {
            if last.point == point && bulge == 0.0 {
                return Ok(());
            }
            last.bulge = bulge;
            last.visible = visible;
        }
        if self.vertices.len() == MAX_VERTICES {
            return Err("polyline exceeds subdivision limit");
        }
        self.vertices.push(Vertex::line(point));
        Ok(())
    }

    fn quadratic(&mut self, a: Point, p: Point, b: Point) -> Result<(), &'static str> {
        self.to(a, 0.0, true)?;
        self.subdivide(a, p, b, 0)?;
        self.quadratic_bends = true;
        Ok(())
    }

    fn subdivide(&mut self, a: Point, p: Point, b: Point, depth: u8) -> Result<(), &'static str> {
        if let Some(bulge) = fit_bulge(a, p, b) {
            return self.to(b, bulge, true);
        }
        if depth == 20 {
            return Err("polyline exceeds subdivision limit");
        }
        let left = midpoint(a, p);
        let right = midpoint(p, b);
        let middle = midpoint(left, right);
        self.subdivide(a, left, middle, depth + 1)?;
        self.subdivide(middle, right, b, depth + 1)
    }

    fn fillet(&mut self, a: Point, p: Point, b: Point, radius: f64) -> Result<(), &'static str> {
        let angle = turn(a, p, b)?;
        let (da, db) = (distance(a, p), distance(b, p));
        let limit = da.min(db);
        // A zero radius requests the largest fillet that fits. A saved
        // radius can also exceed the space available after an edit.
        let tangent = if radius == 0.0 {
            limit
        } else {
            (radius * (angle * 0.5).tan().abs()).min(limit)
        };
        let contact = |q: Point, len: f64| {
            if (len - tangent).abs() <= (len * 1e-12).min(1e-7) {
                q
            } else {
                let t = tangent / len;
                [p[0] + t * (q[0] - p[0]), p[1] + t * (q[1] - p[1])]
            }
        };
        self.to(contact(a, da), 0.0, true)?;
        self.to(contact(b, db), (angle * 0.25).tan(), true)
    }

    fn through(&mut self, a: Point, p: Point, b: Point, radius: f64) -> Result<(), &'static str> {
        // An inscribed angle fixes the signed arc, including a major arc.
        // The three points remain authoritative if the saved radius is stale.
        let angle = turn(a, p, b)?;
        let from_points = distance(a, b) / (2.0 * angle.sin().abs());
        if radius != 0.0 && (radius - from_points).abs() > TOLERANCE {
            self.radius_mismatch = true;
        }
        self.to(a, 0.0, true)?;
        self.to(b, (angle * 0.5).tan(), true)
    }
}
