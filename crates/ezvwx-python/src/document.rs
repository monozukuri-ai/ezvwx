mod entities;
mod paper;
mod resources;

use entities::Container;
use resources::{Color, Hatch, LineType, ObjectRecord, Style};
use std::collections::BTreeMap;

type Point = (f64, f64);
use std::path::PathBuf;

use ezvwx_core as core;
use pyo3::prelude::*;

use crate::convert_error;

#[pyclass(frozen, get_all, eq, module = "ezvwx._core")]
#[derive(PartialEq)]
pub(super) struct Layer {
    id: usize,
    name: String,
    kind: &'static str,
    visibility: &'static str,
    scale: f64,
    sheet_title: String,
}

#[pyclass(frozen, get_all, eq, module = "ezvwx._core")]
#[derive(PartialEq)]
pub(super) struct DrawingClass {
    id: u32,
    name: Option<String>,
    style: Option<Style>,
    visibility: &'static str,
}

#[pyclass(frozen, get_all, eq, module = "ezvwx._core")]
#[derive(PartialEq)]
pub(super) struct Units {
    name: String,
    units_per_inch: f64,
    display_name: String,
    format_code: u16,
    symbol: Option<String>,
}

#[pyclass(frozen, get_all, eq, module = "ezvwx._core")]
#[derive(PartialEq)]
struct SymbolDefinition {
    id: usize,
    key: u32,
    name: Option<String>,
    child_ids: Vec<usize>,
}

#[pyclass(frozen, get_all, eq, module = "ezvwx._core")]
#[derive(PartialEq)]
struct LayerObject {
    id: usize,
    type_code: u8,
    class_id: u32,
    layer_id: usize,
    entity_count: usize,
}

#[pyclass(frozen, get_all, eq, module = "ezvwx._core")]
#[derive(PartialEq)]
pub(super) struct Diagnostic {
    code: &'static str,
    message: &'static str,
    layer_id: usize,
    class_id: u32,
    type_code: u8,
    first_id: usize,
    offset: usize,
    count: usize,
    action: &'static str,
    path: Vec<usize>,
}

fn visibility(v: core::Visibility) -> &'static str {
    match v {
        core::Visibility::Visible => "visible",
        core::Visibility::Gray => "gray",
        core::Visibility::Hidden => "hidden",
        core::Visibility::Other(_) => "unknown",
    }
}

#[pyclass(frozen, module = "ezvwx._core")]
struct NativeDocument(core::Document);

type Selection<'py> = (
    Vec<Bound<'py, PyAny>>,
    Vec<Container>,
    Vec<Diagnostic>,
    Vec<LayerObject>,
    usize,
    usize,
);

#[pymethods]
impl NativeDocument {
    #[getter]
    fn version_text(&self) -> &str {
        &self.0.version_text
    }

    #[getter]
    fn sha256(&self) -> &str {
        &self.0.sha256
    }

    #[getter]
    fn user_origin(&self) -> Point {
        self.0.tables.user_origin.into()
    }

    #[getter]
    fn units(&self) -> Units {
        let u = &self.0.tables.units;
        Units {
            name: u.name.clone(),
            units_per_inch: u.units_per_inch,
            display_name: u.display_name().to_owned(),
            format_code: u.format_code,
            symbol: u.symbol.clone(),
        }
    }

    #[getter]
    fn layers(&self) -> Vec<Layer> {
        self.0
            .tables
            .layers
            .iter()
            .map(|l| Layer {
                id: l.id,
                name: l.name.clone(),
                scale: l.scale,
                sheet_title: l.sheet_title.clone(),
                kind: match l.kind {
                    core::LayerKind::Design => "design",
                    core::LayerKind::Sheet => "sheet",
                    core::LayerKind::Other(_) => "other",
                },
                visibility: visibility(l.visibility),
            })
            .collect()
    }

    #[getter]
    fn classes(&self) -> Vec<DrawingClass> {
        self.0
            .tables
            .classes
            .iter()
            .map(|c| DrawingClass {
                id: c.id,
                name: c.name.clone(),
                style: self.0.styles.classes.get(&c.id).copied().map(Into::into),
                visibility: visibility(c.visibility),
            })
            .collect()
    }

