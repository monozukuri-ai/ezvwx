use ezvwx_core::{attributes as a, building};
use pyo3::prelude::*;
use pyo3::IntoPyObjectExt;

use super::Point;

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Style {
    line_style: i32,
    line_weight_mils: u16,
    line_weight_mm: f64,
    pen_fore: u16,
    pen_back: u16,
    fill_fore: u16,
    fill_back: u16,
    fill_pattern: i32,
    pen_opacity: u8,
    fill_opacity: u8,
    line_type_id: Option<u32>,
    fill_id: Option<u32>,
}

impl From<a::Style> for Style {
    fn from(s: a::Style) -> Self {
        Self {
            line_style: s.line_style,
            line_weight_mils: s.line_weight_mils,
            line_weight_mm: s.line_weight_mm(),
            pen_fore: s.pen_fore,
            pen_back: s.pen_back,
            fill_fore: s.fill_fore,
            fill_back: s.fill_back,
            fill_pattern: s.fill_pattern,
            pen_opacity: s.pen_opacity,
            fill_opacity: s.fill_opacity,
            line_type_id: s.line_type_id(),
            fill_id: s.fill_id(),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Attributes {
    by_class: u16,
    unresolved: u16,
    other_flags: u16,
    local: Style,
    effective: Style,
}

impl From<a::Attributes> for Attributes {
    fn from(s: a::Attributes) -> Self {
        Self {
            by_class: s.by_class,
            unresolved: s.unresolved,
            other_flags: s.other_flags(),
            local: s.local.into(),
            effective: s.effective.into(),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Color {
    pub(super) rgb: (u8, u8, u8),
    pub(super) cmyk: (f32, f32, f32, f32),
    pub(super) name: Option<String>,
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct LineType {
    pub(super) id: usize,
    pub(super) name: Option<String>,
    pub(super) flags: u8,
    pub(super) dashes_inches: Vec<f64>,
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct HatchLine {
    base_inches: Point,
    period_inches: Point,
    offset_inches: Point,
    dash_fraction: f64,
    color: u16,
    weight_mils: u8,
}

impl From<&a::HatchLine> for HatchLine {
    fn from(h: &a::HatchLine) -> Self {
        Self {
            base_inches: h.base_inches.into(),
            period_inches: h.period_inches.into(),
            offset_inches: h.offset_inches.into(),
            dash_fraction: h.dash_fraction,
            color: h.color,
            weight_mils: h.weight_mils,
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Hatch {
    pub(super) id: usize,
    pub(super) name: Option<String>,
    pub(super) flags: u8,
    pub(super) paper_space: bool,
    pub(super) background: u16,
    pub(super) lines: Vec<HatchLine>,
}

#[pyclass(frozen, skip_from_py_object, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct RecordField {
    #[pyo3(get)]
    name: String,
    #[pyo3(get)]
    field_type: u16,
    value: building::Value,
}

#[pymethods]
impl RecordField {
    #[getter]
    fn value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        use building::Value::*;
        match &self.value {
            Integer(i) => i.into_bound_py_any(py),
            Color(i) => i.into_bound_py_any(py),
            Number(n) => n.into_bound_py_any(py),
            Boolean(v) => v.into_bound_py_any(py),
            String(s) => s.into_bound_py_any(py),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct ObjectRecord {
    id: usize,
    format_id: usize,
    key: u32,
    name: Option<String>,
    parametric: bool,
    fields: Vec<RecordField>,
    error: Option<&'static str>,
}

impl From<&building::Attachment> for ObjectRecord {
    fn from(r: &building::Attachment) -> Self {
        Self {
            id: r.id,
            format_id: r.format_id,
            key: r.key,
            name: r.name.clone(),
            parametric: r.parametric,
            fields: r
                .fields
                .iter()
                .flatten()
                .map(|f| RecordField {
                    name: f.name.clone(),
                    field_type: f.field_type,
                    value: f.value.clone(),
                })
                .collect(),
            error: r.fields.as_ref().err().copied(),
        }
    }
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct WallComponent {
    name: String,
    class_id: u32,
    left: f64,
    right: f64,
    thickness: f64,
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
pub(super) struct Wall {
    start: Point,
    end: Point,
    thickness: f64,
    bottom: f64,
    top: f64,
    style_key: u32,
    components: Vec<WallComponent>,
}

impl From<&building::Wall> for Wall {
    fn from(w: &building::Wall) -> Self {
        Self {
            start: w.start.into(),
            end: w.end.into(),
            thickness: w.thickness,
            top: w.top,
            bottom: w.bottom,
            style_key: w.style_key,
            components: w
                .components
                .iter()
                .map(|c| WallComponent {
                    name: c.name.clone(),
                    class_id: c.class_id,
                    left: c.left,
                    right: c.right,
                    thickness: (c.right - c.left).abs(),
                })
                .collect(),
        }
    }
}

pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Attributes>()?;
    m.add_class::<Style>()?;
    m.add_class::<Color>()?;
    m.add_class::<LineType>()?;
    m.add_class::<Hatch>()?;
    m.add_class::<HatchLine>()?;
    m.add_class::<ObjectRecord>()?;
    m.add_class::<RecordField>()?;
    m.add_class::<Wall>()?;
    m.add_class::<WallComponent>()
}
