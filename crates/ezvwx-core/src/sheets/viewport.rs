use super::{
    key, real, word, BTreeSet, ClassEntry, Decode, IndexedFile, LayerEntry, Offsets, Ownership,
    Resources, SheetIssue, Transform, Viewport, Visibility,
};
use crate::shapes::{decode_shape, Shape};

fn reals<const N: usize>(b: &[u8], offset: usize) -> Decode<[f64; N]> {
    let mut values = [0.; N];
    for (i, value) in values.iter_mut().enumerate() {
        *value = real(b, offset + 8 * i)?;
    }
    Ok(values)
}

fn bounds(b: &[u8]) -> Decode<[f64; 4]> {
    let [top, left, bottom, right] = reals(b, 0x68)?;
    if [right - left, top - bottom]
        .iter()
        .all(|v| v.is_finite() && *v > 0.)
    {
        Ok([left, bottom, right, top])
    } else {
        Err("invalid viewport bounds")
    }
}

fn title(b: &[u8], offsets: Offsets) -> Decode<Option<String>> {
    // The 2026+ layout moved fields next to the title. There is no control
    // with a non-empty title in that layout yet.
    if offsets.view != 0x238 {
        return Ok(None);
    }
    let mut units = Vec::new();
    for p in (0x130..0x230).step_by(2) {
        let unit = word(b, p);
        if unit == 0 {
            return if units.is_empty() {
                Ok(None)
            } else {
                String::from_utf16(&units)
                    .map(Some)
                    .map_err(|_| "invalid viewport title")
            };
        }
        units.push(unit);
    }
    Err("unterminated viewport title")
}

fn overrides(
    b: &[u8],
    p: usize,
    resources: &Resources<'_>,
) -> Decode<(Vec<LayerEntry>, Vec<ClassEntry>)> {
    let header = b.get(p..p + 6).ok_or("truncated viewport list header")?;
    let (n, m) = (usize::from(word(header, 2)), usize::from(word(header, 4)));
    let data = &b[p + 6..];
    if word(header, 0) != 0 {
        return Err("invalid viewport list header");
    }
    read_overrides(data, n, m, resources)
}

pub(super) fn read_overrides(
    data: &[u8],
    n: usize,
    m: usize,
    resources: &Resources<'_>,
) -> Decode<(Vec<LayerEntry>, Vec<ClassEntry>)> {
    if data.len() != 8 * (n + m) {
        return Err("invalid viewport layer or class list length");
    }
    let mut layers = Vec::with_capacity(n);
    let mut classes = Vec::with_capacity(m);
    let mut seen = BTreeSet::new();
    for (i, entry) in data.chunks_exact(8).enumerate() {
        let id = key(entry, 0);
        let visibility = Visibility::from(word(entry, 4) as i16);
        let flags = word(entry, 6);
        if !seen.insert((i < n, id)) {
            return Err("duplicate viewport visibility override");
        }
        if i < n {
            layers.push(LayerEntry {
                key: id,
                layer_id: resources.layers.get(&id).copied().flatten(),
                visibility,
                flags,
            });
        } else {
            classes.push(ClassEntry {
                class_id: id,
                visibility,
                flags,
            });
        }
    }
    Ok((layers, classes))
}

impl Viewport {
    fn place_model(&mut self) -> Decode<()> {
        // A front view can still carry projection=6. It must not be populated
        // with Top/Plan geometry. Only model geometry gets the plan rotation.
        let identity = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
        if self.projection != 6
            || self.render_mode != 0
            || self
                .view_matrix
                .iter()
                .zip(identity)
                .any(|(x, y)| (x - y).abs() > 1e-10)
            || self.view_translation.iter().any(|v| v.abs() > 1e-10)
        {
            return Ok(());
        }
        let [a, b, u, c, d, v, x, y, w] = self.plan_matrix;
        let rotation = Transform([a, b, c, d, x, y]).checked()?;
        if u.abs() > 1e-10
            || v.abs() > 1e-10
            || (w - 1.).abs() > 1e-10
            || !rotation.similarity()
            || (rotation.determinant() - 1.).abs() > 1e-10
        {
            return Err("unsupported viewport plan rotation");
        }
        let transform = self.cache_to_sheet.compose(rotation)?;
        let [a, b, c, d, tx, ty] = transform.0;
        let det = transform.determinant();
        let x = self.center[0] - tx;
        let y = self.center[1] - ty;
        let point = [(d * x - c * y) / det, (a * y - b * x) / det];
        if !point.iter().all(|v| v.is_finite()) {
            return Err("non-finite viewport model center");
        }
        self.model_to_sheet = Some(transform);
        self.model_center = Some(point);
        Ok(())
    }
}

