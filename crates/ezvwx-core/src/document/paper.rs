//! The layers of a viewport are separate traversals of the same indexed model.
//! Re-evaluate visibility at every level, including class-hidden ancestors.
//! Drawing budgets and the local geometry cache are shared by all traversals.

use super::*;
use crate::sheets::Viewport;

impl Walker<'_> {
    pub(super) fn layer_contents(
        &mut self,
        layer_id: usize,
        visibility: Visibility,
    ) -> Result<LayerContents, Error> {
        let mut out = LayerContents::default();
        self.path.push(layer_id);
        let state = State {
            gray: visibility == Visibility::Gray,
            ..State::default()
        };
        for &id in self.tree.children(layer_id) {
            self.direct_links.clear();
            let before = out.entities.len();
            if self.visit(id, state, &mut out)? {
                out.objects.push(LayerObject {
                    id,
                    type_code: self.kind(id),
                    class_id: self.class_id(id),
                    entity_count: out.entities.len() - before,
                });
            }
        }
        self.path.pop();
        Ok(out)
    }

    pub(super) fn model_view(
        &mut self,
        vp: &Viewport,
    ) -> Result<BTreeMap<usize, LayerContents>, Error> {
        let mut contents = BTreeMap::new();
        self.use_embedded_classes = vp.use_embedded_classes;
        self.overrides
            .extend(vp.classes.iter().map(|c| (c.class_id, c.visibility)));
        for entry in &vp.layers {
            if let (Some(layer), Visibility::Visible | Visibility::Gray) =
                (entry.layer_id, entry.visibility)
            {
                contents.insert(layer, self.layer_contents(layer, entry.visibility)?);
            }
        }
        self.overrides.clear();
        self.use_embedded_classes = None;
        Ok(contents)
    }

    pub(super) fn paper_view(
        &mut self,
        id: usize,
        state: State,
        out: &mut LayerContents,
    ) -> Result<(), Error> {
        let vp = self.views[&id];
        let pos = out.containers.len();
        let start = out.entities.len();
        out.containers.push(Container {
            source: self.source(state),
            name: vp.name.clone(),
            definition_id: None,
            duplicate_of: None,
            child_ids: vp.group_ids.clone(),
            excluded_ids: vp.crop_ids.clone(),
            record_ids: self.record_ids(id),
            wall: None,
            entity_count: 0,
        });
        // If the viewport is not a plan projection, only use its explicitly
        // saved cache. A missing cache never authorizes a plan fallback.
        if vp.model_to_sheet.is_none() {
            let placement = State {
                world: vp.cache_to_sheet,
                block: vp.cache_to_sheet,
                ..state
            };
            for (&child, &group) in vp.cache_ids.iter().zip(&vp.cache_parent_ids) {
                self.path.push(group);
                self.visit(child, placement, out)?;
                self.path.pop();
            }
            if out.entities.len() == start {
                self.issue(
                    out,
                    "unavailable_view",
                    "skipped",
                    "no supported cached geometry for this projection",
                );
            }
        }
        if !vp.crop_ids.is_empty() && vp.crop_bounds.is_none() {
            self.issue(
                out,
                "unsupported_crop",
                "preserved",
                "non-rectangular or unresolved viewport crop",
            );
        }
        if let Some(group) = vp.annotation_group_id {
            self.overrides
                .extend(vp.classes.iter().map(|c| (c.class_id, c.visibility)));
            self.path.push(group);
            let placement = State {
                world: vp.annotation_to_sheet,
                block: vp.annotation_to_sheet,
                ..state
            };
            for &child in &vp.annotation_ids {
                self.visit(child, placement, out)?;
            }
            self.path.pop();
            self.overrides.clear();
        }
        out.containers[pos].entity_count = out.entities.len() - start;
        Ok(())
    }
}

