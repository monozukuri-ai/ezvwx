//! VWX object graph. Traversal follows placements, never library order.
mod paper;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;

use sha2::{Digest, Sha256};

use crate::attributes::{Attributes, StyleBook};
use crate::building::{word, Attachments, Wall};
use crate::ownership::Ownership;
use crate::placement::Transform;
use crate::tables::{self, Tables};
use crate::text::decode_fonts;
use crate::{read_input, Error, Geometry, IndexedFile, LayerKind, Layout, Visibility};

// References can repeat a definition exponentially, even in a short file.
// Stop before materialising unbounded occurrence paths or copied coordinates.
pub(crate) const MAX_DEPTH: usize = 64;
const MAX_VISITS: usize = 1_000_000;
const MAX_GEOMETRY_UNITS: usize = 8_000_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// The same definition object can occur in many instance paths.
    pub id: usize,
    pub offset: usize,
    pub type_code: u8,
    pub layer_id: usize,
    pub class_id: u32,
    /// Design layer, enclosing records (including definition IDs), self.
    pub path: Vec<usize>,
    pub gray: bool,
    pub attributes: Option<Attributes>,
    /// Local to model and local to the nearest representable block respectively.
    pub transform: Transform,
    pub block_transform: Transform,
    pub block_depth: usize,
}

impl Source {
    /// Express model coordinates relative to an alternate document origin.
    /// Only placements in model space receive a translation. Geometry in
    /// a nested definition stays relative to its enclosing placement.
    pub fn relative_to(&self, origin: [f64; 2]) -> Result<Self, &'static str> {
        self.in_frame(Transform([1., 0., 0., 1., -origin[0], -origin[1]]))
    }

    /// Change the outer frame once, leaving local block coordinates intact.
    pub fn in_frame(&self, frame: Transform) -> Result<Self, &'static str> {
        let mut result = self.clone();
        if frame != Transform::IDENTITY {
            result.transform = frame.compose(self.transform)?;
            if self.block_depth == 0 {
                result.block_transform = frame.compose(self.block_transform)?;
            }
        }
        Ok(result)
    }
}

#[derive(Debug)]
pub struct Entity {
    pub source: Source,
    /// Local geometry can be shared by different placements.
    pub geometry: Arc<Geometry>,
    pub markers: Option<crate::dimensions::Markers>,
}

impl Entity {
    pub fn world_geometry(&self) -> Result<Geometry, &'static str> {
        self.geometry.transformed(self.source.transform)
    }
}

#[derive(Debug)]
pub struct Container {
    pub source: Source,
    pub name: Option<String>,
    pub definition_id: Option<usize>,
    /// Direct layer link that already emitted this nested occurrence.
    pub duplicate_of: Option<usize>,
    pub record_ids: Vec<usize>,
    pub child_ids: Vec<usize>,
    /// Direct children recognized as input geometry, networks or plane copies.
    pub excluded_ids: Vec<usize>,
    pub wall: Option<Wall>,
    pub entity_count: usize,
}

#[derive(Debug)]
pub struct SymbolDefinition {
    pub id: usize,
    pub key: u32,
    pub name: Option<String>,
    pub child_ids: Vec<usize>,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: &'static str,
    pub action: &'static str,
    pub layer_id: usize,
    pub class_id: u32,
    pub type_code: u8,
    pub first_id: usize,
    pub offset: usize,
    pub count: usize,
    pub path: Vec<usize>,
}

#[derive(Debug)]
pub struct LayerObject {
    pub id: usize,
    pub type_code: u8,
    pub class_id: u32,
    pub entity_count: usize,
}

#[derive(Default, Debug)]
pub struct LayerContents {
    pub objects: Vec<LayerObject>,
    pub entities: Vec<Entity>,
    pub containers: Vec<Container>,
    pub hidden_count: usize,
    pub non_plan_count: usize,
    diagnostics: BTreeMap<(u32, u8, &'static str, bool), Diagnostic>,
}

impl LayerContents {
    pub fn diagnostics(&self) -> impl Iterator<Item = &Diagnostic> {
        self.diagnostics.values()
    }

