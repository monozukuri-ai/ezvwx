"""Sheet, dimension, image and cross-adapter regression controls."""

import base64
import io
import math
import struct
import tempfile
import unittest
from pathlib import Path

import cad2d_ir
import ezdxf
from drawing_fixtures import HIDDEN_CLASS, ROOT_OWNER, STRUCTURAL_CLASS, line
from plan_fixtures import arc, definition, frame, group, placement, plan, segment
from sheet_fixtures import auxiliary, bitmap, dimension, drawing19, sheet, viewport

import ezvwx
from ezvwx.cad2d import to_dxf_text, to_ir, to_sheet_ir, write_dxf


def reopen(result):
    cad2d_ir.validate_ir(result.document, strict_jsonschema=True)
    output = to_dxf_text(result)
    dxf = ezdxf.read(io.StringIO(output.dxf_text))
    audit = dxf.audit()
    if audit.errors or audit.fixes:
        raise AssertionError([i.message for i in (*audit.errors, *audit.fixes)])
    return dxf


class PaperTests(unittest.TestCase):
    def test_19_model_and_paper_mm(self):
        for export in (True, False):
            with self.subTest(export=export):
                doc = ezvwx.read(drawing19(export=export))
                (paper,) = doc.sheets
                (v,) = paper.viewports
                self.assertEqual(v.name, "1F")
                self.assertEqual(paper.margins_mm, (5.08, 7.62, 10.16, 2.54))
                self.assertEqual(doc.sheet_plan(paper.id).status, "ok")
                self.assertEqual(doc.sheet_plan(paper.id).skipped_direct_objects, 0)
                self.assertFalse(doc.sheet_plan(paper.id).entities)
                (original,) = doc.top_plan().entities
                (model,) = doc.viewport_plan(v.id, paper_coordinates=False).entities
                self.assertEqual(model, original)
                (projected,) = doc.viewport_plan(v.id).entities
                self.assertEqual(projected.start, (1.0, 2.0))
                self.assertAlmostEqual(math.dist(projected.start, projected.end), 9.10)
                self.assertNotIn("layouts", to_ir(doc).document)
                result = to_sheet_ir(doc, paper.id)
                self.assertEqual(result.statistics["completeness"], "complete")
                dxf = reopen(result)
                (e,) = dxf.modelspace()
                self.assertAlmostEqual(e.dxf.start.distance(e.dxf.end), 910.0)
                layout = dxf.layout("Sht-1")
                vp = layout.viewports()[-1]
                self.assertAlmostEqual(vp.get_scale(), 0.01)
                a, b = [
                    vp.get_transformation_matrix().transform(p)
                    for p in (e.dxf.start, e.dxf.end)
                ]
                self.assertAlmostEqual(a.distance(b), 9.1)
                self.assertAlmostEqual(layout.dxf_layout.dxf.left_margin, 5.08)
                self.assertAlmostEqual(layout.dxf_layout.dxf.top_margin, 2.54)
                for call in (
                    doc.sheet_plan,
                    doc.viewport_plan,
                    lambda i, doc=doc: to_sheet_ir(doc, i),
                ):
                    with self.assertRaises(ValueError):
                        call(123456)

    def test_two_scales_and_rotation_apply_once_to_model_only(self):
        sheets = (
            sheet("A", viewport(shift=(-250, 800), angle=30), center=(55, 20)),
            sheet("B", viewport(scale=200, shift=(50, 100)), segment()),
        )
        doc = ezvwx.read(plan(line(ROOT_OWNER), resources=sheets))
        result = to_ir(doc, (), sheet_ids=(s.id for s in doc.sheets))
        self.assertEqual(len(result.document["entities"]), 1)
        dxf = reopen(result)
        self.assertEqual(list(dxf.layouts.names()), ["Model", "A", "B"])
        for paper in doc.sheets:
            (view,) = paper.viewports
            layout = dxf.layout(paper.name)
            self.assertEqual(len(layout.query("LINE")), int(paper.name == "B"))
            window = layout.viewports()[-1]
            self.assertAlmostEqual(window.get_scale(), 1 / view.scale)
            transform = window.get_transformation_matrix()
            rendered = doc.viewport_plan(view.id).entities[0]
            for p, expected in (
                ((100, 200), rendered.start),
                ((1010, 200), rendered.end),
            ):
                self.assertLess(
                    math.dist(tuple(transform.transform(p))[:2], expected), 1e-8
                )
            low, high = layout.get_paper_limits()
            self.assertAlmostEqual(low.x, paper.page_center_mm[0] - 304.8 / 2 - 5.08)
            self.assertAlmostEqual(high.y, paper.page_center_mm[1] + 203.2 / 2 + 2.54)

    def test_reserved_names_and_viewport_ids(self):
        for name, expected in (
            ("Model", "Model_1"),
            ("Layout1", "Layout1"),
            ("layout1", "layout1"),
        ):
            with self.subTest(name=name):
                doc = ezvwx.read(
                    plan(segment(), resources=(sheet(name, viewport(), viewport()),))
                )
                result = to_sheet_ir(doc, doc.sheets[0].id)
                layout = reopen(result).layout(expected)
                self.assertEqual(layout.name, expected)
                self.assertEqual([v.dxf.id for v in layout.viewports()], [1, 2, 3])

    def test_annotation_symbols_respect_each_viewports_classes(self):
        symbol = definition(80, segment(), segment(cls=HIDDEN_CLASS))
        v1 = viewport(auxiliary(b"onna", placement()))
        v2 = viewport(auxiliary(b"onna", placement()), overrides=((HIDDEN_CLASS, 0),))
        doc = ezvwx.read(plan(resources=(symbol, sheet("A", v1, v2))))
        result = to_sheet_ir(doc, doc.sheets[0].id)
        layout = reopen(result).layout("A")
        self.assertEqual(
            [len(list(i.virtual_entities())) for i in layout.query("INSERT")], [1, 2]
        )

    def test_crop_and_visibility_revisit_hidden_parents(self):
        a = auxiliary(b"porc", frame(x=100, y=0, w=800, h=400))
        v = viewport(a, overrides=((HIDDEN_CLASS, 0), (STRUCTURAL_CLASS, -1)))
        doc = ezvwx.read(
            plan(
                group(segment((10, 20), (100, 20)), cls=HIDDEN_CLASS),
                segment((200, 20), (210, 20), cls=STRUCTURAL_CLASS),
                line(ROOT_OWNER),
                resources=(sheet("A", v),),
            )
        )
        (s,) = doc.sheets
        (vp,) = s.viewports
        self.assertEqual(vp.crop_bounds, (1.0, 0.0, 9.0, 4.0))
        projected = doc.viewport_plan(vp.id)
        self.assertEqual(len(projected.entities), 2)
        self.assertEqual(projected.entities[0].start, (0.1, 0.2))
        self.assertAlmostEqual(projected.entities[1].end[0], 10.10)
        r = to_sheet_ir(doc, s.id)
        self.assertTrue(
            any(d.code == "vwx.viewport_only_geometry" for d in r.diagnostics)
        )
        dxf = reopen(r)
        window = dxf.layout("A").viewports()[-1]
        self.assertAlmostEqual(window.dxf.width, 8.0)
        self.assertAlmostEqual(window.dxf.height, 4.0)
        shown = [
            e.dxf.start.x
            for e in dxf.modelspace()
            if e.dxf.layer not in window.frozen_layers
        ]
        self.assertEqual(shown, [10.0, 100.0])

    def test_non_plan_view_and_invalid_scale_never_project(self):
        doc = ezvwx.read(
            plan(
                segment(), resources=(sheet("A", viewport(view=1), viewport(scale=0)),)
            )
        )
        (s,) = doc.sheets
        (vp,) = s.viewports
        self.assertIsNone(vp.model_to_sheet)
        self.assertTrue(any("scale" in i.message for i in s.issues))
        with self.assertRaises(ValueError):
            doc.viewport_plan(vp.id)
        r = to_sheet_ir(doc, s.id)
        self.assertEqual(r.statistics["status"], "unsupported")
        self.assertEqual(r.statistics["completeness"], "partial")
        self.assertFalse(r.document["entities"])
        self.assertFalse(r.document["layouts"][0]["viewports"][0]["visible"])
        self.assertTrue(any(d.code == "vwx.unavailable_view" for d in r.diagnostics))


