//! 2D affine transforms, in millimetres, including signed instance scales.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform(pub [f64; 6]);

pub(crate) fn real(bytes: &[u8], offset: usize) -> Result<f64, &'static str> {
    let raw = bytes
        .get(offset..offset + 8)
        .ok_or("truncated coordinate")?;
    let value = f64::from_le_bytes(raw.try_into().unwrap());
    value
        .is_finite()
        .then_some(value)
        .ok_or("non-finite coordinate")
}

pub(crate) fn point_yx(bytes: &[u8], offset: usize) -> Result<[f64; 2], &'static str> {
    Ok([real(bytes, offset + 8)?, real(bytes, offset)?])
}

impl Transform {
    pub const IDENTITY: Self = Self([1., 0., 0., 1., 0., 0.]);

    pub fn vector(self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [a, b, c, d, _, _] = self.0;
        [a * x + c * y, b * x + d * y]
    }

    pub fn point(self, p: [f64; 2]) -> [f64; 2] {
        let [x, y] = self.vector(p);
        [x + self.0[4], y + self.0[5]]
    }

    pub fn determinant(self) -> f64 {
        let [a, b, c, d, _, _] = self.0;
        a * d - b * c
    }

    /// Whether rotation and signed per-axis scale suffice for a 2D INSERT.
    /// Parent and child placements are tested in their respective local frames.
    pub fn orthogonal(self) -> bool {
        let [a, b, c, d, _, _] = self.0;
        let (u, v) = (a.hypot(b), c.hypot(d));
        (a / u * (c / v) + b / u * (d / v)).abs() <= 1e-10
    }

    pub fn similarity(self) -> bool {
        let [a, b, c, d, _, _] = self.0;
        let u = a.hypot(b);
        (u - c.hypot(d)).abs() <= 1e-10 * u && self.orthogonal()
    }

    pub(crate) fn checked(self) -> Result<Self, &'static str> {
        let [a, b, c, d, _, _] = self.0;
        let det = self.determinant();
        if self.0.iter().all(|v| v.is_finite())
            && det.is_finite()
            && det.abs() > 1e-12 * a.hypot(b) * c.hypot(d)
        {
            Ok(self)
        } else {
            Err("singular or non-finite placement")
        }
    }

    /// Apply child in this frame. The translation is affected by the
    /// parent's axes, never by the child's own scale.
    pub fn compose(self, child: Self) -> Result<Self, &'static str> {
        let [a, b, c, d, e, f] = child.0;
        let [xx, xy] = self.vector([a, b]);
        let [yx, yy] = self.vector([c, d]);
        let [tx, ty] = self.point([e, f]);
        Self([xx, xy, yx, yy, tx, ty]).checked()
    }

    /// The 4x3 matrix stores the local x, y, z directions followed by (x,y,z).
    pub(crate) fn decode(b: &[u8], symbol: bool) -> Result<Self, &'static str> {
        let pos = if symbol { 0x96 } else { 0xf0 };
        let mut m = [0.; 12];
        for (i, value) in m.iter_mut().enumerate() {
            *value = real(b, pos + 8 * i)?;
        }
        // A tilted 3D insert needs projection, not just the upper 2x2 part.
        if [m[2], m[5], m[6], m[7]].iter().any(|v| v.abs() > 1e-8) {
            return Err("non-planar placement");
        }
        let (sx, sy) = if symbol {
            (real(b, 0x100)?, real(b, 0x108)?)
        } else {
            (1., 1.)
        };
        Self([m[0] * sx, m[1] * sx, m[3] * sy, m[4] * sy, m[9], m[10]]).checked()
    }
}

#[cfg(test)]
mod tests {
    use super::Transform;
    #[test]
    fn signed_scale_then_rotation_then_parent() {
        let local = Transform([0., 2., 3., 0., 200., 300.]);
        let outer = Transform([1., 0., 0., 1., 500., 50.]);
        let world = outer.compose(local).unwrap();
        assert_eq!(world.point([80., 30.]), [790., 510.]);
        assert!(world.determinant() < 0.);
        assert!(!world.similarity());
        assert!(Transform([1., 0., 0., -1., 1., 2.]).similarity());
    }
}
