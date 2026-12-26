//! The two 10-byte fields of the type 125 auxiliary record.

/// Paper dimensions need the layer or viewport scale denominator to draw in
/// local units. The thickness fields retain the undecoded settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    /// Saved shape and option bits, including 0 arrow, 2 round and 0x103 slash.
    pub style: u16,
    pub size_mm: f64,
    pub width_mm: f64,
    /// Half-angle for a straight arrow, inclination for a slash.
    pub angle_deg: u8,
    pub thickness_basis: u8,
    pub thickness: u8,
    /// Raw visibility byte. Some saved plug-in graphics use values other than 0/1.
    pub visibility_code: u8,
    /// None if the visibility is unknown or the saved visible marker has zero size.
    pub visible: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Markers {
    pub start: Marker,
    pub end: Marker,
}

impl Markers {
    pub(crate) fn issue(&self) -> Option<&'static str> {
        for marker in [self.start, self.end] {
            if marker.visible.is_none() {
                return Some(if marker.visibility_code == 1 {
                    "empty visible marker"
                } else {
                    "unrecognized marker visibility"
                });
            }
        }
        None
    }
}

fn marker(b: &[u8]) -> Marker {
    const MM_PER_UNIT: f64 = 25.4 / 16384.;
    let size = u16::from_le_bytes([b[2], b[3]]);
    let visible = match b[7] {
        0 => Some(false),
        1 if size != 0 => Some(true),
        _ => None,
    };
    Marker {
        style: u16::from_le_bytes([b[0], b[1]]),
        size_mm: f64::from(size) * MM_PER_UNIT,
        width_mm: f64::from(u16::from_le_bytes([b[8], b[9]])) * MM_PER_UNIT,
        angle_deg: b[4],
        thickness_basis: b[5],
        thickness: b[6],
        visibility_code: b[7],
        visible,
    }
}

pub(crate) fn decode_markers(b: &[u8]) -> Result<Markers, &'static str> {
    if b.len() != 0x64 {
        return Err("unexpected marker record size");
    }
    Ok(Markers {
        start: marker(&b[0x50..0x5a]),
        end: marker(&b[0x5a..]),
    })
}