class DimensionTests(unittest.TestCase):
    def test_annotation_label_and_native_measurement_in_distinct_frames(self):
        view = viewport(
            auxiliary(b"onna", dimension(display="925", override=True)),
            shift=(500, 300),
        )
        doc = ezvwx.read(plan(line(ROOT_OWNER), resources=(sheet("A", view),)))
        (s,) = doc.sheets
        (vp,) = s.viewports
        (record_,) = doc.dimensions.values()
        self.assertEqual(record_.space, "annotation")
        self.assertEqual(record_.viewport_id, vp.id)
        self.assertEqual(record_.layer_id, s.id)
        self.assertEqual(record_.definition.measurement, 910.0)
        self.assertEqual(record_.definition.text_override, "925")
        self.assertEqual(record_.labels, ["925"])
        self.assertFalse(doc.top_plan().dimensions)
        pl = doc.sheet_plan(s.id)
        (d,) = pl.dimensions
        self.assertEqual(d.id, record_.id)
        self.assertEqual(pl.entities[0].start, (1.0, 2.5))
        self.assertEqual(doc.viewport_plan(vp.id).entities[0].start, (6.0, 5.0))
        r = to_sheet_ir(doc, s.id)
        self.assertEqual(r.statistics["dimensions"], 1)
        dxf = reopen(r)
        (dim,) = dxf.layout("A").query("DIMENSION")
        self.assertEqual(dim.dxf.text, "925")
        self.assertEqual(dim.dxf.actual_measurement, 910.0)
        self.assertAlmostEqual(dim.get_measurement(), 9.1)
        self.assertEqual(
            [e.dxftype() for e in dim.virtual_entities()],
            ["LINE", "HATCH", "LINE", "TEXT"],
        )

    def test_design_dimension_even_when_symbols_expanded(self):
        doc = ezvwx.read(plan(dimension()))
        (item,) = doc.dimensions.values()
        self.assertEqual(item.space, "design")
        (c,) = doc.top_plan().dimensions
        self.assertEqual(c.dimension.start, (100, 200))
        for keep in (True, False):
            result = to_ir(doc, preserve_symbols=keep)
            self.assertEqual(result.statistics["by_kind"], {"DIMENSION": 1})
            (dim,) = reopen(result).modelspace()
            self.assertEqual(dim.get_measurement(), 910.0)
            self.assertEqual(dim.get_geometry_block().block.dxf.flags & 1, 1)
            arrow = dim.get_geometry_block().query("HATCH").first.paths[0].vertices
            self.assertAlmostEqual(arrow[1][0] - arrow[0][0], 317.5)

    def test_ambiguous_marker_does_not_discard_the_other_end(self):
        drawing = dimension()
        drawing.children[0].auxiliary[0][0x57] = 255
        doc = ezvwx.read(plan(drawing))
        markers = doc.top_plan().entities[0].markers
        self.assertEqual(markers.start.visibility_code, 255)
        self.assertIsNone(markers.start.visible)
        self.assertTrue(markers.end.visible)
        result = to_ir(doc)
        self.assertEqual(result.statistics["status"], "partial")
        self.assertIn("vwx.unresolved_markers", [d.code for d in result.diagnostics])
        cache = result.document["tables"]["blocks"]["*D1"]["entities"]
        saved = cache[0]["metadata"]["vwx"]["markers"]
        self.assertEqual(saved[0]["visibility_code"], 255)
        self.assertIsNone(saved[0]["visible"])
        (dim,) = reopen(result).modelspace()
        self.assertEqual(
            [e.dxftype() for e in dim.virtual_entities()], ["LINE", "LINE", "TEXT"]
        )

    def test_double_line_and_open_arrow_in_model_and_annotation(self):
        obj = dimension()
        markers = obj.children[0].auxiliary[0]
        struct.pack_into("<HHBBBBH", markers, 0x50, 0x10C, 1613, 0, 0, 0, 1, 2580)
        struct.pack_into("<HHBBBBH", markers, 0x5A, 0x500, 1638, 25, 1, 2, 1, 0)
        for on_paper in (False, True):
            with self.subTest(paper=on_paper):
                if on_paper:
                    v = viewport(auxiliary(b"onna", obj))
                    doc = ezvwx.read(plan(resources=(sheet("A", v),)))
                    result = to_sheet_ir(doc, doc.sheets[0].id)
                    drawing = reopen(result).layout("A")
                else:
                    result = to_ir(ezvwx.read(plan(obj)))
                    drawing = reopen(result).modelspace()
                self.assertIn("vwx.marker_weight", [d.code for d in result.diagnostics])
                (dim,) = drawing.query("DIMENSION")
                base, a, b, first, second, label = dim.virtual_entities()
                self.assertEqual(label.dxftype(), "TEXT")
                unit = 25.4 / 16384 * (1 if on_paper else 100)
                for tick in (a, b):
                    self.assertAlmostEqual(
                        tick.dxf.start.distance(tick.dxf.end), 1613 * unit
                    )
                    self.assertAlmostEqual(tick.dxf.start.y, tick.dxf.end.y)
                    self.assertAlmostEqual(
                        tick.dxf.start.lerp(tick.dxf.end).x, base.dxf.start.x
                    )
                self.assertAlmostEqual(a.dxf.start.distance(b.dxf.start), 2580 * unit)
                self.assertTrue(a.dxf.start.lerp(b.dxf.end).isclose(base.dxf.start))
                for leg in (first, second):
                    self.assertTrue(leg.dxf.start.isclose(base.dxf.end))
                    dx = leg.dxf.start.x - leg.dxf.end.x
                    self.assertAlmostEqual(dx, 1638 * unit)
                    self.assertAlmostEqual(
                        abs(leg.dxf.end.y - leg.dxf.start.y),
                        dx * math.tan(math.radians(25)),
                    )
                self.assertAlmostEqual(
                    first.dxf.end.lerp(second.dxf.end).y, base.dxf.end.y
                )

    def test_unknown_dimension_preserves_children_and_reports_it(self):
        doc = ezvwx.read(plan(dimension(kind=99)))
        (item,) = doc.dimensions.values()
        self.assertIsNone(item.definition)
        self.assertIn("unsupported", item.error)
        result = to_ir(doc)
        self.assertEqual(result.statistics["completeness"], "partial")
        self.assertEqual(result.statistics["dimensions"], 0)
        self.assertIn("TEXT", result.statistics["by_kind"])
        self.assertTrue(result.diagnostics)
        reopen(result)


