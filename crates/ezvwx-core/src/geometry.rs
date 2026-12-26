//! Plan primitives are decoded once, in their owner's coordinate system.
//! Symbol consumers can request either world or block coordinates.
use crate::placement::point_yx;
use crate::shapes::{decode_shape, Shape, Vertex};
use crate::{text::decode_text, Text, Transform};

#[derive(Clone, Debug, PartialEq)]
pub enum Geometry {
    Line { start: [f64; 2], end: [f64; 2] },
    Text(Text),
    Shape(Shape),
    Image(crate::raster::Raster),
    Worksheet(crate::worksheets::Worksheet),
}

const ELLIPTIC_ARC: &str = "non-uniformly scaled bulge approximated by chords";
const MAX_PATH_VERTICES: usize = 262_144;
const PLACEMENT_TOLERANCE: f64 = 0.001;
type Result<T> = std::result::Result<T, &'static str>;

fn checked(p: [f64; 2]) -> Result<[f64; 2]> {
    if p.iter().all(|x| x.is_finite()) {
        Ok(p)
    } else {
        Err("non-finite transformed coordinate")
    }
}

impl Geometry {
    pub(crate) fn decode(kind: u8, b: &[u8]) -> Result<Self> {
        Ok(match kind {
            2 => Self::Line {
                start: point_yx(b, 0x68)?,
                end: point_yx(b, 0x78)?,
            },
            10 => Self::Text(decode_text(b)?),
            _ => Self::Shape(decode_shape(kind, b)?),
        })
    }

    pub(crate) fn units(&self) -> usize {
        match self {
            Self::Shape(Shape::Path {
                vertices, controls, ..
            }) => vertices.len() + controls.len(),
            Self::Text(text) => text.advances.len() + text.runs.len() + text.styles.len(),
            Self::Worksheet(ws) => ws.table.units(),
            // Include the cost of materializing image bytes for each export.
            // The underlying file buffer is shared by repeated occurrences.
            Self::Image(image) => {
                image.data.len().div_ceil(16)
                    + match &image.crop {
                        Some(Shape::Path {
                            vertices, controls, ..
                        }) => vertices.len() + controls.len(),
                        _ => 2,
                    }
            }
            _ => 2,
        }
    }

    pub(crate) fn approximation(&self, t: Transform) -> Option<&'static str> {
        match self {
            Self::Shape(Shape::Path {
                vertices,
                approximation,
                ..
            }) => {
                if !t.similarity() && vertices.iter().any(|v| v.bulge != 0.) {
                    Some(ELLIPTIC_ARC)
                } else {
                    *approximation
                }
            }
            Self::Text(_) if !t.similarity() || t.determinant() < 0. => {
                Some("text anchor and baseline transformed, glyph stretch or reflection may differ")
            }
            _ => None,
        }
    }

    /// Include any extra vertices needed by a non-circular transformed arc in
    /// the occurrence budget, even when world geometry is requested later.
    pub(crate) fn placement_units(&self, t: Transform) -> Result<usize> {
        if t == Transform::IDENTITY {
            Ok(self.units())
        } else {
            Ok(self.transformed(t)?.units())
        }
    }

    pub fn transformed(&self, t: Transform) -> Result<Self> {
        if t == Transform::IDENTITY {
            return Ok(self.clone());
        }
        // This is also public for callers with their own transform.
        t.checked()?;
        Ok(match self {
            Self::Line { start, end } => Self::Line {
                start: checked(t.point(*start))?,
                end: checked(t.point(*end))?,
            },
            Self::Worksheet(ws) => Self::Worksheet(crate::worksheets::Worksheet {
                origin: checked(t.point(ws.origin))?,
                axis_x: checked(t.vector(ws.axis_x))?,
                axis_y: checked(t.vector(ws.axis_y))?,
                table: ws.table.clone(),
            }),
            Self::Image(image) => Self::Image(crate::raster::Raster {
                origin: checked(t.point(image.origin))?,
                axis_x: checked(t.vector(image.axis_x))?,
                axis_y: checked(t.vector(image.axis_y))?,
                ..image.clone()
            }),
            Self::Text(text) => {
                let mut result = text.clone();
                let (sin, cos) = text.rotation_deg.to_radians().sin_cos();
                let [x, y] = t.vector([cos, sin]);
                let sx = x.hypot(y);
                let sy = t.determinant().abs() / sx;
                result.origin = checked(t.point(text.origin))?;
                result.rotation_deg = y.atan2(x).to_degrees();
                result.height *= sy;
                result.width = text.width.map(|w| w * sx);
                result.box_height = text.box_height.map(|h| h * sy);
                for style in &mut result.styles {
                    style.height *= sy;
                }
                for advance in &mut result.advances {
                    *advance *= sx;
                }
                if !result.height.is_finite()
                    || result.height <= 0.
                    || result.width.is_some_and(|w| !w.is_finite())
                    || result.box_height.is_some_and(|h| !h.is_finite())
                    || result
                        .styles
                        .iter()
                        .any(|s| !s.height.is_finite() || s.height <= 0.)
                    || result.advances.iter().any(|w| !w.is_finite())
                {
                    return Err("invalid transformed text metrics");
                }
                Self::Text(result)
            }
            Self::Shape(Shape::Ellipse {
                center,
                axis_x,
                axis_y,
                start_deg,
                sweep_deg,
            }) => Self::Shape(Shape::Ellipse {
                center: checked(t.point(*center))?,
                axis_x: checked(t.vector(*axis_x))?,
                axis_y: checked(t.vector(*axis_y))?,
                start_deg: *start_deg,
                sweep_deg: *sweep_deg,
            }),
            Self::Shape(Shape::Path {
                vertices,
                closed,
                controls,
                approximation,
            }) => {
                let mut output = Vec::with_capacity(vertices.len());
                let mut note = *approximation;
                let similar = t.similarity();
                let sign = t.determinant().signum();
                for (i, &v) in vertices.iter().enumerate() {
                    let point = checked(t.point(v.point))?;
                    if !similar && v.bulge != 0. && (*closed || i + 1 < vertices.len()) {
                        let next = vertices[(i + 1) % vertices.len()].point;
                        arc_chords(t, v, next, &mut output)?;
                        note = Some(ELLIPTIC_ARC);
                    } else {
                        output.push(Vertex {
                            point,
                            bulge: v.bulge * sign,
                            visible: v.visible,
                        });
                    }
                    if output.len() > MAX_PATH_VERTICES {
                        return Err("transformed path vertex limit exceeded");
                    }
                }
                let mut controls = controls.clone();
                let scale = t.0[0].hypot(t.0[1]);
                for c in &mut controls {
                    c.point = checked(t.point(c.point))?;
                    c.control = c.control.map(|p| checked(t.point(p))).transpose()?;
                    // Under anisotropic scaling there is no single world
                    // radius. Keep the source radius with the affine frame.
                    if similar {
                        c.radius *= scale;
                    }
                    if !c.radius.is_finite() {
                        return Err("invalid transformed radius");
                    }
                }
                Self::Shape(Shape::Path {
                    vertices: output,
                    closed: *closed,
                    controls,
                    approximation: note,
                })
            }
        })
    }
}

