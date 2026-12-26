"""Known model coordinates through the VWX reader, strict IR and AC1024."""

import io
import math
import unittest

import ezdxf
from cad2d_ir import validate_ir
from plan_fixtures import arc, frame, group, label, plan, polygon, segment

import ezvwx
from ezvwx.cad2d import FontOverride, to_dxf_text, to_ir


def convert(doc, **kwargs):
    result = to_ir(doc, **kwargs)
    validate_ir(result.document, strict_jsonschema=True)
    output = to_dxf_text(result)
    dxf = ezdxf.read(io.StringIO(output.dxf_text))
    audit = dxf.audit()
    if audit.errors or audit.fixes:
        raise ValueError([e.message for e in audit.errors + audit.fixes])
    return result, dxf


class TestPlan(unittest.TestCase):
    def test_06_to_10_closed_rectangle_circle_arc_polygon_and_open_fillet(self):
        points = [(0, 0), (90, 0), (65, 50), (0, 20)]
        doc = ezvwx.read(
            plan(
                frame(),
                arc(),
                arc(350, 40),
                polygon(points),
                polygon(
                    [(0, 0), (100, 0), (100, 100)],
                    False,
                    [(True, 0, 0), (True, 3, 20), (False, 0, 0)],
                ),
            )
        )
        view = doc.top_plan()
        self.assertEqual(view.status, "ok")
        r, c, a, p, f = view.entities
        self.assertEqual(
            [e.kind for e in view.entities],
            ["LWPOLYLINE", "CIRCLE", "ARC", "LWPOLYLINE", "LWPOLYLINE"],
        )
        corners = [v.point for v in r.vertices]
        self.assertEqual(corners, [(0, 125), (370, 125), (370, 0), (0, 0)])
        self.assertEqual(abs(ezdxf.math.area(corners)), 46250)
        self.assertTrue(r.closed)
        self.assertEqual(c.center, (230.0, 170.0))
        self.assertAlmostEqual(c.radius, 75)
        self.assertEqual((a.start_angle, a.sweep_angle), (350, 40))
        self.assertEqual([v.point for v in p.vertices], points)
        self.assertTrue(p.closed)
        self.assertFalse(f.closed)
        self.assertEqual(
            [(x.kind, x.radius) for x in f.controls], [(0, 0), (3, 20), (0, 0)]
        )
        self.assertAlmostEqual(f.vertices[1].point[0], 80)
        self.assertAlmostEqual(f.vertices[2].point[1], 20)
        self.assertAlmostEqual(f.vertices[1].bulge, math.tan(math.pi / 8))
        _, dxf = convert(doc)
        rectangle, circle, directed, poly, fillet = dxf.modelspace()
        self.assertTrue(rectangle.closed)
        self.assertEqual(circle.dxf.radius, 75)
        self.assertEqual((directed.dxf.start_angle, directed.dxf.end_angle), (350, 30))
        self.assertTrue(poly.closed)
        self.assertFalse(fillet.closed)
        self.assertAlmostEqual(fillet.get_points("b")[1][0], math.tan(math.pi / 8))

    def test_rotation_oval_rounded_rectangle_and_clockwise_arc(self):
        doc = ezvwx.read(
            plan(
                frame(4, 10, 20, 10, 30, 90),
                frame(13, w=100, h=40, diameters=(20, 20)),
                arc(15, -40),
            )
        )
        result, cyclic = convert(doc)
        oval, rounded, clockwise = result.document["entities"]
        self.assertEqual(oval["kind"], "ELLIPSE")
        self.assertAlmostEqual(oval["ratio"], 1 / 3)
        self.assertAlmostEqual(oval["center"][0], -5)
        self.assertAlmostEqual(oval["center"][1], 25)
        self.assertAlmostEqual(abs(oval["major_axis"][0]), 15)
        self.assertEqual(sum(len(v) == 3 for v in rounded["vertices"]), 4)
        self.assertEqual(clockwise["start_angle"], 15.0)
        self.assertFalse(clockwise["ccw"])
        arc_dxf = cyclic.modelspace()[-1]
        self.assertEqual(arc_dxf.dxf.start_angle, 335)
        self.assertEqual(arc_dxf.dxf.end_angle, 15)

    def test_hidden_segments_do_not_create_an_unwanted_closing_edge(self):
        pts = [(0, 0), (8, 0), (8, 5), (0, 5)]
        shape = polygon(
            pts, True, [(False, 0, 0), (True, 0, 0), (False, 0, 0), (True, 0, 0)]
        )
        shape[0x64] = 1
        result, dxf = convert(ezvwx.read(plan(shape)))
        fill, right, left = result.document["entities"]
        self.assertEqual(fill["kind"], "HATCH")
        self.assertEqual(fill["loops"][0]["vertices"], [list(p) for p in pts])
        self.assertEqual(right["vertices"], [[8, 0], [8, 5]])
        self.assertEqual(left["vertices"], [[0, 5], [0, 0]])
        self.assertFalse(left["closed"] or right["closed"])
        # A path with thousands of gaps stores its control array only once.
        self.assertEqual(len(right["metadata"]["vwx"]["controls"]), 4)
        for item in (left, fill):
            self.assertNotIn("controls", item["metadata"]["vwx"])
            self.assertEqual(item["metadata"]["vwx"]["path_entity_id"], right["id"])
        self.assertEqual(len(dxf.modelspace()), 3)

    def test_12_text_with_wrap_runs_tab_and_escaped_characters(self):
        raw = "建𠮷A\tB\r\n北\\{側}"
        # 建, 𠮷, A, tab, B use six code units, then two for CRLF.
        t = label(
            raw, lines=(0, 3, 8), styles=((0, 0, 4), (0, 7, 6)), runs=((0, 0), (8, 1))
        )
        doc = ezvwx.read(plan(t))
        (saved,) = doc.top_plan().entities
        self.assertEqual(saved.kind, "MTEXT")
        self.assertEqual(saved.text, raw)
        self.assertEqual(saved.soft_wraps, [3])
        self.assertEqual(saved.line_starts, [0, 3, 8])
        self.assertEqual(saved.width, 200)
        self.assertEqual(saved.box_height, 18)
        self.assertEqual(saved.runs[1].start, 8)
        self.assertEqual(len(saved.advances), len(raw.encode("utf-16le")) // 2)
        result, dxf = convert(doc)
        (data,) = result.document["entities"]
        self.assertEqual(data["metadata"]["vwx"]["text"], raw)
        self.assertEqual(data["text"].count(r"\P"), 2)
        self.assertIn(r"\H1.5x;", data["text"])
        self.assertIn("|b1|i1;", data["text"])
        self.assertIn(r"\L", data["text"])
        (text,) = dxf.modelspace()
        self.assertEqual(text.dxftype(), "MTEXT")
        self.assertIn("\t", text.text)
        self.assertEqual(text.plain_text(), "建𠮷\nA\tB\n北\\{側}")

    def test_font_override_preserves_source_and_styles_across_runs(self):
        t = label("AB", styles=((0, 0, 4), (0, 1, 6)), runs=((0, 0), (1, 1)))
        doc = ezvwx.read(plan(t))
        source = "ＭＳ ゴシック"
        overrides = {source: FontOverride("TakaoPGothic", 0.75)}
        result, dxf = convert(doc, font_overrides=overrides)
        (entity,) = result.document["entities"]
        meta = entity["metadata"]["vwx"]
        self.assertEqual(
            (meta["font_name"], meta["height"], meta["box_height"]), (source, 4, 6)
        )
        self.assertEqual(entity["height"], 3)
        self.assertEqual(entity["text"], r"A{\fTakaoPGothic|b1|i0;\H1.5x;B}")
        (text,) = dxf.modelspace()
        self.assertEqual(text.dxf.char_height, 3)
        self.assertEqual(text.plain_text(), "AB")
        self.assertEqual(dxf.styles.get(text.dxf.style).dxf.font, "TakaoPGothic.ttf")
        (original,) = to_ir(doc).document["entities"]
        self.assertEqual(original["height"], 4)
        self.assertIn(source, original["text"])
        for bad in ("", "A;B", "A|b1", "A\rB"):
            with self.assertRaises(ValueError):
                FontOverride(bad)
        for ratio in (0, -1, math.inf, math.nan):
            with self.assertRaises(ValueError):
                FontOverride("A", ratio)

    def test_13_group_and_diagnostics_distinguish_nested_failures(self):
        child = segment((100, 200), (1010, 200))
        broken = frame()
        broken[0x9C:0xAC] = bytes(16)
        doc = ezvwx.read(plan(group(child, broken)))
        p = doc.top_plan()
        self.assertEqual(p.status, "partial")
        self.assertEqual(len(p.objects), 1)
        self.assertEqual(p.skipped_direct_objects, 0)
        self.assertEqual(p.diagnostics[0].path[:2], p.containers[0].path)
        result, dxf = convert(doc)
        self.assertEqual(result.statistics["skipped_direct_objects"], 0)
        self.assertEqual(
            len(result.document["header"]["metadata"]["vwx"]["containers"]), 1
        )
        (line,) = dxf.modelspace()
        self.assertEqual(line.dxf.start.distance(line.dxf.end), 910.0)
