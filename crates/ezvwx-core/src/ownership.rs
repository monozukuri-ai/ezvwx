//! Validate each sibling list before interpreting any geometry.
//!
//! The value at +0x26 is an opaque sibling key, not an offset. With VW27 the
//! end record additionally points at the parent. Older-format exports marked
//! "VectorWorks 214" zero these links, but keep the same depth-first ordering.
use std::collections::HashMap;

use crate::{Error, IndexedFile, Profile};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Layout {
    Native2014,
    Export2017,
    Native2018,
    Export2018,
    Native2019,
    Native2021,
    Native2022,
    Export2022,
    Native2023,
    Export2023,
    Export2024,
    Export2025,
    Native2026,
    Export2026,
    Native2027,
}

impl Layout {
    pub(crate) fn identify(index: &IndexedFile<'_>, data: &[u8]) -> Result<Self, Error> {
        let info = index.inspection();
        if info.profile == Profile::Snappy64 {
            let saved = info
                .version_text
                .split_ascii_whitespace()
                .last()
                .unwrap_or("");
            let code = u32::from_be_bytes(data[0x34..0x38].try_into().unwrap());
            // Numeric codes and string tags must agree. Only the original
            // synthetic VW27 controls omit the numeric code.
            let major = saved
                .strip_prefix("VW")
                .and_then(|tag| tag.split_once('.'))
                .filter(|(_, tail)| {
                    tail.split('.')
                        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                })
                .map(|(major, _)| major);
            let native = match (code, major) {
                (210, Some("26")) => Some(Self::Native2021),
                (0 | 214, Some("27")) => Some(Self::Native2022),
                (217, Some("28")) => Some(Self::Native2023),
                (228, Some("31")) => Some(Self::Native2026),
                (232, Some("32")) => Some(Self::Native2027),
                _ => None,
            };
            if let Some(layout) = native {
                return Ok(layout);
            }
            let export = match (code, info.version_text.as_str()) {
                (214, "VectorWorks 214") => Some(Self::Export2022),
                (217, "VectorWorks 217") => Some(Self::Export2023),
                (220, "VectorWorks 220") => Some(Self::Export2024),
                (223, "VectorWorks 223") => Some(Self::Export2025),
                (228, "VectorWorks 228") => Some(Self::Export2026),
                _ => None,
            };
            if let Some(layout) = export {
                return Ok(layout);
            }
        }
        Err(Error::UnsupportedVersion {
            version: info.version_text.clone(),
            profile: info.profile.as_str(),
        })
    }
}

fn u64_at(record: &[u8], pos: usize) -> u64 {
    // Snappy64 has a checked 0x50-byte common header. End links are
    // separately length-checked before reading at 0x50.
    u64::from_le_bytes(record[pos..pos + 8].try_into().unwrap())
}

#[derive(Default)]
struct List {
    ids: Vec<usize>,
    split: usize,
}

#[derive(Default)]
pub(crate) struct Ownership {
    lists: HashMap<usize, List>,
}

impl Ownership {
    pub(crate) fn parents(&self, count: usize) -> Vec<Option<(usize, bool)>> {
        let mut parents = vec![None; count];
        for (&owner, list) in &self.lists {
            for (n, &child) in list.ids.iter().enumerate() {
                parents[child] = Some((owner, n < list.split));
            }
        }
        parents
    }

    pub fn children(&self, id: usize) -> &[usize] {
        self.lists.get(&id).map_or(&[], |l| &l.ids[l.split..])
    }

    pub fn aux(&self, id: usize) -> &[usize] {
        self.lists.get(&id).map_or(&[], |l| &l.ids[..l.split])
    }

