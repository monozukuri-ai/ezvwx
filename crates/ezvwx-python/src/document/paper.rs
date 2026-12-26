//! Sheet, visibility and annotation records. All coordinates except for
//! the stored dimension definitions and their markers are in the named frame.
use super::{visibility, Point};
use ezvwx_core::{
    annotations::{self, Space},
    dimensions, sheets,
};
use pyo3::prelude::*;

type Matrix = (f64, f64, f64, f64, f64, f64);
type Triple = (f64, f64, f64);
type Basis = (f64, f64, f64, f64, f64, f64, f64, f64, f64);
type Bounds = (f64, f64, f64, f64);

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Marker {
    style: u16,
    size_mm: f64,
    width_mm: f64,
    angle_deg: u8,
    thickness_basis: u8,
    thickness: u8,
    visibility_code: u8,
    visible: Option<bool>,
}
impl From<&dimensions::Marker> for Marker {
    fn from(r: &dimensions::Marker) -> Self {
        Self {
            style: r.style,
            size_mm: r.size_mm,
            width_mm: r.width_mm,
            angle_deg: r.angle_deg,
            thickness_basis: r.thickness_basis,
            thickness: r.thickness,
            visibility_code: r.visibility_code,
            visible: r.visible,
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Markers {
    start: Marker,
    end: Marker,
}
impl From<&dimensions::Markers> for Markers {
    fn from(r: &dimensions::Markers) -> Self {
        Self {
            start: (&r.start).into(),
            end: (&r.end).into(),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Dimension {
    kind_code: u16,
    start: Point,
    end: Point,
    direction: Point,
    offset: f64,
    measurement: f64,
    line_start: Point,
    line_end: Point,
    center: Option<Point>,
    standard: i8,
    text_height: f64,
    text_gap: f64,
    text_override: Option<String>,
}
impl From<&dimensions::Dimension> for Dimension {
    fn from(r: &dimensions::Dimension) -> Self {
        Self {
            kind_code: r.kind_code,
            start: r.start.into(),
            end: r.end.into(),
            direction: r.direction.into(),
            offset: r.offset,
            measurement: r.measurement,
            line_start: r.line_start.into(),
            line_end: r.line_end.into(),
            center: r.center.map(Into::into),
            standard: r.standard,
            text_height: r.text_height,
            text_gap: r.text_gap,
            text_override: r.text_override.clone(),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct DimensionRecord {
    id: usize,
    offset: usize,
    class_id: u32,
    layer_id: Option<usize>,
    viewport_id: Option<usize>,
    path: Vec<usize>,
    space: &'static str,
    auxiliary: bool,
    replica_of: Option<usize>,
    child_ids: Vec<usize>,
    labels: Vec<String>,
    label_ids: Vec<usize>,
    definition: Option<Dimension>,
    error: Option<&'static str>,
}
impl From<&annotations::DimensionRecord> for DimensionRecord {
    fn from(r: &annotations::DimensionRecord) -> Self {
        Self {
            id: r.id,
            offset: r.offset,
            class_id: r.class_id,
            layer_id: r.layer_id,
            viewport_id: r.viewport_id,
            path: r.path.clone(),
            space: match r.space {
                Space::Design => "design",
                Space::Sheet => "sheet",
                Space::Annotation => "annotation",
                Space::Definition => "definition",
                Space::Other => "other",
            },
            auxiliary: r.auxiliary,
            replica_of: r.replica_of,
            child_ids: r.child_ids.clone(),
            labels: r.labels.iter().map(|(_, s)| s.clone()).collect(),
            label_ids: r.labels.iter().map(|(i, _)| *i).collect(),
            definition: r.definition.as_ref().ok().map(Into::into),
            error: r.definition.as_ref().err().copied(),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct ViewportLayer {
    key: u32,
    layer_id: Option<usize>,
    visibility: &'static str,
    flags: u16,
}
impl From<&sheets::LayerEntry> for ViewportLayer {
    fn from(r: &sheets::LayerEntry) -> Self {
        Self {
            key: r.key,
            layer_id: r.layer_id,
            visibility: visibility(r.visibility),
            flags: r.flags,
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct ViewportClass {
    class_id: u32,
    visibility: &'static str,
    flags: u16,
}
impl From<&sheets::ClassEntry> for ViewportClass {
    fn from(r: &sheets::ClassEntry) -> Self {
        Self {
            class_id: r.class_id,
            visibility: visibility(r.visibility),
            flags: r.flags,
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct DesignViewport {
    id: usize,
    settings_id: usize,
    link_ids: Vec<usize>,
    layers: Vec<ViewportLayer>,
    classes: Vec<ViewportClass>,
}

impl From<&sheets::DesignViewport> for DesignViewport {
    fn from(r: &sheets::DesignViewport) -> Self {
        Self {
            id: r.id,
            settings_id: r.settings_id,
            link_ids: r.link_ids.clone(),
            layers: r.layers.iter().map(Into::into).collect(),
            classes: r.classes.iter().map(Into::into).collect(),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Viewport {
    id: usize,
    name: Option<String>,
    title: Option<String>,
    class_id: u32,
    scale: f64,
    bounds: Bounds,
    center: Point,
    model_center: Option<Point>,
    shift: Point,
    plan_matrix: Basis,
    view_matrix: Basis,
    view_translation: Triple,
    projection: u16,
    render_mode: u16,
    use_embedded_classes: Option<bool>,
    model_to_sheet: Option<Matrix>,
    annotation_to_sheet: Matrix,
    cache_to_sheet: Matrix,
    layers: Vec<ViewportLayer>,
    classes: Vec<ViewportClass>,
    group_ids: Vec<usize>,
    annotation_group_id: Option<usize>,
    crop_group_id: Option<usize>,
    cache_group_id: Option<usize>,
    annotation_ids: Vec<usize>,
    crop_ids: Vec<usize>,
    crop_bounds: Option<Bounds>,
    cache_ids: Vec<usize>,
    cache_parent_ids: Vec<usize>,
}
impl From<&sheets::Viewport> for Viewport {
    fn from(r: &sheets::Viewport) -> Self {
        Self {
            id: r.id,
            name: r.name.clone(),
            title: r.title.clone(),
            class_id: r.class_id,
            scale: r.scale,
            bounds: r.bounds.into(),
            center: r.center.into(),
            model_center: r.model_center.map(Into::into),
            shift: r.shift.into(),
            plan_matrix: r.plan_matrix.into(),
            view_matrix: r.view_matrix.into(),
            view_translation: r.view_translation.into(),
            projection: r.projection,
            render_mode: r.render_mode,
            use_embedded_classes: r.use_embedded_classes,
            model_to_sheet: r.model_to_sheet.map(|t| t.0.into()),
            annotation_to_sheet: r.annotation_to_sheet.0.into(),
            cache_to_sheet: r.cache_to_sheet.0.into(),
            layers: r.layers.iter().map(Into::into).collect(),
            classes: r.classes.iter().map(Into::into).collect(),
            group_ids: r.group_ids.clone(),
            annotation_group_id: r.annotation_group_id,
            crop_group_id: r.crop_group_id,
            cache_group_id: r.cache_group_id,
            annotation_ids: r.annotation_ids.clone(),
            crop_ids: r.crop_ids.clone(),
            crop_bounds: r.crop_bounds.map(Into::into),
            cache_ids: r.cache_ids.clone(),
            cache_parent_ids: r.cache_parent_ids.clone(),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct SheetIssue {
    id: usize,
    message: &'static str,
}
impl From<&sheets::SheetIssue> for SheetIssue {
    fn from(r: &sheets::SheetIssue) -> Self {
        Self {
            id: r.id,
            message: r.message,
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Sheet {
    id: usize,
    name: String,
    title: String,
    page_size_mm: Option<Point>,
    page_center_mm: Option<Point>,
    paper_size_mm: Option<Point>,
    margins_mm: Option<(f64, f64, f64, f64)>,
    child_ids: Vec<usize>,
    viewports: Vec<Viewport>,
    issues: Vec<SheetIssue>,
}
impl From<&sheets::Sheet> for Sheet {
    fn from(r: &sheets::Sheet) -> Self {
        Self {
            id: r.id,
            name: r.name.clone(),
            title: r.title.clone(),
            page_size_mm: r.page_size_mm.map(Into::into),
            page_center_mm: r.page_center_mm.map(Into::into),
            paper_size_mm: r.paper_size_mm.map(Into::into),
            margins_mm: r.margins_mm.map(Into::into),
            child_ids: r.child_ids.clone(),
            viewports: r.viewports.iter().map(Into::into).collect(),
            issues: r.issues.iter().map(Into::into).collect(),
        }
    }
}

pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Marker>()?;
    m.add_class::<Markers>()?;
    m.add_class::<Dimension>()?;
    m.add_class::<DimensionRecord>()?;
    m.add_class::<ViewportLayer>()?;
    m.add_class::<ViewportClass>()?;
    m.add_class::<DesignViewport>()?;
    m.add_class::<Viewport>()?;
    m.add_class::<SheetIssue>()?;
    m.add_class::<Sheet>()?;
    Ok(())
}
