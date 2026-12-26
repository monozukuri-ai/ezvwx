//! Structural VWX reader. Record offsets refer to the uncompressed record stream.

pub mod annotations;
pub mod attributes;
mod blocks;
pub mod building;
pub mod dimensions;
mod document;
mod geometry;
pub mod legacy;
mod ownership;
mod placement;
pub mod raster;
mod records;
pub mod shapes;
pub mod sheets;
mod tables;
mod text;
pub mod worksheets;

pub use document::{
    Container, Diagnostic, Document, Entity, LayerContents, LayerObject, Source, SymbolDefinition,
};
pub use geometry::Geometry;
pub use placement::Transform;
pub use tables::{Class, Layer, LayerKind, Tables, Units, Visibility};
pub use text::{Text, TextRun, TextStyle};

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub use ownership::Layout;
pub use records::{Profile, Record};
use thiserror::Error;

const MAX_FILE_BYTES: usize = 1 << 30;
const MAX_STREAM_BYTES: usize = 1 << 30;
const MAX_RECORDS: usize = 4_000_000;

#[derive(Debug, Error)]
pub enum Error {
    #[error("unsupported VWX version or layout, received {version:?} ({profile})")]
    UnsupportedVersion {
        version: String,
        profile: &'static str,
    },
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("file offset {offset:#x}: {reason}")]
    File { offset: usize, reason: String },
    #[error("record-stream offset {offset:#x}: {reason}")]
    Stream { offset: usize, reason: String },
    #[error("file offset {offset:#x}: ambiguous VWX body ({candidates})")]
    Ambiguous {
        offset: usize,
        candidates: &'static str,
    },
}

impl Error {
    fn file(offset: usize, reason: impl Into<String>) -> Self {
        Self::File {
            offset,
            reason: reason.into(),
        }
    }

