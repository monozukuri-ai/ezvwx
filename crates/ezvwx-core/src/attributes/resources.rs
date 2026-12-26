use super::word;

#[derive(Clone, Debug, PartialEq)]
pub struct LineType {
    pub id: usize,
    /// Raw mode byte. The evidence does not establish its scaling semantics.
    pub flags: u8,
    /// Alternating dash and gap lengths, both positive. The first item is ink.
    pub dashes_inches: Vec<f64>,
}

impl LineType {
    pub(super) fn read(id: usize, bytes: &[u8]) -> Result<Self, &'static str> {
        let &n = bytes.get(0x61).ok_or("truncated line type")?;
        // Some complex styles have no dash table at all. A zero-length
        // sequence would be indistinguishable from a continuous line in DXF.
        if n == 0 || n > 10 || n % 2 != 0 {
            return Err("unsupported line type dash count");
        }
        // +0x62 is *not* the first dash length. The following n doubles
        // are cumulative positions, ending at the repeat length.
        let ends = bytes
            .get(0x6a..0x6a + 8 * usize::from(n))
            .ok_or("truncated dash table")?;
        let mut dashes_inches = Vec::with_capacity(usize::from(n));
        let mut start = 0.0;
        for item in ends.chunks_exact(8) {
            let end = f64::from_le_bytes(item.try_into().unwrap());
            if !end.is_finite() || end <= start {
                return Err("invalid cumulative dash positions");
            }
            dashes_inches.push(end - start);
            start = end;
        }
        Ok(Self {
            id,
            flags: bytes[0x60],
            dashes_inches,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hatch {
    pub id: usize,
    pub flags: u8,
    /// Index of the saved background colour. The flags determine its use.
    pub background: u16,
    pub lines: Vec<HatchLine>,
}

impl Hatch {
    /// Low bit of the hatch flags, interpreted as page-based scaling.
    pub fn paper_space(&self) -> bool {
        self.flags & 1 != 0
    }

    pub(super) fn read(id: usize, bytes: &[u8]) -> Result<Self, &'static str> {
        let lines = bytes.get(0x58..).ok_or("truncated hatch header")?;
        let n = usize::from(word(bytes, 0x56));
        if n == 0 || lines.len() != n * 60 {
            return Err("hatch line count does not match record size");
        }
        Ok(Self {
            id,
            flags: bytes[0x51],
            background: word(bytes, 0x54),
            lines: lines
                .chunks_exact(60)
                .map(HatchLine::read)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// One vector-fill layer. Coordinates and vectors are in (x, y) order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HatchLine {
    pub base_inches: [f64; 2],
    pub period_inches: [f64; 2],
    pub offset_inches: [f64; 2],
    pub dash_fraction: f64,
    pub color: u16,
    pub weight_mils: u8,
}

impl HatchLine {
    fn read(bytes: &[u8]) -> Result<Self, &'static str> {
        let mut values = [0.0; 7];
        for (dst, data) in values.iter_mut().zip(bytes[..56].chunks_exact(8)) {
            *dst = f64::from_le_bytes(data.try_into().unwrap());
            if !dst.is_finite() {
                return Err("non-finite hatch field");
            }
        }
        let [y, x, dy, dx, oy, ox, dash_fraction] = values;
        if !(0.0..=1.0).contains(&dash_fraction) || (dx == 0.0 && dy == 0.0) {
            return Err("invalid hatch period or dash fraction");
        }
        Ok(Self {
            base_inches: [x, y],
            period_inches: [dx, dy],
            offset_inches: [ox, oy],
            dash_fraction,
            color: word(bytes, 56),
            weight_mils: bytes[58],
        })
    }
}