class ImageTests(unittest.TestCase):
    def test_embedded_image_pixels_and_sidecar(self):
        doc = ezvwx.read(plan(bitmap(), bitmap()))
        a, b = doc.top_plan().entities
        self.assertIsInstance(a, ezvwx.Image)
        self.assertEqual(a.origin, (20, 30))
        self.assertEqual(a.axis_x, (20, 0))
        self.assertEqual(a.axis_y, (0, 10))
        self.assertEqual(a.pixels, (2, 1))
        self.assertEqual(a.data, b.data)
        self.assertTrue(a.data.startswith(b"\x89PNG"))
        r = to_ir(doc)
        cad2d_ir.validate_ir(r.document, strict_jsonschema=True)
        encoded = r.document["entities"][0]
        self.assertEqual(base64.b64decode(encoded["data"]), a.data)
        with tempfile.TemporaryDirectory() as folder:
            dest = Path(folder, "embedded.dxf")
            write_dxf(r, dest)
            dxf = ezdxf.readfile(dest)
            (image,) = Path(folder).glob("*.png")
            self.assertEqual(image.read_bytes(), a.data)
            for e in dxf.modelspace():
                self.assertEqual(e.image_def.dxf.filename, image.name)
                self.assertEqual(tuple(e.dxf.u_pixel), (10.0, 0.0, 0.0))
                self.assertEqual(tuple(e.dxf.v_pixel), (0.0, 10.0, 0.0))
                self.assertEqual(e.dxf.flags & 8, 8)
            self.assertFalse(dxf.audit().errors)
            image.write_bytes(b"unrelated content")
            with self.assertRaises(FileExistsError):
                write_dxf(r, dest)
            self.assertEqual(image.read_bytes(), b"unrelated content")

    def test_rectangular_and_circular_crop_in_pixel_space(self):
        for crop, n in (
            (frame(x=3, y=-7, w=4, h=4), 5),
            (arc(radius=2, center=(5, -5)), 65),
        ):
            struct.pack_into("<4d", crop, 0x68, -3, 3, -7, 7)
            d = ezvwx.read(plan(bitmap(crop=crop)))
            (im,) = d.top_plan().entities
            self.assertTrue(im.crop_ellipse or im.crop_vertices)
            e = reopen(to_ir(d)).modelspace()[0]
            self.assertEqual(e.dxf.clipping, 1)
            self.assertEqual(len(e.boundary_path), n)
            self.assertTrue(e.boundary_path[0].isclose(e.boundary_path[-1]))
            if n == 65:
                self.assertTrue(e.boundary_path[0].isclose((0.2, 0.0), abs_tol=1e-12))

    def test_bad_image_does_not_hide_neighbor(self):
        node = bitmap()
        node.value[0x19A] ^= 1
        doc = ezvwx.read(plan(node, line(ROOT_OWNER)))
        view = doc.top_plan()
        self.assertEqual(view.status, "partial")
        self.assertEqual(view.skipped_direct_objects, 1)
        self.assertEqual(view.diagnostics[0].type_code, 14)
        self.assertEqual(view.entities[0].kind, "LINE")
