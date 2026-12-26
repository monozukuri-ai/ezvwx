//! Type 63 definitions and type 125 endpoint markers.
//!
//! Coordinates are local to the owner. The saved drawing is a separate child
//! list, including the formatted label, extension lines and possible leaders.

use crate::placement::{point_yx, real};

mod markers;
#[cfg(test)]
mod tests;
pub(crate) use markers::decode_markers;
pub use markers::{Marker, Markers};

/// Definition geometry before applying a layer or viewport transform.
#[derive(Debug, Clone, PartialEq)]
pub struct Dimension {
    /// 0 linear, 2 ordinate, 3 radius, 4 diameter, 5 angular.
    pub kind_code: u16,
    /// First and second witness points, in millimetres.
    pub start: [f64; 2],
    pub end: [f64; 2],
    /// Saved direction, which can be opposite to the order of the points.
    pub direction: [f64; 2],
    /// Axial displacement, radial leader length or angular arc radius.
    pub offset: f64,
    /// Unrounded geometric value in mm, or degrees for an angular dimension.
    pub measurement: f64,
    /// Nominal dimension line, ordinate leader or first radial leader segment.
    /// For angular dimensions these bound the counterclockwise arc.
    pub line_start: [f64; 2],
    pub line_end: [f64; 2],
    /// Center of a circle or vertex of an angular dimension.
    pub center: Option<[f64; 2]>,
    /// Signed, document-local standard code. Custom names are unresolved.
    pub standard: i8,
    /// Nominal label height and gap in the local frame, in millimetres.
    pub text_height: f64,
    pub text_gap: f64,
    /// Primary label override only. Use the saved type 10 child for display.
    pub text_override: Option<String>,
}

fn text_override(b: &[u8]) -> Result<Option<String>, &'static str> {
    if b[0x24c] & 0x80 != 0 {
        return Ok(None);
    }
    // Unused bytes after the first NUL can contain arbitrary data.
    let units = b[0x11a..0x15a]
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .take_while(|u| *u != 0);
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map(Some)
        .map_err(|_| "invalid dimension label override")
}

type Point = [f64; 2];

struct Span {
    start: Point,
    end: Point,
    measurement: f64,
    center: Option<Point>,
}

fn axial(
    ordinate: bool,
    start: Point,
    end: Point,
    direction: Point,
    offset: f64,
) -> Result<Span, &'static str> {
    // The displacement is along the positive X or Y axis regardless of the
    // saved direction's sign. Sloped dimensions need separate controls.
    let axis = if direction[1].abs() <= 1e-10 {
        0
    } else if direction[0].abs() <= 1e-10 {
        1
    } else {
        return Err("unsupported oblique dimension");
    };
    let normal = 1 - axis;
    let mut line_start = start;
    let mut line_end = end;
    if ordinate {
        line_start = end;
        line_end[normal] += offset;
    } else {
        line_start[normal] += offset;
        line_end[normal] = line_start[normal];
    }
    Ok(Span {
        start: line_start,
        end: line_end,
        measurement: (end[axis] - start[axis]).abs(),
        center: None,
    })
}

fn radial(diameter: bool, start: Point, end: Point, direction: Point, offset: f64) -> Span {
    let center = if diameter {
        [start[0] * 0.5 + end[0] * 0.5, start[1] * 0.5 + end[1] * 0.5]
    } else {
        start
    };
    Span {
        start: end,
        end: [
            end[0] + offset * direction[0],
            end[1] + offset * direction[1],
        ],
        measurement: (end[0] - start[0]).hypot(end[1] - start[1]),
        center: Some(center),
    }
}

fn angular(b: &[u8], start: Point, end: Point, radius: f64) -> Result<Span, &'static str> {
    let center = point_yx(b, 0xee)?;
    // In the controlled angular drawing both corners encode the same point.
    if center != point_yx(b, 0xfe)? || radius <= 0. {
        return Err("unsupported angular dimension vertex or radius");
    }
    let ray = |p: Point| {
        let [x, y] = [p[0] - center[0], p[1] - center[1]];
        let len = x.hypot(y);
        if !len.is_finite() || len == 0. {
            return Err("invalid angular dimension ray");
        }
        let point = [
            center[0] + radius * (x / len),
            center[1] + radius * (y / len),
        ];
        Ok((y.atan2(x), point))
    };
    // The saved arc runs counterclockwise from the second ray to the first.
    let (a, line_start) = ray(end)?;
    let (b, line_end) = ray(start)?;
    Ok(Span {
        start: line_start,
        end: line_end,
        measurement: (b - a).to_degrees().rem_euclid(360.),
        center: Some(center),
    })
}

pub(crate) fn decode(b: &[u8]) -> Result<Dimension, &'static str> {
    if b.len() != 0x350 {
        return Err("unexpected dimension record size");
    }
    let kind_code = u16::from_le_bytes([b[0x9c], b[0x9d]]);
    let start = point_yx(b, 0x9e)?;
    let end = point_yx(b, 0xae)?;
    let offset = real(b, 0xbe)?;
    let direction = point_yx(b, 0xc6)?;
    let text_height = real(b, 0x10e)?;
    if text_height <= 0. {
        return Err("invalid dimension text height");
    }
    if (direction[0].hypot(direction[1]) - 1.).abs() > 1e-6 {
        return Err("invalid dimension direction");
    }
    let span = match kind_code {
        0 | 2 => axial(kind_code == 2, start, end, direction, offset)?,
        3 | 4 => radial(kind_code == 4, start, end, direction, offset),
        5 => angular(b, start, end, offset)?,
        _ => return Err("unsupported dimension type"),
    };
    if !span.measurement.is_finite() || !span.start.into_iter().chain(span.end).all(f64::is_finite)
    {
        return Err("non-finite dimension geometry");
    }
    Ok(Dimension {
        kind_code,
        start,
        end,
        direction,
        offset,
        measurement: span.measurement,
        line_start: span.start,
        line_end: span.end,
        center: span.center,
        standard: b[0x24a] as i8,
        text_height,
        text_gap: real(b, 0xe6)?,
        text_override: text_override(b)?,
    })
}