    pub fn read(
        index: &IndexedFile<'_>,
        layout: Layout,
        settings_start: usize,
    ) -> Result<Self, Error> {
        let records = index.records();
        let bytes = |i| index.record_bytes(i).unwrap();
        let err = |i: usize, reason: &'static str| Error::stream(records[i].offset, reason);
        let mut bounds = HashMap::new();
        let mut aux_end = std::collections::HashSet::new();
        for (id, rec) in records.iter().enumerate() {
            let b = bytes(id);
            let owner = u64_at(b, 0x26);
            if owner == 0 {
                // A VW 2023 export can replace the final auxiliary record
                // with an empty type-128 marker. Bind it to the preceding
                // list only if the following sibling resumes that owner or
                // its parent. Never use it as a record or parent.
                if layout == Layout::Export2023
                    && rec.type_code == 128
                    && id > 1
                    && id + 1 < records.len()
                    && b.len() == 0x50
                    && u64_at(b, 8) == 0
                    && u64_at(b, 0x10) == 0
                    && matches!(records[id - 1].type_code, 48 | 76 | 110 | 114 | 121)
                    && u64_at(bytes(id - 1), 8) != 0
                    && u64_at(bytes(id - 1), 0x10) == 0
                {
                    let prev = u64_at(bytes(id - 1), 0x26);
                    let next = u64_at(bytes(id + 1), 0x26);
                    if let Some(&(first, _)) = bounds.get(&prev) {
                        if first > 0
                            && u64_at(bytes(first - 1), 0x10) != 0
                            && (next == prev || next == u64_at(bytes(first - 1), 0x26))
                        {
                            aux_end.insert(id - 1);
                            continue;
                        }
                    }
                }
                // A single empty auxiliary marker between siblings. It must
                // never start another list, or hide a missing parent link.
                if id > 0
                    && rec.type_code == 128
                    && b.len() == 0x50
                    && u64_at(b, 8) == 0
                    && u64_at(b, 0x10) == 0
                    && (u64_at(bytes(id - 1), 0x10) != 0
                        || (matches!(layout, Layout::Export2017 | Layout::Export2018)
                            && records[id - 1].type_code == 80))
                    && index
                        .record_bytes(id + 1)
                        .is_some_and(|next| u64_at(next, 0x26) == u64_at(bytes(id - 1), 0x26))
                {
                    continue;
                }
                return Err(err(id, "missing record owner"));
            }
            let span = bounds.entry(owner).or_insert((id, id));
            span.1 = id;
        }

        // Check the required layer terminators first, including empty layers.
        for (id, rec) in records
            .iter()
            .enumerate()
            .filter(|(_, r)| r.type_code == 31)
        {
            let Some(next) = index.record_bytes(id + 1) else {
                return Err(err(id, "missing design-layer terminator"));
            };
            let Some(&(first, end)) = bounds.get(&u64_at(next, 0x26)) else {
                return Err(err(id, "ambiguous design-layer owner or terminator"));
            };
            if first != id + 1 || records[end].type_code != 0 {
                if records.get(end + 1).is_some_and(|r| r.type_code == 0) {
                    return Err(err(id, "ambiguous design-layer owner or terminator"));
                }
                return Err(Error::stream(rec.offset, "missing design-layer terminator"));
            }
        }

        let mut stack = Vec::new();
        let mut root_ended = false;
        let mut tree = Self::default();
        let base = index.inspection().body_offset;
        for (id, rec) in records.iter().enumerate() {
            let b = bytes(id);
            let owner = u64_at(b, 0x26);
            if owner == 0 {
                continue;
            }
            let (first, end) = bounds[&owner];
            if first == id {
                if first > 0 && records[first - 1].type_code == 0 {
                    return Err(err(
                        id,
                        "ambiguous design-layer owner or detached sibling list",
                    ));
                }
                stack.push(owner);
            }
            if stack.last() != Some(&owner) {
                return Err(err(id, "crossing owner intervals"));
            }
            let last = id == end;
            if last {
                stack.pop();
                if u64_at(b, 8) != 0 && first != 0 && !aux_end.contains(&id) {
                    return Err(err(id, "unterminated sibling list"));
                }
            }
            if rec.type_code == 0 {
                if !last || b.len() < 0x58 {
                    return Err(err(id, "ambiguous design-layer owner or terminator"));
                }
                let link = u64_at(b, 0x50);
                let parent = first.checked_sub(1);
                let expected = match layout {
                    Layout::Export2017 | Layout::Export2018 => owner,
                    Layout::Export2022
                    | Layout::Export2023
                    | Layout::Export2024
                    | Layout::Export2025
                    | Layout::Export2026 => 0,
                    _ => parent.map_or(settings_start, |p| base + records[p].offset) as u64,
                };
                if link != expected {
                    return Err(err(id, "invalid parent link in list terminator"));
                }
                if parent.is_none() {
                    root_ended = id + 1 == records.len() && u64_at(b, 8) == 0;
                }
                if let Some(parent) = parent {
                    let list = tree.lists.entry(parent).or_default();
                    let has_aux = u64_at(bytes(parent), 0x10) != 0;
                    if has_aux && list.split == 0 {
                        return Err(err(parent, "unterminated layer auxiliary list"));
                    }
                }
                continue;
            }
            if first == 0 {
                continue;
            }
            let parent = first - 1;
            let list = tree.lists.entry(parent).or_default();
            list.ids.push(id);
            if u64_at(b, 8) == 0 || aux_end.contains(&id) {
                if u64_at(bytes(parent), 0x10) == 0 || list.split != 0 {
                    return Err(err(id, "unexpected end of auxiliary list"));
                }
                list.split = list.ids.len();
            }
            if last && matches!(records[parent].type_code, 11 | 16 | 31 | 68 | 71 | 83 | 86) {
                return Err(err(parent, "missing container terminator"));
            }
        }
        if !root_ended {
            return Err(Error::stream(0, "missing document terminator"));
        }
        for (id, r) in records.iter().enumerate() {
            if matches!(r.type_code, 11 | 16 | 31 | 68 | 71 | 83 | 86)
                && !tree.lists.contains_key(&id)
            {
                return Err(err(id, "missing container list"));
            }
            if u64_at(bytes(id), 0x10) != 0
                && tree.aux(id).is_empty()
                && !records
                    .get(id + 1)
                    .is_some_and(|next| next.type_code == 128 && u64_at(bytes(id + 1), 0x26) == 0)
            {
                return Err(err(id, "missing auxiliary list"));
            }
        }
        Ok(tree)
    }
}
