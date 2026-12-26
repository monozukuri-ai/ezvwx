//! Typed occurrences. The native source is retained so that IDs, hierarchy
//! and drawing attributes can be inspected without per-vertex metadata.
use ezvwx_core::{self as core, shapes::Shape, Geometry};
use pyo3::prelude::*;

use super::{
    paper::{Dimension, Markers},
    resources::{Attributes, Wall},
    Point,
};

type Matrix = (f64, f64, f64, f64, f64, f64);

macro_rules! occurrence {
    ($name:ident { $( $field:ident: $ty:ty ),* $(,)? } $( ; $private:ident: $inner:ty; $extra:item )? ) => {
        #[pyclass(frozen, skip_from_py_object, eq, module = "ezvwx._core")]
        #[derive(Clone,PartialEq)]
        pub(super) struct $name {
            source:core::Source,
            $( $private:$inner, )?
            $( #[pyo3(get)] $field:$ty, )*
        }

        #[pymethods]
        impl $name {
            $( $extra )?
            #[getter]
            fn id(&self)->usize { self.source.id }
            #[getter]
            fn offset(&self)->usize { self.source.offset }
            #[getter]
            fn type_code(&self)->u8 {self.source.type_code}
            #[getter]
            fn layer_id(&self)->usize {self.source.layer_id}
            #[getter]
            fn class_id(&self)->u32 {self.source.class_id}
            #[getter]
            fn parent_id(&self)->usize {self.source.path[self.source.path.len()-2]}
            #[getter]
            fn root_id(&self)->usize {self.source.path[1]}
            #[getter]
            fn path(&self)->Vec<usize> {self.source.path.clone()}
            #[getter]
            fn gray(&self)->bool {self.source.gray}
            #[getter]
            fn transform(&self)->Matrix {self.source.transform.0.into()}
            #[getter]
            fn block_transform(&self)->Matrix {self.source.block_transform.0.into()}
            #[getter]
            fn block_depth(&self)->usize {self.source.block_depth}
            #[getter]
            fn attributes(&self)->Option<Attributes> {self.source.attributes.map(Into::into)}
        }
    };
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
struct WorksheetCell {
    row: usize,
    column: usize,
    column_span: usize,
    font_index: u16,
    raw_font_index: u16,
    size_pt: u16,
    source_row: usize,
    subrow: Option<usize>,
    kind: &'static str,
    text: Option<String>,
    number: Option<f64>,
}

occurrence!(Worksheet {
    kind: &'static str,
    origin: Point,
    axis_x: Point,
    axis_y: Point,
    definition_id: usize,
    database_id: Option<usize>,
    name: Option<String>,
    column_widths_pt: Vec<u16>,
    row_heights_pt: Vec<u16>,
    cells: Vec<WorksheetCell>,
});

occurrence!(Image {
    kind:&'static str,
    mime_type:&'static str,
    origin:Point,
    axis_x:Point,
    axis_y:Point,
    pixels:(u32,u32),
    crop_vertices:Vec<Vertex>,
    crop_ellipse:Option<(Point, Point, Point)>,
}; bytes:std::sync::Arc<[u8]>;
    #[getter]
    fn data<'py>(&self, py:Python<'py>)->Bound<'py,pyo3::types::PyBytes> {
        pyo3::types::PyBytes::new(py,&self.bytes)
    }
);