    #[getter]
    fn layout(&self) -> &'static str {
        match self.0.layout {
            core::Layout::Native2014 => "native_2014",
            core::Layout::Export2017 => "export_2017",
            core::Layout::Native2018 => "native_2018",
            core::Layout::Export2018 => "export_2018",
            core::Layout::Native2019 => "native_2019",
            core::Layout::Native2021 => "native_2021",
            core::Layout::Native2022 => "native_2022",
            core::Layout::Export2022 => "export_2022",
            core::Layout::Native2023 => "native_2023",
            core::Layout::Export2023 => "export_2023",
            core::Layout::Export2024 => "export_2024",
            core::Layout::Export2025 => "export_2025",
            core::Layout::Native2026 => "native_2026",
            core::Layout::Export2026 => "export_2026",
            core::Layout::Native2027 => "native_2027",
        }
    }

    #[getter]
    fn design_viewports(&self) -> BTreeMap<usize, paper::DesignViewport> {
        self.0
            .links
            .viewports
            .iter()
            .filter_map(|(&id, v)| v.as_ref().ok().map(|vp| (id, vp.into())))
            .collect()
    }

    #[getter]
    fn sheets(&self) -> Vec<paper::Sheet> {
        self.0.sheets.iter().map(Into::into).collect()
    }

    #[getter]
    fn dimensions(&self) -> BTreeMap<usize, paper::DimensionRecord> {
        self.0
            .dimensions
            .iter()
            .map(|(&i, d)| (i, d.into()))
            .collect()
    }

    #[getter]
    fn fonts(&self) -> Vec<String> {
        self.0.fonts.clone()
    }

    #[getter]
    fn symbol_definitions(&self) -> BTreeMap<usize, SymbolDefinition> {
        self.0
            .symbol_definitions
            .iter()
            .map(|(&id, d)| {
                (
                    id,
                    SymbolDefinition {
                        id,
                        key: d.key,
                        name: d.name.clone(),
                        child_ids: d.child_ids.clone(),
                    },
                )
            })
            .collect()
    }

    #[getter]
    fn colors(&self) -> BTreeMap<u16, Color> {
        self.0
            .styles
            .colors
            .iter()
            .map(|(&id, c)| {
                (
                    id,
                    Color {
                        rgb: c.rgb.into(),
                        cmyk: c.cmyk.into(),
                        name: c.name.clone(),
                    },
                )
            })
            .collect()
    }
    #[getter]
    fn line_types(&self) -> BTreeMap<u32, LineType> {
        self.0
            .styles
            .line_types
            .iter()
            .map(|(&key, t)| {
                (
                    key,
                    LineType {
                        id: t.id,
                        name: self.0.tables.names.get(&key).cloned(),
                        flags: t.flags,
                        dashes_inches: t.dashes_inches.clone(),
                    },
                )
            })
            .collect()
    }

    #[getter]
    fn hatches(&self) -> BTreeMap<u32, Hatch> {
        self.0
            .styles
            .hatches
            .iter()
            .map(|(&key, h)| {
                (
                    key,
                    Hatch {
                        id: h.id,
                        name: self.0.tables.names.get(&key).cloned(),
                        flags: h.flags,
                        background: h.background,
                        paper_space: h.paper_space(),
                        lines: h.lines.iter().map(Into::into).collect(),
                    },
                )
            })
            .collect()
    }

    #[getter]
    fn fills(&self) -> BTreeMap<u32, u8> {
        self.0.styles.fills.clone()
    }

    #[getter]
    fn style_issues(&self) -> Vec<(usize, &'static str)> {
        self.0
            .styles
            .issues
            .iter()
            .map(|d| (d.id, d.message))
            .collect()
    }

    #[getter]
    fn record_ids(&self) -> Vec<usize> {
        self.0.attachments.items.keys().copied().collect()
    }

    fn record(&self, id: usize) -> PyResult<ObjectRecord> {
        self.0
            .attachments
            .items
            .get(&id)
            .map(ObjectRecord::from)
            .ok_or_else(|| pyo3::exceptions::PyKeyError::new_err(id))
    }

    #[pyo3(signature = (ids, block_coordinates=false, user_coordinates=false, sheet=false, viewport=None))]
    fn select<'py>(
        &self,
        py: Python<'py>,
        ids: Vec<usize>,
        block_coordinates: bool,
        user_coordinates: bool,
        sheet: bool,
        viewport: Option<(usize, bool)>,
    ) -> PyResult<Selection<'py>> {
        let mut entities = Vec::new();
        let mut containers = Vec::new();
        let mut objects = Vec::new();
        let mut diagnostics = Vec::new();
        let (mut hidden, mut non_plan) = (0, 0);
        let mut seen = std::collections::BTreeSet::new();
        let mut frame = core::Transform::IDENTITY;
        let layers = if let Some((id, project)) = viewport {
            let views = self.0.view_contents.get(&id).ok_or_else(|| {
                pyo3::exceptions::PyValueError::new_err(format!(
                    "viewport {id} has no supported visible plan projection"
                ))
            })?;
            if project {
                frame = self
                    .0
                    .sheets
                    .iter()
                    .flat_map(|s| &s.viewports)
                    .find(|v| v.id == id)
                    .and_then(|v| v.model_to_sheet)
                    .ok_or_else(|| {
                        pyo3::exceptions::PyValueError::new_err("viewport cannot be projected")
                    })?;
            }
            views
        } else if sheet {
            &self.0.paper_contents
        } else {
            &self.0.contents
        };
        if user_coordinates {
            if sheet || viewport.is_some_and(|(_, project)| project) {
                return Err(pyo3::exceptions::PyValueError::new_err(
                    "user origin is only meaningful in model space",
                ));
            }
            let [x, y] = self.0.tables.user_origin;
            frame = core::Transform([1., 0., 0., 1., -x, -y]);
        }
        for id in ids {
            if !seen.insert(id) {
                continue;
            }
            let contents = layers.get(&id).ok_or_else(|| {
                pyo3::exceptions::PyValueError::new_err(format!(
                    "unknown or unavailable layer {id}"
                ))
            })?;
            for e in &contents.entities {
                entities.push(entities::entity(
                    py,
                    e,
                    &self.0.fonts,
                    block_coordinates,
                    frame,
                )?);
            }
            for c in &contents.containers {
                containers.push(Container::new(c, &self.0, frame)?);
            }
            objects.extend(contents.objects.iter().map(|o| LayerObject {
                id: o.id,
                layer_id: id,
                type_code: o.type_code,
                class_id: o.class_id,
                entity_count: o.entity_count,
            }));
            hidden += contents.hidden_count;
            non_plan += contents.non_plan_count;
            diagnostics.extend(contents.diagnostics().map(|d| Diagnostic {
                code: d.code,
                message: d.message,
                type_code: d.type_code,
                first_id: d.first_id,
                count: d.count,
                action: d.action,
                path: d.path.clone(),
                offset: d.offset,
                layer_id: d.layer_id,
                class_id: d.class_id,
            }));
        }
        Ok((entities, containers, diagnostics, objects, hidden, non_plan))
    }
}

#[pyfunction]
fn parse_document(py: Python<'_>, data: &[u8]) -> PyResult<NativeDocument> {
    py.detach(|| core::Document::parse(data))
        .map(NativeDocument)
        .map_err(convert_error)
}

#[pyfunction]
fn open_document(py: Python<'_>, path: PathBuf) -> PyResult<NativeDocument> {
    py.detach(|| core::Document::open(path))
        .map(NativeDocument)
        .map_err(convert_error)
}

pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<NativeDocument>()?;
    m.add_class::<Layer>()?;
    m.add_class::<DrawingClass>()?;
    m.add_class::<Units>()?;
    m.add_class::<LayerObject>()?;
    m.add_class::<SymbolDefinition>()?;
    entities::register(m)?;
    paper::register(m)?;
    resources::register(m)?;
    m.add_class::<Diagnostic>()?;
    m.add_function(wrap_pyfunction!(parse_document, m)?)?;
    m.add_function(wrap_pyfunction!(open_document, m)?)
}
