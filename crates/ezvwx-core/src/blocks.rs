use crate::{Error, MAX_STREAM_BYTES};
use snap::raw::{decompress_len, Decoder};

pub(crate) struct Decoded {
    pub bytes: Vec<u8>,
    pub count: usize,
    pub largest: usize,
}

fn visit_blocks(
    body: &[u8],
    base: usize,
    mut visit: impl FnMut(usize, &[u8], usize) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut pos = 0;
    while pos < body.len() {
        let offset = base + pos;
        let len = body
            .get(pos..pos + 4)
            .ok_or_else(|| Error::file(offset, "truncated Snappy block length"))?;
        let size = u32::from_le_bytes(len.try_into().unwrap()) as usize;
        pos += 4;
        if size == 0 || size > body.len() - pos {
            return Err(Error::file(offset, "invalid compressed block size"));
        }
        let block = &body[pos..pos + size];
        let expanded = decompress_len(block).map_err(|e| Error::file(offset + 4, e.to_string()))?;
        if expanded == 0 {
            return Err(Error::file(offset + 4, "empty Snappy block"));
        }
        // A literal stores its bytes verbatim and a copy tag emits at most 64
        // bytes. Reject impossible sizes before allocating the output buffer.
        if expanded > size.saturating_mul(64) {
            return Err(Error::file(offset + 4, "impossible Snappy expanded size"));
        }
        visit(offset + 4, block, expanded)?;
        pos += size;
    }
    Ok(())
}

pub(crate) fn decode(body: &[u8], base: usize) -> Result<Decoded, Error> {
    let mut total = 0;
    let mut largest = 0;
    let mut count = 0;
    visit_blocks(body, base, |offset, _, expanded| {
        if expanded > MAX_STREAM_BYTES - total {
            return Err(Error::file(
                offset,
                "expanded stream exceeds 1 GiB inspection limit",
            ));
        }
        total += expanded;
        largest = largest.max(expanded);
        count += 1;
        Ok(())
    })?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(total)
        .map_err(|_| Error::file(base, "cannot allocate expanded stream"))?;
    bytes.resize(total, 0);
    let mut decoder = Decoder::new();
    let mut pos = 0;
    visit_blocks(body, base, |offset, block, expanded| {
        decoder
            .decompress(block, &mut bytes[pos..pos + expanded])
            .map_err(|e| Error::file(offset, e.to_string()))?;
        pos += expanded;
        Ok(())
    })?;
    Ok(Decoded {
        bytes,
        count,
        largest,
    })
}