// A layer link uses the host layer for drawing and visibility. Insert the
// referenced layer ID into the path so its objects cannot alias originals or
// occurrences reached by another link. The type 86 has already placed them.
impl<'a> Walker<'a> {
    fn link_view(
        &self,
        id: usize,
    ) -> Result<(usize, Option<&'a crate::sheets::DesignViewport>), &'static str> {
        let link = self.links.targets[&id]?;
        let parent = self.path[self.path.len() - 2];
        let view = match self.links.viewports.get(&parent) {
            Some(Ok(view))
                if link.flags == 0xc0
                    && self.plugin_name(parent) == Some("NNA_DesignLayerViewport") =>
            {
                Some(view)
            }
            Some(Err(reason)) => return Err(reason),
            None if link.flags == 0 && self.kind(parent) == 31 => None,
            _ => return Err("unsupported layer link flags or owner"),
        };
        Ok((link.layer_id, view))
    }

    pub(super) fn layer_link(
        &mut self,
        id: usize,
        mut state: State,
        out: &mut LayerContents,
    ) -> Result<(), Error> {
        let (target, view) = match self.link_view(id) {
            Ok(value) => value,
            Err(message) => {
                self.issue(out, "unresolved_layer_link", "skipped", message);
                return Ok(());
            }
        };
        if self.path.contains(&target) {
            self.issue(
                out,
                "layer_link_cycle",
                "skipped",
                "cyclic design layer link",
            );
            return Ok(());
        }
        let children = self.tree.children(target);
        // Bound list copies and override resolution even if all children
        // turn out to be hidden or unsupported.
        self.units = self
            .units
            .saturating_add(children.len() + view.map_or(0, |v| v.layers.len() + v.classes.len()));
        if self.units > MAX_GEOMETRY_UNITS {
            return Err(Error::stream(
                self.index.records()[id].offset,
                "expanded layer link budget exceeded",
            ));
        }
        let mut restore = Vec::new();
        if let Some(v) = view {
            match v
                .layers
                .iter()
                .find(|l| l.layer_id == Some(target))
                .map(|l| l.visibility)
            {
                Some(Visibility::Visible) => {}
                Some(Visibility::Gray) => state.gray = true,
                Some(Visibility::Hidden) => {
                    out.hidden_count += 1;
                    return Ok(());
                }
                _ => {
                    self.issue(
                        out,
                        "unresolved_layer_link",
                        "skipped",
                        "linked layer missing from viewport visibility list",
                    );
                    return Ok(());
                }
            }
            // Where the sheet preference is unavailable, retain either
            // enclosing or local suppression. A known conflict still merits
            // a diagnostic because the saved switch is inferred.
            let mut conflict = false;
            for entry in &v.classes {
                let key = entry.class_id;
                let prior = self.overrides.get(&key).copied();
                conflict |= prior.is_some_and(|old| old != entry.visibility);
                let merged = match (self.use_embedded_classes, prior, entry.visibility) {
                    (Some(true), _, value) => value,
                    (Some(false), Some(outer), _) => outer,
                    (_, Some(Visibility::Hidden), _) | (_, _, Visibility::Hidden) => {
                        Visibility::Hidden
                    }
                    (_, Some(Visibility::Gray), _) => Visibility::Gray,
                    (_, _, value) => value,
                };
                self.overrides.insert(key, merged);
                restore.push((key, prior));
            }
            if conflict {
                let reason = match self.use_embedded_classes {
                    Some(true) => "applied inferred embedded viewport class precedence",
                    Some(false) => "applied inferred sheet viewport class precedence",
                    None => "combined conflicting nested class settings using hidden, then gray, then visible",
                };
                self.issue(out, "layer_link_visibility", "preserved", reason);
            }
        }
        let pos = out.containers.len();
        let before = out.entities.len();
        out.containers.push(Container {
            source: self.source(state),
            name: None,
            definition_id: None,
            duplicate_of: None,
            record_ids: self.record_ids(id),
            child_ids: children.to_vec(),
            excluded_ids: Vec::new(),
            wall: None,
            entity_count: 0,
        });
        self.path.push(target);
        for &child in children {
            self.visit(child, state, out)?;
        }
        self.path.pop();
        for (key, prior) in restore {
            if let Some(value) = prior {
                self.overrides.insert(key, value);
            } else {
                self.overrides.remove(&key);
            }
        }
        let count = out.entities.len() - before;
        if view.is_some() && count > 0 {
            if self.path.len() == 3 {
                self.direct_links.insert(target, (pos, before));
            } else if let Some(&(index, start)) = self.direct_links.get(&target) {
                let first = &out.containers[index];
                let depth = first.source.path.len();
                // A layer can be linked directly and through a nested placement.
                // Suppress only a full match against a direct link in this host.
                // Never collapse siblings, reflections or distinct object IDs.
                if count == first.entity_count
                    && first.source.transform == state.world
                    && first.source.gray == state.gray
                    && out.entities[start..start + count]
                        .iter()
                        .zip(&out.entities[before..])
                        .all(|(a, b)| {
                            let (a, b) = (&a.source, &b.source);
                            a.path[depth..] == b.path[self.path.len()..]
                                && a.gray == b.gray
                                && a.transform == b.transform
                                && a.block_transform == b.block_transform
                        })
                {
                    let original = first.source.id;
                    out.entities.truncate(before);
                    out.containers.truncate(pos + 1);
                    out.containers[pos].duplicate_of = Some(original);
                    self.issue(out,"repeated_layer_link","preserved","identical linked geometry already emitted by a direct link in this viewport");
                    return Ok(());
                }
            }
        }
        out.containers[pos].entity_count = count;
        if count == 0 {
            self.issue(
                out,
                "empty_layer_link",
                "skipped",
                "linked layer has no supported visible plan graphics",
            );
        }
        Ok(())
    }
}