// The first two ndpv directory entries must have IDs 1 and 3. Check
// the field layout and option combination before interpreting the flag.
fn embedded_classes(index: &IndexedFile<'_>, tree: &Ownership, id: usize) -> Option<bool> {
    let mut settings = tree
        .aux(id)
        .iter()
        .copied()
        .filter(|&i| index.records()[i].type_code == 76)
        .filter_map(|i| index.record_bytes(i))
        .filter(|b| b.get(0x56..0x5a) == Some(b"ndpv"));
    let b = settings.next()?;
    if settings.next().is_some()
        || b.len() < 0x90
        || b.get(0x50..0x54) != Some(b"TDMD")
        || word(b, 0x54) != 5
        || word(b, 0x5a) != 6
        || key(b, 0x5c) as usize != b.len() - 0x66
        || word(b, 0x60) != 1
        || key(b, 0x62) != 0x2a
        || word(b, 0x66) != 3
        || key(b, 0x68) != 0x30
        || word(b, 0x84) != 2
        || key(b, 0x86) != 0x10883159
        || word(b, 0x8a) != 2
    {
        return None;
    }
    match key(b, 0x8c) {
        0x1c88315d => Some(true),
        0x1888315d => Some(false),
        _ => None,
    }
}

pub(super) fn read(
    index: &IndexedFile<'_>,
    tree: &Ownership,
    id: usize,
    offsets: Offsets,
    resources: &mut Resources<'_>,
    issues: &mut Vec<SheetIssue>,
) -> Decode<Viewport> {
    let b = index.record_bytes(id).unwrap();
    // The override list is last. Verify its extent before reading fixed fields.
    let (layers, classes) = overrides(b, offsets.overrides, resources)?;
    let scale = real(b, offsets.scale)?;
    if scale <= 0. {
        return Err("non-positive viewport scale");
    }
    let bounds = bounds(b)?;
    let [left, bottom, right, top] = bounds;
    let center = [left * 0.5 + right * 0.5, bottom * 0.5 + top * 0.5];
    let shift = reals(b, 0xd4)?;
    let s = 1. / scale;
    let annotation_to_sheet = Transform([s, 0., 0., s, 0., 0.]).checked()?;
    let cache_to_sheet = Transform([s, 0., 0., s, shift[0] * s, shift[1] * s]).checked()?;
    let name = if let Some(name) = resources.tables.names.get(&key(b, 0x1a)) {
        resources.remaining_name_bytes = resources
            .remaining_name_bytes
            .checked_sub(name.len())
            .ok_or("excessive viewport name references")?;
        Some(name.clone())
    } else {
        None
    };
    let mut vp = Viewport {
        id,
        name,
        title: title(b, offsets).unwrap_or_else(|message| {
            issues.push(SheetIssue { id, message });
            None
        }),
        class_id: key(b, 0x20),
        scale,
        bounds,
        center,
        model_center: None,
        shift,
        plan_matrix: reals(b, 0x8c)?,
        view_matrix: reals(b, offsets.view)?,
        view_translation: reals(b, offsets.view + 72)?,
        projection: word(b, offsets.view + 96),
        render_mode: word(b, offsets.view + 98),
        use_embedded_classes: embedded_classes(index, tree, id),
        model_to_sheet: None,
        annotation_to_sheet,
        cache_to_sheet,
        layers,
        classes,
        group_ids: vec![],
        annotation_group_id: None,
        crop_group_id: None,
        cache_group_id: None,
        annotation_ids: vec![],
        crop_ids: vec![],
        crop_bounds: None,
        cache_ids: vec![],
        cache_parent_ids: vec![],
    };
    if vp
        .layers
        .iter()
        .any(|l| l.layer_id.is_none() || matches!(l.visibility, Visibility::Other(_)))
    {
        issues.push(SheetIssue {
            id,
            message: "unresolved viewport layer visibility",
        });
    }
    if vp.classes.iter().any(|c| {
        !resources.classes.contains(&c.class_id) || matches!(c.visibility, Visibility::Other(_))
    }) {
        issues.push(SheetIssue {
            id,
            message: "unresolved viewport class visibility",
        });
    }
    if let Err(message) = vp.place_model() {
        issues.push(SheetIssue { id, message });
    }
    groups(index, tree, &mut vp, issues)?;
    Ok(vp)
}