    pub(crate) fn report(&mut self, issue: Diagnostic) {
        let direct = issue.path.len() == 2;
        self.diagnostics
            .entry((issue.class_id, issue.type_code, issue.message, direct))
            .and_modify(|d| d.count += 1)
            .or_insert(issue);
    }
}

#[derive(Debug)]
pub struct Document {
    pub version_text: String,
    pub layout: Layout,
    pub sha256: String,
    pub tables: Tables,
    pub fonts: Vec<String>,
    pub styles: StyleBook,
    pub attachments: Attachments,
    pub symbol_definitions: BTreeMap<usize, SymbolDefinition>,
    pub contents: BTreeMap<usize, LayerContents>,
    /// The sheet layer, scale, clipping and visibility settings.
    pub sheets: Vec<crate::sheets::Sheet>,
    pub links: crate::sheets::Links,
    pub dimensions: BTreeMap<usize, crate::annotations::DimensionRecord>,
    /// Sheet objects and annotation caches, in paper mm. No model copies.
    pub paper_contents: BTreeMap<usize, LayerContents>,
    /// Visible Top/Plan graphics in model coordinates, per viewport and layer.
    pub view_contents: BTreeMap<usize, BTreeMap<usize, LayerContents>>,
}

impl Document {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::parse(&read_input(path)?)
    }

    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        let index = IndexedFile::parse(data)?;
        if matches!(
            index.inspection().profile,
            crate::Profile::Raw64 | crate::Profile::Raw32
        ) {
            return crate::legacy::parse(&index, data);
        }
        let layout = Layout::identify(&index, data)?;
        let tables = tables::read(&index, data, layout)?;
        let tree = Ownership::read(
            &index,
            layout,
            u32::from_be_bytes(data[8..12].try_into().unwrap()) as usize,
        )?;
        Self::from_parts(&index, data, layout, tables, tree)
    }

    pub(crate) fn from_parts(
        index: &IndexedFile<'_>,
        data: &[u8],
        layout: Layout,
        tables: Tables,
        tree: Ownership,
    ) -> Result<Self, Error> {
        let info = index.inspection();
        let mut fonts = None;
        let mut definitions = HashMap::new();
        let mut worksheets = crate::worksheets::Catalog::default();
        let mut symbol_definitions = BTreeMap::new();
        for (id, r) in index.records().iter().enumerate() {
            match r.type_code {
                18 => worksheets.register(id, index.record_bytes(id).unwrap()),
                74 => {
                    if fonts.is_some() {
                        return Err(Error::stream(r.offset, "multiple document font lists"));
                    }
                    fonts = Some(
                        decode_fonts(index.record_bytes(id).unwrap())
                            .map_err(|e| Error::stream(r.offset, e))?,
                    );
                }
                16 => {
                    let key = word(index.record_bytes(id).unwrap(), 0x1a).unwrap();
                    // A reference to an ambiguous key must never select a definition by order.
                    definitions
                        .entry(key)
                        .and_modify(|slot| *slot = None)
                        .or_insert(Some(id));
                    symbol_definitions.insert(
                        id,
                        SymbolDefinition {
                            id,
                            key,
                            name: tables.names.get(&key).cloned(),
                            child_ids: tree.children(id).to_vec(),
                        },
                    );
                }
                _ => {}
            }
        }
        let fonts = fonts.unwrap_or_default();
        let styles = StyleBook::read(index);
        let attachments = Attachments::read(index, &tables, &tree);
        let sheets = crate::sheets::read(index, &tree, &tables);
        let dimensions = crate::annotations::catalog(index, &tree, &sheets, &tables, &attachments);
        let links = crate::sheets::Links::read(index, &tree, &tables);
        let mut walker = Walker {
            links: &links,
            layout,
            worksheets,
            dimensions: &dimensions,
            views: sheets
                .iter()
                .flat_map(|s| &s.viewports)
                .map(|v| (v.id, v))
                .collect(),
            overrides: HashMap::new(),
            use_embedded_classes: None,
            direct_links: HashMap::new(),
            index,
            tree: &tree,
            tables: &tables,
            fonts: &fonts,
            styles: &styles,
            attachments: &attachments,
            definitions,
            classes: tables.classes.iter().map(|c| (c.id, c)).collect(),
            cache: HashMap::new(),
            replicas: Default::default(),
            visits: 0,
            units: 0,
            path: Vec::new(),
        };
        let mut contents = BTreeMap::new();
        for layer in tables.layers.iter().filter(|l| l.kind == LayerKind::Design) {
            contents.insert(layer.id, walker.layer_contents(layer.id, layer.visibility)?);
        }
        let mut paper_contents = BTreeMap::new();
        let mut view_contents = BTreeMap::new();
        for sheet in &sheets {
            let paper = walker.layer_contents(sheet.id, Visibility::Visible)?;
            for vp in &sheet.viewports {
                if vp.model_to_sheet.is_some()
                    && paper.containers.iter().any(|c| c.source.id == vp.id)
                {
                    view_contents.insert(vp.id, walker.model_view(vp)?);
                }
            }
            paper_contents.insert(sheet.id, paper);
        }
        Ok(Self {
            sheets,
            links,
            dimensions,
            paper_contents,
            view_contents,
            version_text: info.version_text.clone(),
            layout,
            sha256: format!("{:x}", Sha256::digest(data)),
            tables,
            fonts,
            styles,
            attachments,
            symbol_definitions,
            contents,
        })
    }
}