/// Subdivide in the original circle, then map the chords. The Frobenius norm
/// bounds the maximum stretch. Sagitta <= r * angle² / 8 for each chord.
fn arc_chords(t: Transform, v: Vertex, end: [f64; 2], out: &mut Vec<Vertex>) -> Result<()> {
    let [x, y] = v.point;
    let (dx, dy) = (end[0] - x, end[1] - y);
    let factor = 0.25 * (v.bulge.recip() - v.bulge);
    let (rx, ry) = (dy * factor - 0.5 * dx, -dx * factor - 0.5 * dy);
    let [a, b, c, d, _, _] = t.0;
    let scale = a.hypot(b).hypot(c.hypot(d));
    let sweep = 4. * v.bulge.atan();
    let n = (sweep.abs() * (scale * rx.hypot(ry) / (8. * PLACEMENT_TOLERANCE)).sqrt()).ceil();
    if !n.is_finite() || n > (MAX_PATH_VERTICES - out.len()) as f64 {
        return Err("transformed path vertex limit exceeded");
    }
    let count = (n as usize).max(1);
    for i in 0..count {
        let angle = sweep * i as f64 / count as f64;
        let s = angle.sin();
        let dc = -2. * (angle * 0.5).sin().powi(2);
        let point = checked(t.point([x + dc * rx - s * ry, y + dc * ry + s * rx]))?;
        out.push(Vertex {
            point,
            bulge: 0.,
            visible: v.visible,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn arc() -> Geometry {
        Geometry::Shape(Shape::Path {
            vertices: vec![
                Vertex {
                    point: [1., 0.],
                    bulge: 1.,
                    visible: false,
                },
                Vertex {
                    point: [-1., 0.],
                    bulge: 0.,
                    visible: true,
                },
            ],
            closed: false,
            controls: vec![],
            approximation: None,
        })
    }
    #[test]
    fn reflections_and_anisotropic_arcs() {
        let Geometry::Shape(Shape::Path { vertices, .. }) = arc()
            .transformed(Transform([-2., 0., 0., 2., 5., 0.]))
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(vertices[0].point, [3., 0.]);
        assert_eq!(vertices[0].bulge, -1.);
        let Geometry::Shape(Shape::Path {
            vertices,
            approximation,
            ..
        }) = arc()
            .transformed(Transform([2., 0., 0., -3., 0., 0.]))
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(approximation, Some(ELLIPTIC_ARC));
        assert!(vertices.len() > 10);
        for p in &vertices[..vertices.len() - 1] {
            assert!(!p.visible);
            assert_eq!(p.bulge, 0.);
            assert!(((p.point[0] / 2.).hypot(p.point[1] / 3.) - 1.).abs() < 1e-10);
            assert!(p.point[1] <= 0.);
        }
        assert_eq!(vertices.last().unwrap().point, [-2., 0.]);
        assert!(arc()
            .transformed(Transform([1e30, 0., 0., 1., 0., 0.]))
            .is_err());
    }
}
