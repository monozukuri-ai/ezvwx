//! Local design layer viewports and their type 29 layer links.
//! No file references are opened.
use super::{key, viewport::read_overrides, word, ClassEntry, Decode, LayerEntry, Resources};
use crate::ownership::Ownership;
use crate::placement::real;
use crate::{IndexedFile, Tables, Visibility};
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct DesignViewport {
    pub id: usize,
    pub settings_id: usize,
    pub link_ids: Vec<usize>,
    pub layers: Vec<LayerEntry>,
    pub classes: Vec<ClassEntry>,
}

#[derive(Debug, Clone, Copy)]
pub struct LayerLink {
    pub key: u32,
    pub layer_id: usize,
    pub flags: u16,
}

#[derive(Default, Debug)]
pub struct Links {
    pub targets: BTreeMap<usize, Decode<LayerLink>>,
    pub viewports: BTreeMap<usize, Decode<DesignViewport>>,
}

impl Links {
    pub(crate) fn read(index: &IndexedFile<'_>, tree: &Ownership, tables: &Tables) -> Self {
        let mut links = Self::default();
        if !index.records().iter().any(|r| r.type_code == 29) {
            return links;
        }
        let resources = Resources::new(index, tables);
        for (i, r) in index.records().iter().enumerate() {
            if r.type_code == 29 {
                links
                    .targets
                    .insert(i, link(index.record_bytes(i).unwrap(), &resources));
            } else if r.type_code == 86 {
                let ids: Vec<_> = tree
                    .children(i)
                    .iter()
                    .copied()
                    .filter(|&id| index.records()[id].type_code == 29)
                    .collect();
                if !ids.is_empty() {
                    links
                        .viewports
                        .insert(i, viewport(i, ids, index, tree, &resources));
                }
            }
        }
        links
    }
}

fn link(b: &[u8], resources: &Resources<'_>) -> Decode<LayerLink> {
    if b.len() != 0xf6 || b[0xf2..] != [0; 4] {
        return Err("unsupported design layer link record");
    }
    // All observed type 29 matrices are identity. Translation and reflection
    // live in the enclosing type 86. Do not guess the order for other cases.
    for (i, value) in [1., 0., 0., 0., 1., 0., 0., 0., 1., 0., 0., 0.]
        .into_iter()
        .enumerate()
    {
        if real(b, 0x8c + i * 8)? != value {
            return Err("unsupported layer link matrix");
        }
    }
    let id = key(b, 0xec);
    let layer_id = resources
        .layers
        .get(&id)
        .copied()
        .flatten()
        .ok_or("missing or ambiguous linked design layer")?;
    Ok(LayerLink {
        key: id,
        layer_id,
        flags: word(b, 0xf0),
    })
}

fn viewport(
    id: usize,
    link_ids: Vec<usize>,
    index: &IndexedFile<'_>,
    tree: &Ownership,
    resources: &Resources<'_>,
) -> Decode<DesignViewport> {
    let mut settings = tree.aux(id).iter().copied().filter(|&k| {
        index.records()[k].type_code == 76
            && index.record_bytes(k).unwrap().get(0x50..0x54) == Some(b"TVLD")
    });
    let settings_id = settings
        .next()
        .ok_or("missing design layer viewport settings")?;
    let b = index.record_bytes(settings_id).unwrap();
    if settings.next().is_some() || b.len() < 0x72 || b.get(0x5e..0x62) != Some(b"pvld") {
        return Err("unsupported design layer viewport settings");
    }
    for &group in tree.aux(id) {
        if index.records()[group].type_code == 11
            && !tree.children(group).is_empty()
            && tree.aux(group).iter().any(|&j| {
                index.records()[j].type_code == 76
                    && index.record_bytes(j).unwrap().get(0x50..) == Some(b"porc")
            })
        {
            return Err("unsupported design layer viewport crop");
        }
    }
    let (layers, classes) = read_overrides(
        &b[0x72..],
        usize::from(word(b, 0x5a)),
        usize::from(word(b, 0x5c)),
        resources,
    )?;
    if layers
        .iter()
        .any(|l| l.flags != 1 || matches!(l.visibility, Visibility::Other(_)))
        || classes
            .iter()
            .any(|c| c.flags != 1 || matches!(c.visibility, Visibility::Other(_)))
    {
        return Err("unsupported design layer visibility flags");
    }
    Ok(DesignViewport {
        id,
        settings_id,
        link_ids,
        layers,
        classes,
    })
}