#[derive(Clone, Copy)]
struct State {
    world: Transform,
    block: Transform,
    block_depth: usize,
    gray: bool,
    in_space: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            world: Transform::IDENTITY,
            block: Transform::IDENTITY,
            block_depth: 0,
            gray: false,
            in_space: false,
        }
    }
}

struct Walker<'a> {
    layout: Layout,
    index: &'a IndexedFile<'a>,
    tree: &'a Ownership,
    tables: &'a Tables,
    classes: HashMap<u32, &'a crate::Class>,
    overrides: HashMap<u32, Visibility>,
    use_embedded_classes: Option<bool>,
    direct_links: HashMap<usize, (usize, usize)>,
    views: HashMap<usize, &'a crate::sheets::Viewport>,
    links: &'a crate::sheets::Links,
    dimensions: &'a BTreeMap<usize, crate::annotations::DimensionRecord>,
    definitions: HashMap<u32, Option<usize>>,
    worksheets: crate::worksheets::Catalog,
    fonts: &'a [String],
    styles: &'a StyleBook,
    attachments: &'a Attachments,
    cache: HashMap<usize, Result<Arc<Geometry>, &'static str>>,
    replicas: std::collections::HashSet<usize>,
    visits: usize,
    units: usize,
    path: Vec<usize>,
}