    fn stream(offset: usize, reason: impl Into<String>) -> Self {
        Self::Stream {
            offset,
            reason: reason.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Inspection {
    pub version_text: String,
    pub build: u32,
    pub file_size: usize,
    pub body_offset: usize,
    pub profile: Profile,
    pub chunk_count: usize,
    pub max_expanded_block: usize,
    pub stream_bytes: usize,
    pub record_count: usize,
    pub min_record_bytes: usize,
    pub type_counts: BTreeMap<u8, usize>,
    /// First record-stream offset for each type, including unknown type codes.
    pub first_offsets: BTreeMap<u8, usize>,
}

struct Header {
    version_text: String,
    build: u32,
    settings_len: usize,
    body_offset: usize,
}

impl Header {
    fn parse(data: &[u8]) -> Result<Self, Error> {
        if data.len() > MAX_FILE_BYTES {
            return Err(Error::file(0, "file exceeds 1 GiB inspection limit"));
        }
        if data.len() < 0x58 {
            return Err(Error::file(data.len(), "truncated VWX header"));
        }
        if &data[0x3a..0x45] != b"VectorWorks" {
            return Err(Error::file(0x3a, "missing VectorWorks signature"));
        }
        let be32 = |offset| u32::from_be_bytes(data[offset..offset + 4].try_into().unwrap());
        if be32(0x54) as usize != data.len() {
            return Err(Error::file(
                0x54,
                "declared file size differs from input size",
            ));
        }
        let settings_len = be32(0) as usize;
        let start = be32(8) as usize;
        if start < 0x58
            || start > data.len()
            || settings_len < 4
            || settings_len > data.len() - start
        {
            return Err(Error::file(8, "settings block outside file"));
        }
        let inner = u32::from_le_bytes(data[start..start + 4].try_into().unwrap());
        if inner as usize != settings_len {
            return Err(Error::file(start, "settings block lengths disagree"));
        }
        let body_offset = start + settings_len;
        if body_offset == data.len() {
            return Err(Error::file(body_offset, "missing VWX body"));
        }
        let version = data[0x0e..0x20].split(|&b| b == 0).next().unwrap();
        let version_text = std::str::from_utf8(version)
            .map_err(|_| Error::file(0x0e, "invalid version string"))?
            .to_owned();
        Ok(Self {
            version_text,
            build: be32(0x50),
            settings_len,
            body_offset,
        })
    }
}

/// Owns the decoded stream for compressed input and borrows the original for raw input.
#[derive(Debug)]
pub struct IndexedFile<'a> {
    stream: Cow<'a, [u8]>,
    records: Vec<Record>,
    inspection: Inspection,
    // The internal legacy adapter may expand a record into the common
    // decoder layout. Public offsets and lengths always refer to the input.
    translated: Option<Vec<usize>>,
}

impl<'a> IndexedFile<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        let header = Header::parse(data)?;
        let body = &data[header.body_offset..];
        let raw = records::scan_raw(body, header.body_offset);
        // Snappy framing and raw record lengths include different bytes. Check both
        // interpretations to EOF before accepting one.
        let compressed = blocks::decode(body, header.body_offset).and_then(|decoded| {
            let records = records::scan(&decoded.bytes, Profile::Snappy64)?;
            Ok((decoded, records))
        });
        let (profile, stream, index, chunk_count, max_expanded_block) = match (raw, compressed) {
            (Ok(_), Ok(_)) => {
                return Err(Error::Ambiguous {
                    offset: header.body_offset,
                    candidates: "raw and Snappy",
                })
            }
            (Err(e @ Error::Ambiguous { .. }), _) => return Err(e),
            (Ok((profile, records)), Err(_)) => (profile, Cow::Borrowed(body), records, 0, 0),
            (Err(_), Ok((decoded, records))) => (
                Profile::Snappy64,
                Cow::Owned(decoded.bytes),
                records,
                decoded.count,
                decoded.largest,
            ),
            (Err(raw_err), Err(block_err)) => {
                // Only select which failure to display. Valid input is classified above.
                return Err(match header.settings_len {
                    0x880 | 0x9c0 | 0x9d4 => raw_err,
                    _ => block_err,
                });
            }
        };
        let mut type_counts = BTreeMap::new();
        let mut first_offsets = BTreeMap::new();
        let mut min_record_bytes = stream.len();
        for record in &index {
            *type_counts.entry(record.type_code).or_default() += 1;
            first_offsets
                .entry(record.type_code)
                .or_insert(record.offset);
            min_record_bytes = min_record_bytes.min(record.size);
        }
        let inspection = Inspection {
            version_text: header.version_text,
            build: header.build,
            file_size: data.len(),
            body_offset: header.body_offset,
            profile,
            chunk_count,
            max_expanded_block,
            stream_bytes: stream.len(),
            record_count: index.len(),
            min_record_bytes,
            type_counts,
            first_offsets,
        };
        Ok(Self {
            stream,
            records: index,
            inspection,
            translated: None,
        })
    }

    pub fn inspection(&self) -> &Inspection {
        &self.inspection
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn record_bytes(&self, ordinal: usize) -> Option<&[u8]> {
        let record = self.records.get(ordinal)?;
        if let Some(starts) = &self.translated {
            return self
                .stream
                .get(*starts.get(ordinal)?..*starts.get(ordinal + 1)?);
        }
        Some(&self.stream[record.offset..record.offset + record.size])
    }
}

/// Read a file once and return its summary, releasing the stream and index.
pub fn inspect_file(path: impl AsRef<Path>) -> Result<Inspection, Error> {
    Ok(IndexedFile::parse(&read_input(path)?)?.inspection)
}

fn read_input(path: impl AsRef<Path>) -> Result<Vec<u8>, Error> {
    let file = File::open(path)?;
    let size = file.metadata()?.len();
    if size > MAX_FILE_BYTES as u64 {
        return Err(Error::file(0, "file exceeds 1 GiB inspection limit"));
    }
    let mut data = Vec::new();
    data.try_reserve_exact(size as usize)
        .map_err(|_| Error::file(0, "cannot allocate input buffer"))?;
    file.take(MAX_FILE_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    Ok(data)
}