occurrence!(Line {
    markers:Option<Markers>,
    kind:&'static str,
    start:Point,
    end:Point,
});

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
struct TextStyle {
    font_index: u16,
    font_name: Option<String>,
    style_bits: u16,
    color_index: u16,
    height: f64,
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
struct TextRun {
    start: u16,
    style_index: u16,
}

occurrence!(Text {
    kind:&'static str,
    insert:Point,
    text:String,
    rotation:f64,
    height:f64,
    halign:&'static str,
    valign:&'static str,
    vertical_alignment:u8,
    font_index:u16,
    font_name:Option<String>,
    style_bits:u16,
    width:Option<f64>,
    box_height:Option<f64>,
    line_starts:Vec<u16>,
    soft_wraps:Vec<u16>,
    styles:Vec<TextStyle>,
    runs:Vec<TextRun>,
    advances:Vec<f64>,
    is_multiline:bool,
});

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
struct Vertex {
    point: Point,
    bulge: f64,
    visible: bool,
}

#[pyclass(frozen, skip_from_py_object, get_all, eq, module = "ezvwx._core")]
#[derive(Clone, PartialEq)]
struct ControlVertex {
    point: Point,
    kind: u8,
    flags: u8,
    radius: f64,
    control: Option<Point>,
    visible: bool,
}

occurrence!(Polyline {
    markers:Option<Markers>,
    kind:&'static str,
    vertices:Vec<Vertex>,
    controls:Vec<ControlVertex>,
    closed:bool,
    approximation:Option<&'static str>,
});

occurrence!(Ellipse {
    markers:Option<Markers>,
    kind:&'static str,
    center:Point,
    axis_x:Point,
    axis_y:Point,
    start_deg:f64,
    sweep_deg:f64,
    radius:Option<f64>,
    start_angle:Option<f64>,
    sweep_angle:Option<f64>,
});

occurrence!(Container {
    dimension:Option<Dimension>,
    kind:&'static str,
    name:Option<String>,
    definition_id:Option<usize>,
    linked_layer_id:Option<usize>,
    duplicate_of:Option<usize>,
    link_flags:Option<u16>,
    can_insert:bool,
    child_ids:Vec<usize>,
    excluded_ids:Vec<usize>,
    record_ids:Vec<usize>,
    parameter_record_id:Option<usize>,
    entity_count:usize,
    wall:Option<Wall>,
});

impl Container {
    pub(super) fn new(
        c: &core::Container,
        doc: &core::Document,
        frame: core::Transform,
    ) -> PyResult<Self> {
        Ok(Self {
            linked_layer_id: doc
                .links
                .targets
                .get(&c.source.id)
                .and_then(|r| r.as_ref().ok())
                .map(|l| l.layer_id),
            link_flags: doc
                .links
                .targets
                .get(&c.source.id)
                .and_then(|r| r.as_ref().ok())
                .map(|l| l.flags),
            kind: match c.source.type_code {
                11 => "GROUP",
                15 => "INSERT",
                29 => "LAYER_LINK",
                63 => "DIMENSION",
                68 => "WALL",
                122 => "VIEWPORT",
                86 => "PLUGIN",
                _ => "CONTAINER",
            },
            source: c
                .source
                .in_frame(frame)
                .map_err(crate::InspectionError::new_err)?,
            name: c.name.clone(),
            definition_id: c.definition_id,
            duplicate_of: c.duplicate_of,
            can_insert: c.definition_id.is_some() && c.source.block_transform.orthogonal(),
            record_ids: c.record_ids.clone(),
            parameter_record_id: c
                .record_ids
                .iter()
                .copied()
                .find(|i| doc.attachments.items.get(i).is_some_and(|r| r.parametric)),
            child_ids: c.child_ids.clone(),
            excluded_ids: c.excluded_ids.clone(),
            entity_count: c.entity_count,
            wall: c.wall.as_ref().map(Into::into),
            dimension: doc
                .dimensions
                .get(&c.source.id)
                .and_then(|d| d.definition.as_ref().ok())
                .map(Into::into),
        })
    }
}

pub(super) fn entity<'py>(
    py: Python<'py>,
    e: &core::Entity,
    fonts: &[String],
    blocks: bool,
    frame: core::Transform,
) -> PyResult<Bound<'py, PyAny>> {
    let source = e
        .source
        .in_frame(frame)
        .map_err(crate::InspectionError::new_err)?;
    let transform = if blocks {
        source.block_transform
    } else {
        source.transform
    };
    let geom = e
        .geometry
        .transformed(transform)
        .map_err(crate::InspectionError::new_err)?;
    Ok(match geom {
        Geometry::Line { start, end } => Bound::new(
            py,
            Line {
                markers: e.markers.as_ref().map(Into::into),
                source,
                kind: "LINE",
                start: start.into(),
                end: end.into(),
            },
        )?
        .into_any(),
        Geometry::Worksheet(ws) => Bound::new(
            py,
            Worksheet {
                source,
                kind: "WORKSHEET",
                origin: ws.origin.into(),
                axis_x: ws.axis_x.into(),
                axis_y: ws.axis_y.into(),
                definition_id: ws.table.definition_id,
                database_id: ws.table.database_id,
                name: ws.table.name.clone(),
                column_widths_pt: ws.table.column_widths_pt.clone(),
                row_heights_pt: ws.table.row_heights_pt.clone(),
                cells: ws
                    .table
                    .cells
                    .iter()
                    .map(|cell| WorksheetCell {
                        row: cell.row,
                        column: cell.column,
                        column_span: cell.column_span,
                        font_index: cell.font_index,
                        raw_font_index: cell.raw_font_index,
                        size_pt: cell.size_pt,
                        source_row: cell.source_row,
                        subrow: cell.subrow,
                        kind: cell.kind,
                        text: cell.text.clone(),
                        number: cell.number,
                    })
                    .collect(),
            },
        )?
        .into_any(),
        Geometry::Image(image) => {
            let (crop_vertices, crop_ellipse) = match image.crop {
                Some(Shape::Path { vertices, .. }) => (
                    vertices
                        .into_iter()
                        .map(|v| Vertex {
                            point: v.point.into(),
                            bulge: v.bulge,
                            visible: v.visible,
                        })
                        .collect(),
                    None,
                ),
                Some(Shape::Ellipse {
                    center,
                    axis_x,
                    axis_y,
                    ..
                }) => (
                    Vec::new(),
                    Some((center.into(), axis_x.into(), axis_y.into())),
                ),
                None => (Vec::new(), None),
            };
            Bound::new(
                py,
                Image {
                    source,
                    kind: "IMAGE",
                    mime_type: image.mime_type,
                    origin: image.origin.into(),
                    axis_x: image.axis_x.into(),
                    axis_y: image.axis_y.into(),
                    pixels: image.pixels.into(),
                    bytes: image.data,
                    crop_vertices,
                    crop_ellipse,
                },
            )?
            .into_any()
        }
        Geometry::Text(t) => {
            let is_multiline = t.is_multiline();
            let font = |index: u16| {
                fonts
                    .get(usize::from(index))
                    .filter(|s| !s.is_empty())
                    .cloned()
            };
            Bound::new(
                py,
                Text {
                    source,
                    kind: if is_multiline || t.runs.len() > 1 || t.text.contains('\t') {
                        "MTEXT"
                    } else {
                        "TEXT"
                    },
                    insert: t.origin.into(),
                    text: t.text,
                    rotation: t.rotation_deg,
                    height: t.height,
                    halign: match t.horizontal_alignment {
                        1 => "left",
                        2 => "center",
                        _ => "right",
                    },
                    valign: match t.vertical_alignment {
                        1 => "top",
                        3 => "middle",
                        5 => "bottom",
                        _ => "baseline",
                    },
                    vertical_alignment: t.vertical_alignment,
                    font_index: t.font_index,
                    font_name: font(t.font_index),
                    style_bits: t.style_bits,
                    width: t.width,
                    box_height: t.box_height,
                    line_starts: t.line_starts,
                    soft_wraps: t.soft_wraps,
                    styles: t
                        .styles
                        .into_iter()
                        .map(|s| TextStyle {
                            font_index: s.font_index,
                            font_name: font(s.font_index),
                            style_bits: s.style_bits,
                            color_index: s.color_index,
                            height: s.height,
                        })
                        .collect(),
                    runs: t
                        .runs
                        .into_iter()
                        .map(|r| TextRun {
                            start: r.start,
                            style_index: r.style_index,
                        })
                        .collect(),
                    advances: t.advances,
                    is_multiline,
                },
            )?
            .into_any()
        }
        Geometry::Shape(Shape::Path {
            vertices,
            closed,
            controls,
            approximation,
        }) => Bound::new(
            py,
            Polyline {
                markers: e.markers.as_ref().map(Into::into),
                source,
                kind: "LWPOLYLINE",
                closed,
                approximation,
                vertices: vertices
                    .into_iter()
                    .map(|v| Vertex {
                        point: v.point.into(),
                        bulge: v.bulge,
                        visible: v.visible,
                    })
                    .collect(),
                controls: controls
                    .into_iter()
                    .map(|c| ControlVertex {
                        point: c.point.into(),
                        kind: c.kind,
                        flags: c.flags,
                        radius: c.radius,
                        control: c.control.map(Into::into),
                        visible: c.visible,
                    })
                    .collect(),
            },
        )?
        .into_any(),
        Geometry::Shape(Shape::Ellipse {
            center,
            axis_x,
            axis_y,
            start_deg,
            sweep_deg,
        }) => {
            let [a, b] = axis_x;
            let [c, d] = axis_y;
            let axes = core::Transform([a, b, c, d, 0., 0.]);
            let circle = axes.similarity();
            let direction = axes.determinant().signum();
            let kind = if !circle {
                "ELLIPSE"
            } else if (sweep_deg.abs() - 360.).abs() < 1e-8 {
                "CIRCLE"
            } else {
                "ARC"
            };
            Bound::new(
                py,
                Ellipse {
                    markers: e.markers.as_ref().map(Into::into),
                    source,
                    kind,
                    center: center.into(),
                    axis_x: axis_x.into(),
                    axis_y: axis_y.into(),
                    start_deg,
                    sweep_deg,
                    radius: circle.then(|| a.hypot(b)),
                    start_angle: circle.then(|| {
                        (b.atan2(a).to_degrees() + direction * start_deg).rem_euclid(360.)
                    }),
                    sweep_angle: circle.then_some(direction * sweep_deg),
                },
            )?
            .into_any()
        }
    })
}

pub(super) fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Container>()?;
    m.add_class::<Line>()?;
    m.add_class::<WorksheetCell>()?;
    m.add_class::<Worksheet>()?;
    m.add_class::<Image>()?;
    m.add_class::<Polyline>()?;
    m.add_class::<Vertex>()?;
    m.add_class::<ControlVertex>()?;
    m.add_class::<Ellipse>()?;
    m.add_class::<TextStyle>()?;
    m.add_class::<TextRun>()?;
    m.add_class::<Text>()
}