impl<'a> Walker<'a> {
    fn bytes(&self, id: usize) -> &'a [u8] {
        self.index.record_bytes(id).unwrap()
    }
    fn kind(&self, id: usize) -> u8 {
        self.index.records()[id].type_code
    }
    fn class_id(&self, id: usize) -> u32 {
        word(self.bytes(id), 0x20).unwrap()
    }

    fn issue(
        &self,
        out: &mut LayerContents,
        code: &'static str,
        action: &'static str,
        message: &'static str,
    ) {
        let id = *self.path.last().unwrap();
        out.report(Diagnostic {
            code,
            message,
            action,
            layer_id: self.path[0],
            class_id: self.class_id(id),
            type_code: self.kind(id),
            first_id: id,
            offset: self.index.records()[id].offset,
            count: 1,
            path: self.path.clone(),
        });
    }

    fn source(&self, state: State) -> Source {
        let id = *self.path.last().unwrap();
        let class_id = self.class_id(id);
        Source {
            id,
            offset: self.index.records()[id].offset,
            type_code: self.kind(id),
            layer_id: self.path[0],
            class_id,
            path: self.path.clone(),
            gray: state.gray,
            transform: state.world,
            block_transform: state.block,
            block_depth: state.block_depth,
            attributes: self.styles.decode(self.bytes(id), class_id),
        }
    }

    fn visit(&mut self, id: usize, state: State, out: &mut LayerContents) -> Result<bool, Error> {
        self.visits += 1;
        if self.visits > MAX_VISITS {
            return Err(Error::stream(
                self.index.records()[id].offset,
                "object expansion limit exceeded",
            ));
        }
        self.path.push(id);
        let result = self.visit_here(id, state, out);
        self.path.pop();
        result
    }

    fn visit_here(
        &mut self,
        id: usize,
        mut state: State,
        out: &mut LayerContents,
    ) -> Result<bool, Error> {
        let kind = self.kind(id);
        // Exclude construction points and 3D operands inside plan caches. In
        // particular never descend into extrusion profiles or boolean solids.
        if self.path.len() > 2
            && matches!(
                kind,
                9 | 17 | 24 | 25 | 34 | 38 | 40 | 81 | 84 | 111 | 113 | 114
            )
        {
            out.non_plan_count += 1;
            return Ok(false);
        }
        if self.path.len() > MAX_DEPTH {
            self.issue(
                out,
                "depth_limit",
                "skipped",
                "container depth limit exceeded",
            );
            return Ok(true);
        }
        let Some(class) = self.classes.get(&self.class_id(id)) else {
            self.issue(
                out,
                "unresolved_class",
                "skipped",
                "class visibility could not be resolved",
            );
            return Ok(true);
        };
        match self
            .overrides
            .get(&class.id)
            .copied()
            .unwrap_or(class.visibility)
        {
            Visibility::Hidden => {
                out.hidden_count += 1;
                return Ok(false);
            }
            Visibility::Other(_) => {
                self.issue(
                    out,
                    "unresolved_class",
                    "skipped",
                    "class visibility could not be resolved",
                );
                return Ok(true);
            }
            Visibility::Gray => state.gray = true,
            Visibility::Visible => {}
        }
        if class.name.is_none() {
            self.issue(
                out,
                "unresolved_class_name",
                "preserved",
                "class name is missing",
            );
        }
        if kind == 122 && self.path.len() == 2 && self.views.contains_key(&id) {
            self.paper_view(id, state, out)?;
        } else if kind == 29 {
            self.layer_link(id, state, out)?;
        } else if matches!(kind, 11 | 15 | 63 | 68 | 71 | 83 | 86) {
            self.container(id, state, out)?;
        } else if matches!(kind, 2..=6 | 10 | 13 | 14 | 21 | 56) {
            self.primitive(id, state, out)?;
        } else {
            self.issue(
                out,
                "unsupported_object",
                "skipped",
                "unsupported plan object",
            );
        }
        Ok(true)
    }

    fn primitive(&mut self, id: usize, state: State, out: &mut LayerContents) -> Result<(), Error> {
        let kind = self.kind(id);
        let b = self.bytes(id);
        let geom = self
            .cache
            .entry(id)
            .or_insert_with(|| {
                if kind == 14 {
                    crate::raster::decode_record(self.index, self.tree, id)
                        .map(Geometry::Image)
                        .map(Arc::new)
                } else if kind == 56 {
                    self.worksheets
                        .decode(self.index, self.tree, self.tables, b)
                        .map(Geometry::Worksheet)
                        .map(Arc::new)
                } else if kind == 10 && self.layout == Layout::Native2021 {
                    crate::text::decode_2021(b)
                        .map(Geometry::Text)
                        .map(Arc::new)
                } else {
                    Geometry::decode(kind, b).map(Arc::new)
                }
            })
            .clone();
        let geometry = match geom {
            Ok(g) => g,
            Err(reason) => {
                self.issue(out, "unsupported_geometry", "skipped", reason);
                return Ok(());
            }
        };
        let cost = |t| geometry.placement_units(t);
        let units = if state.world == state.block {
            cost(state.world)
        } else {
            cost(state.world).and_then(|w| cost(state.block).map(|b| w.max(b)))
        };
        let units = match units {
            Ok(units) => units,
            Err(message) => {
                self.issue(out, "invalid_placement", "skipped", message);
                return Ok(());
            }
        };
        self.units = self.units.saturating_add(units);
        if self.units > MAX_GEOMETRY_UNITS {
            return Err(Error::stream(
                self.index.records()[id].offset,
                "expanded geometry budget exceeded",
            ));
        }
        if let Geometry::Text(text) = geometry.as_ref() {
            if text.styles.iter().any(|s| {
                self.fonts
                    .get(usize::from(s.font_index))
                    .is_none_or(|name| name.is_empty())
            }) {
                self.issue(
                    out,
                    "unresolved_font",
                    "preserved",
                    "text has an unresolved font reference",
                );
            }
        }
        let source = self.source(state);
        if source.attributes.is_some_and(|a| a.unresolved != 0) {
            self.issue(
                out,
                "unresolved_attributes",
                "preserved",
                "drawing attribute inheritance is incomplete",
            );
        }
        if let Some(note) = geometry.approximation(state.world) {
            self.issue(out, "approximation", "approximated", note);
        }
        let markers = match crate::annotations::markers(self.index, self.tree, id) {
            Ok(value) => {
                if let Some(reason) = value.as_ref().and_then(|m| m.issue()) {
                    self.issue(out, "unresolved_markers", "preserved", reason);
                }
                value
            }
            Err(reason) => {
                self.issue(out, "unresolved_markers", "preserved", reason);
                None
            }
        };
        out.entities.push(Entity {
            source,
            geometry,
            markers,
        });
        Ok(())
    }
}