#[derive(Clone, Copy)]
enum Role {
    Annotation,
    Crop,
    Cache,
    Marker,
}

fn role(index: &IndexedFile<'_>, tree: &Ownership, group: usize) -> Decode<Option<Role>> {
    let mut role = None;
    for &id in tree.aux(group) {
        if index.records()[id].type_code != 76 {
            continue;
        }
        let r = match index.record_bytes(id).unwrap().get(0x50..0x54) {
            Some(b"onna") => Role::Annotation,
            Some(b"porc") => Role::Crop,
            Some(b"hcac" | b"hcsc" | b"ncsp" | b"hccb") => Role::Cache,
            Some(b"ntcs" | b"vlei" | b"lted") => Role::Marker,
            _ => continue,
        };
        if role.replace(r).is_some() {
            return Err("conflicting viewport group tags");
        }
    }
    Ok(role)
}

fn groups(
    index: &IndexedFile<'_>,
    tree: &Ownership,
    vp: &mut Viewport,
    issues: &mut Vec<SheetIssue>,
) -> Decode<()> {
    let kind = |id: usize| index.records()[id].type_code;
    let mut cache_groups = 0;
    for &group in tree.aux(vp.id).iter().filter(|&&j| kind(j) == 11) {
        vp.group_ids.push(group);
        // mnna / mtcs are group metadata. They can be after the aux split.
        let children = tree
            .children(group)
            .iter()
            .copied()
            .filter(|&j| kind(j) != 76);
        match role(index, tree, group)? {
            Some(Role::Annotation) => {
                if vp.annotation_group_id.replace(group).is_some() {
                    return Err("multiple viewport annotation groups");
                }
                vp.annotation_ids.extend(children);
            }
            Some(Role::Crop) => {
                if vp.crop_group_id.replace(group).is_some() {
                    return Err("multiple viewport crop groups");
                }
                vp.crop_ids.extend(children);
            }
            Some(Role::Cache) => {
                cache_groups += 1;
                vp.cache_group_id = (cache_groups == 1).then_some(group);
                for child in children {
                    vp.cache_ids.push(child);
                    vp.cache_parent_ids.push(group);
                }
            }
            Some(Role::Marker) => {}
            None => issues.push(SheetIssue {
                id: group,
                message: "unrecognized viewport auxiliary group",
            }),
        }
    }
    if let [crop] = vp.crop_ids.as_slice() {
        if kind(*crop) == 3 {
            vp.crop_bounds = rectangle(index.record_bytes(*crop).unwrap(), vp.scale);
        }
    }
    if !vp.crop_ids.is_empty() && vp.crop_bounds.is_none() {
        issues.push(SheetIssue {
            id: vp.id,
            message: "unsupported viewport crop geometry",
        });
    }
    Ok(())
}

fn rectangle(b: &[u8], scale: f64) -> Option<[f64; 4]> {
    // A rotated rectangle's bounding box cannot be used for rectangular clipping.
    let Shape::Path {
        vertices,
        closed: true,
        approximation: None,
        ..
    } = decode_shape(3, b).ok()?
    else {
        return None;
    };
    if vertices.len() != 4 {
        return None;
    }
    for i in 0..4 {
        let [x, y] = vertices[i].point;
        let [xx, yy] = vertices[(i + 1) % 4].point;
        if (x - xx).abs() > 1e-8 && (y - yy).abs() > 1e-8 {
            return None;
        }
    }
    // Use the actual edges of the crop, not the group's cached extent.
    let [x, y] = vertices[0].point;
    let [xx, yy] = vertices[2].point;
    let clip = [x.min(xx), y.min(yy), x.max(xx), y.max(yy)].map(|x| x / scale);
    (clip[2] > clip[0] && clip[3] > clip[1] && clip.iter().all(|v| v.is_finite())).then_some(clip)
}
