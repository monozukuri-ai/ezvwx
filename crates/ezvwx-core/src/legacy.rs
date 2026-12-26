//! Semantic adapters for the uncompressed 2014, 2017, 2018 and 2019 layouts.
//!
//! The public index stays in source coordinates. Only the document reader
//! sees the translated fields.

mod records;
mod tables;
#[cfg(test)]
mod tests;

use crate::ownership::Ownership;
use crate::{Diagnostic, Document, Error, IndexedFile, Layout, Profile};

fn identify(index: &IndexedFile<'_>, data: &[u8]) -> Result<Layout, Error> {
    let info = index.inspection();
    let code = u32::from_be_bytes(data[0x34..0x38].try_into().unwrap());
    let version = info.version_text.as_str();
    let saved = version.split_ascii_whitespace().next_back().unwrap_or("");
    let native = |prefix: &str| {
        saved.strip_prefix(prefix).is_some_and(|suffix| {
            suffix
                .split('.')
                .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    match (info.profile, code) {
        (Profile::Raw32, 176) if native("VW19.") => Ok(Layout::Native2014),
        (Profile::Raw64, 191) if version == "VectorWorks 191" => Ok(Layout::Export2017),
        (Profile::Raw64, 195) if native("VW23.") => Ok(Layout::Native2018),
        (Profile::Raw64, 195) if version == "VectorWorks 195" => Ok(Layout::Export2018),
        (Profile::Raw64, 199) if native("VW24.") => Ok(Layout::Native2019),
        _ => Err(Error::UnsupportedVersion {
            version: info.version_text.clone(),
            profile: info.profile.as_str(),
        }),
    }
}

pub(crate) fn parse(index: &IndexedFile<'_>, data: &[u8]) -> Result<Document, Error> {
    let layout = identify(index, data)?;
    let start = u32::from_be_bytes(data[8..12].try_into().unwrap()) as usize;
    let settings = &data[start..index.inspection().body_offset];
    let (tables, mut names) = tables::read(index, layout, settings, start)?;
    let translated = records::translate(index, layout, &mut names)?;
    let tree = Ownership::read(&translated, layout, start)?;
    let mut document = Document::from_parts(&translated, data, layout, tables, tree)?;
    if names.escaped {
        for (&id, contents) in &mut document.contents {
            contents.report(Diagnostic {
                code: "legacy_encoding",
                message: "unconfirmed legacy name encoding, non-ASCII bytes preserved as escapes",
                action: "preserved",
                layer_id: id,
                class_id: 0,
                type_code: 31,
                first_id: id,
                offset: index.records()[id].offset,
                count: 1,
                path: vec![id],
            });
        }
    }
    Ok(document)
}
