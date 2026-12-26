//! Catalog dimension definitions independently from their visible occurrences.
//! A chain dimension may also store definition copies in its first group.

use crate::building::word;
use crate::dimensions::{self, Dimension, Markers};
use crate::ownership::Ownership;
use crate::sheets::Sheet;
use crate::text::decode_text;
use crate::IndexedFile;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Design,
    Sheet,
    Annotation,
    Definition,
    Other,
}

#[derive(Debug)]
pub struct DimensionRecord {
    pub id: usize,
    pub offset: usize,
    pub class_id: u32,
    pub layer_id: Option<usize>,
    pub viewport_id: Option<usize>,
    /// Original ownership, not a symbol occurrence.
    pub path: Vec<usize>,
    pub space: Space,
    pub auxiliary: bool,
    /// ID of the actual dimension when this is a chain editing copy.
    pub replica_of: Option<usize>,
    pub child_ids: Vec<usize>,
    pub labels: Vec<(usize, String)>,
    pub definition: Result<Dimension, &'static str>,
}

pub(crate) fn catalog(
    index: &IndexedFile<'_>,
    tree: &Ownership,
    sheets: &[Sheet],
    tables: &crate::Tables,
    attachments: &crate::building::Attachments,
) -> BTreeMap<usize, DimensionRecord> {
    let mut dimensions = BTreeMap::new();
    if !index.inspection().type_counts.contains_key(&63) {
        return dimensions;
    }
    let owners = tree.parents(index.records().len());
    let viewports: HashMap<_, _> = sheets
        .iter()
        .flat_map(|s| &s.viewports)
        .map(|v| (v.id, v.annotation_group_id))
        .collect();
    let layers: HashMap<_, _> = tables.layers.iter().map(|l| (l.id, l.kind)).collect();
    let kind = |i: usize| index.records()[i].type_code;
    for (id, r) in index
        .records()
        .iter()
        .enumerate()
        .filter(|(_, r)| r.type_code == 63)
    {
        let mut layer_id = None;
        let mut viewport_id = None;
        let mut space = Space::Other;
        let mut auxiliary = false;
        let mut path = vec![id];
        let mut node = id;
        while let Some((parent, aux)) = owners[node] {
            if path.len() >= super::document::MAX_DEPTH {
                space = Space::Other;
                break;
            }
            path.push(parent);
            if kind(parent) == 122 && viewports.get(&parent) == Some(&Some(node)) {
                viewport_id = Some(parent);
                space = Space::Annotation;
            } else {
                auxiliary |= aux;
            }
            if kind(parent) == 16 {
                space = Space::Definition;
                break;
            }
            if kind(parent) == 31 {
                layer_id = Some(parent);
                if viewport_id.is_none() {
                    space = match layers.get(&parent) {
                        Some(crate::LayerKind::Design) => Space::Design,
                        Some(crate::LayerKind::Sheet) => Space::Sheet,
                        _ => Space::Other,
                    };
                }
                break;
            }
            node = parent;
        }
        path.reverse();
        let b = index.record_bytes(id).unwrap();
        let child_ids = tree.children(id).to_vec();
        // Do not use the formatted string to infer a numeric measurement.
        let labels = child_ids
            .iter()
            .flat_map(|&i| {
                std::iter::once(i).chain(
                    tree.children(i)
                        .iter()
                        .copied()
                        .filter(move |_| kind(i) == 11),
                )
            })
            .filter(|&i| kind(i) == 10)
            .filter_map(|i| {
                decode_text(index.record_bytes(i)?)
                    .ok()
                    .map(|t| (i, t.text))
            })
            .collect();
        dimensions.insert(
            id,
            DimensionRecord {
                id,
                offset: r.offset,
                class_id: word(b, 0x20).unwrap(),
                path,
                layer_id,
                viewport_id,
                space,
                auxiliary,
                replica_of: None,
                child_ids,
                labels,
                definition: dimensions::decode(b),
            },
        );
    }
    // NNA_ChainDim keeps a private group, followed by the actual dimensions.
    // Compare the complete, ordered sequence of witness points and directions.
    // The private copies can themselves have visible, outdated line caches.
    for (id, _) in index
        .records()
        .iter()
        .enumerate()
        .filter(|(_, r)| r.type_code == 86)
    {
        let Some((&group, items)) = tree.children(id).split_first() else {
            continue;
        };
        if items.is_empty()
            || kind(group) != 11
            || tree.children(group).len() != items.len()
            || !tree
                .aux(id)
                .iter()
                .filter_map(|i| attachments.items.get(i))
                .any(|r| r.parametric && r.name.as_deref() == Some("NNA_ChainDim"))
        {
            continue;
        }
        let equal = tree
            .children(group)
            .iter()
            .zip(items)
            .all(|(&copy, &target)| {
                let definition = |i| dimensions.get(&i).and_then(|d| d.definition.as_ref().ok());
                definition(copy).is_some()
                    && definition(copy) == definition(target)
                    && !tree.children(target).is_empty()
            });
        if equal {
            for (&copy, &target) in tree.children(group).iter().zip(items) {
                dimensions.get_mut(&copy).unwrap().replica_of = Some(target);
            }
        }
    }
    dimensions
}

pub(crate) fn markers(
    index: &IndexedFile<'_>,
    tree: &Ownership,
    id: usize,
) -> Result<Option<Markers>, &'static str> {
    let mut links = tree
        .aux(id)
        .iter()
        .copied()
        .filter(|&j| index.records()[j].type_code == 125);
    let Some(first) = links.next() else {
        return Ok(None);
    };
    if links.next().is_some() {
        return Err("multiple endpoint marker records");
    }
    dimensions::decode_markers(index.record_bytes(first).unwrap()).map(Some)
}