impl Walker<'_> {
    fn record_ids(&self, id: usize) -> Vec<usize> {
        self.tree
            .aux(id)
            .iter()
            .copied()
            .filter(|&j| self.kind(j) == 48)
            .collect()
    }

    fn plugin_name(&self, id: usize) -> Option<&str> {
        self.tree
            .aux(id)
            .iter()
            .filter_map(|j| self.attachments.items.get(j))
            .find(|r| r.parametric)
            .and_then(|r| r.name.as_deref())
    }

    // A group can carry a four-byte tag in an attached type-76 record. Do
    // not search arbitrary plug-in data for strings or rely on child order.
    fn tagged(&self, id: usize, tag: &[u8; 4]) -> bool {
        self.kind(id) == 11
            && self
                .tree
                .aux(id)
                .iter()
                .any(|&j| self.kind(j) == 76 && self.bytes(j).get(0x50..) == Some(tag))
    }

    // A Marionette wrapper contains both an editable node network and the
    // generated model. Explicit standalone node diagrams must still draw.
    fn node_network(&self, id: usize) -> bool {
        let children = self.tree.children(id);
        self.kind(id) == 11
            && !children.is_empty()
            && children
                .iter()
                .all(|&j| self.kind(j) == 86 && self.plugin_name(j) == Some("MarionetteNode"))
    }

    fn container(
        &mut self,
        id: usize,
        mut state: State,
        out: &mut LayerContents,
    ) -> Result<(), Error> {
        let kind = self.kind(id);
        let bytes = self.bytes(id);
        let mut def = None;
        let mut name = None;
        let mut wall = None;
        let record_ids = self.record_ids(id);
        if record_ids.iter().any(|j| {
            self.attachments
                .items
                .get(j)
                .is_none_or(|r| r.fields.is_err())
        }) {
            self.issue(
                out,
                "unresolved_record",
                "preserved",
                "incomplete object record or format",
            );
        }
        match kind {
            15 => {
                let reference = word(bytes, 0x8e)
                    .ok()
                    .and_then(|key| self.definitions.get(&key))
                    .copied();
                let Some(Some(target)) = reference else {
                    self.issue(
                        out,
                        "unresolved_symbol",
                        "skipped",
                        "missing or ambiguous symbol definition",
                    );
                    return Ok(());
                };
                if self.path.contains(&target) {
                    self.issue(out, "symbol_cycle", "skipped", "cyclic symbol definition");
                    return Ok(());
                }
                let key = word(bytes, 0x8e).unwrap();
                name = self.tables.names.get(&key).cloned();
                def = Some(target);
            }
            86 => {
                name = self.plugin_name(id).map(str::to_owned);
                if name.is_none() {
                    self.issue(
                        out,
                        "unresolved_plugin",
                        "preserved",
                        "parametric record name is missing",
                    );
                }
            }
            63 => {
                if let Err(reason) = self.dimensions[&id].definition {
                    self.issue(out, "unresolved_dimension", "preserved", reason);
                }
            }
            68 => match Wall::decode(bytes) {
                Ok(mut w) => {
                    if w.style_key != 0 {
                        name = self.tables.names.get(&w.style_key).cloned();
                    }
                    for &aux in self.tree.aux(id) {
                        if self.kind(aux) == 69 {
                            if let Err(reason) = w.components(self.bytes(aux)) {
                                self.issue(out, "unresolved_components", "preserved", reason);
                            }
                        }
                    }
                    wall = Some(w);
                }
                Err(reason) => self.issue(out, "unresolved_wall", "preserved", reason),
            },
            _ => {}
        }
        if matches!(kind, 15 | 86) {
            match Transform::decode(bytes, kind == 15)
                .and_then(|t| Ok((state.world.compose(t)?, state.block.compose(t)?)))
            {
                Ok((world, block)) => {
                    state.world = world;
                    state.block = block;
                }
                Err(reason) => {
                    self.issue(out, "invalid_placement", "skipped", reason);
                    return Ok(());
                }
            }
        }
        let wrapper = matches!(
            name.as_deref(),
            Some("MarionetteObject2D" | "MarionetteObject3D")
        );
        let space = kind == 86 && name.as_deref() == Some("Space");
        let parent = def.unwrap_or(id);
        let tree = self.tree;
        let children = tree.children(parent);
        // Never render auxiliary previews and definition defaults as extra
        // placements. A container without a usable cache remains inspectable.
        let start = out.entities.len();
        let pos = out.containers.len();
        out.containers.push(Container {
            source: self.source(state),
            name,
            definition_id: def,
            duplicate_of: None,
            child_ids: children.to_vec(),
            excluded_ids: Vec::new(),
            record_ids,
            wall,
            entity_count: 0,
        });
        if let Some(definition) = def {
            // A skewed placement cannot be stored in an INSERT. Its children
            // inherit the full matrix in the enclosing block instead. The
            // original instance and definition IDs remain in the source path.
            if state.block.orthogonal() {
                state.block_depth = self.path.len();
                state.block = Transform::IDENTITY;
            }
            self.path.push(definition);
        }
        if space {
            state.in_space = true;
            self.space_replicas(children);
        }
        let space_plan = space && children.iter().any(|&j| self.tagged(j, b"GSps"));
        for &child in children {
            // VWX 2022 stores editable path/profile groups beside the result.
            // In a Marionette 3D object the former can even contain a *different*
            // symbol, at a different location, from the final generated one.
            let input = kind == 86
                && (self.tagged(child, b"gtap")
                    || self.tagged(child, b"gorp")
                    || (space_plan && self.tagged(child, b"ghps")));
            let chain_copy = kind == 86
                && self.kind(child) == 11
                && tree
                    .children(child)
                    .first()
                    .and_then(|i| self.dimensions.get(i))
                    .is_some_and(|d| d.replica_of.is_some());
            if input
                || chain_copy
                || (wrapper && self.node_network(child))
                || (state.in_space && self.replicas.contains(&child))
            {
                out.containers[pos].excluded_ids.push(child);
                out.non_plan_count += 1;
                continue;
            }
            self.visit(child, state, out)?;
        }
        if def.is_some() {
            self.path.pop();
        }
        let emitted = out.entities.len() - start;
        out.containers[pos].entity_count = emitted;
        if emitted == 0 && self.path.len() == 2 {
            self.issue(
                out,
                "empty_container",
                "skipped",
                "no supported visible plan geometry in container",
            );
        }
        Ok(())
    }

    // Space can store an additional copy of the same label and boundary on
    // another plane. Match the class, attributes, and local payload against
    // the unmarked version, only within this Space. Never merge wall edges.
    fn space_replicas(&mut self, children: &[usize]) {
        let mut normal = std::collections::HashSet::new();
        let mut marked = Vec::new();
        let mut stack = children.to_vec();
        while let Some(i) = stack.pop() {
            let kind = self.kind(i);
            if kind == 11 {
                stack.extend(self.tree.children(i));
                continue;
            }
            let b = self.index.record_bytes(i).unwrap();
            let payload = match kind {
                5 if b.len() >= 0x90 => (&b[0x88..], &b[0..0]),
                // The text box and the two bytes at 0xf8 can differ between planes.
                10 if b.len() >= 0x106 => (&b[0x88..0xf8], &b[0xfa..]),
                _ => continue,
            };
            // The byte at +0x55 is padding after the one-byte line weight.
            let key = (
                kind,
                &b[0x20..0x26],
                &b[0x50..0x55],
                &b[0x56..0x68],
                payload,
            );
            match word(b, 0x32) {
                Ok(0) => {
                    normal.insert(key);
                }
                Ok(u32::MAX) => marked.push((i, key)),
                _ => {}
            }
        }
        for (i, key) in marked {
            if normal.contains(&key) {
                self.replicas.insert(i);
            }
        }
    }
}
