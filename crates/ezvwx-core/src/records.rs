use crate::{Error, MAX_RECORDS};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Profile {
    Raw32,
    Raw64,
    Snappy64,
}

impl Profile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Raw32 => "raw32",
            Self::Raw64 => "raw64",
            Self::Snappy64 => "snappy64",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Record {
    pub offset: usize,
    pub size: usize,
    pub type_code: u8,
}

pub(crate) fn scan(stream: &[u8], profile: Profile) -> Result<Vec<Record>, Error> {
    let (minimum, type_byte) = match profile {
        Profile::Raw32 => (0x28, 0x0d),
        Profile::Raw64 => (0x48, 0x19),
        Profile::Snappy64 => (0x50, 0x19),
    };
    let mut records = Vec::new();
    let mut pos = 0;
    while pos < stream.len() {
        let tail = &stream[pos..];
        if tail.len() < minimum {
            return Err(Error::stream(pos, "truncated record header"));
        }
        let size = match profile {
            Profile::Raw32 => u64::from(u32::from_le_bytes(tail[..4].try_into().unwrap())),
            _ => u64::from_le_bytes(tail[..8].try_into().unwrap()),
        };
        if size < minimum as u64 || size > tail.len() as u64 {
            return Err(Error::stream(pos, format!("invalid record size {size}")));
        }
        if records.len() == MAX_RECORDS {
            return Err(Error::stream(pos, "record count exceeds inspection limit"));
        }
        records.push(Record {
            offset: pos,
            size: size as usize,
            type_code: tail[type_byte],
        });
        pos += size as usize;
    }
    Ok(records)
}

pub(crate) fn scan_raw(body: &[u8], body_offset: usize) -> Result<(Profile, Vec<Record>), Error> {
    // With a bounded input below 4 GiB, a valid u64 length has zero high bits.
    // Both raw layouts then have identical boundaries. Resolve using the type
    // column: a whole saved document includes records other than terminators (0).
    let mut records = scan(body, Profile::Raw32)?;
    let fits_wide = records
        .iter()
        .all(|r| r.size >= 0x48 && body[r.offset + 4..r.offset + 8] == [0; 4]);
    if !fits_wide {
        return Ok((Profile::Raw32, records));
    }
    let has_narrow_type = records.iter().any(|r| r.type_code != 0);
    let has_wide_type = records.iter().any(|r| body[r.offset + 0x19] != 0);
    match (has_narrow_type, has_wide_type) {
        (true, false) => Ok((Profile::Raw32, records)),
        (false, true) => {
            for r in &mut records {
                r.type_code = body[r.offset + 0x19];
            }
            Ok((Profile::Raw64, records))
        }
        _ => Err(Error::Ambiguous {
            offset: body_offset,
            candidates: "raw record type columns",
        }),
    }
}
