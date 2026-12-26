"""Class inheritance, palette colors, line weights, hatches and opacity."""

import struct
import unittest

from drawing_fixtures import record, tables
from plan_fixtures import definition, frame, label, named, placement, plan, segment
from test_plan_geometry import convert

import ezvwx


def palette():
    b = record(76, 0xA2)
    b[0x50:0x5C] = b"TDMD\x05\x00NDCD\x0a\x00"
    names = "赤\0青\0".encode("utf-16le")
    parts = [
        (8, struct.pack("<I", 2)),
        (8, struct.pack("<2f", 0, 1)),
        (8, struct.pack("<2f", 1, 1)),
        (8, struct.pack("<2f", 1, 0)),
        (8, struct.pack("<2f", 0, 0)),
        (1, b"\1\1"),
        (8, struct.pack("<2I", 0, 4)),
        (8, struct.pack("<2I", 4, 4)),
        (8, struct.pack("<I", len(names))),
        (1, names),
    ]
    for i, (kind, value) in enumerate(parts):
        struct.pack_into("<HI", b, 0x60 + i * 6, i + 1, len(b) - 0x60)
        b.extend(struct.pack("<HI", kind, len(value) if kind == 1 else len(value) // 4))
        b.extend(value)
    struct.pack_into("<I", b, 0x5C, len(b) - 0x66)
    struct.pack_into("<Q", b, 0, len(b))
    return b


def styles():
    catalog = tables()
    # Class defaults override the red local pen and the solid fill.
    cls = catalog[1]
    struct.pack_into("<H", cls, 0x56, 1)
    struct.pack_into("<iB", cls, 0x5A, -9, 10)
    struct.pack_into("<i", cls, 0x60, -18)
    cls[0x65:0x67] = bytes([80, 60])
    dashed = named(96, 354, 9)
    dashed[0x60:0x62] = bytes([1, 2])
    struct.pack_into("<dd", dashed, 0x6A, 0.1, 0.15)
    hatch = named(66, 0x58 + 120, 18)
    hatch[0x51] = 8
    struct.pack_into("<HH", hatch, 0x54, 0, 2)
    for i, (y, x) in enumerate([(0, 1), (1, 0)]):
        struct.pack_into(
            "<7dHBB",
            hatch,
            0x58 + i * 60,
            0,
            0,
            y,
            x,
            0.25 * x,
            0.25 * y,
            0.75,
            i,
            2,
            0,
        )
    return catalog, [palette(), dashed, hatch]


class TestAppearance(unittest.TestCase):
    def test_mtext_run_colors_respect_the_class_pen(self):
        catalog, resources = styles()
        t = label("赤青", styles=((0, 0, 4), (0, 0, 4)), runs=((0, 0), (1, 1)))
        for i in range(2):
            struct.pack_into("<H", t, 0x108 + 38 * i + 20, i)
        inherited = bytearray(t)
        inherited[0x24] = 0x10
        doc = ezvwx.read(plan(t, inherited, catalog=catalog, resources=resources))
        result, dxf = convert(doc)
        local, by_class = result.document["entities"]
        self.assertEqual(local["text"], r"{\c255;赤}{\c16711680;青}")
        self.assertEqual((by_class["text"], by_class["color"]), ("赤青", "#0000FF"))
        self.assertEqual([m.plain_text() for m in dxf.modelspace()], ["赤青", "赤青"])

    def test_05_switch_only_the_color_source(self):
        catalog, resources = styles()
        plain = segment()
        plain[0x5A] = 1
        inherited = bytearray(plain)
        inherited[0x24] = 0x10
        inherited[0x5A] = 0
        d = ezvwx.read(plan(plain, inherited, catalog=catalog, resources=resources))
        one, two = d.top_plan().entities
        self.assertEqual(one.attributes.effective, two.attributes.effective)
        self.assertEqual(one.attributes.by_class, 0)
        self.assertEqual(two.attributes.by_class, 16)
        self.assertEqual(two.attributes.local.pen_fore, 0)
        self.assertEqual(d.colors[0].name, "赤")
        self.assertEqual(d.colors[1].rgb, (0, 0, 255))
        result, _ = convert(d)
        self.assertEqual(
            [x["color"] for x in result.document["entities"]], ["#0000FF"] * 2
        )

    def test_class_hatch_levels_and_pen_opacity_survive_inside_a_block(self):
        catalog, resources = styles()
        rect = frame()
        struct.pack_into("<H", rect, 0x24, 0x3F8)
        rect[0x64] = 1
        resources.append(definition(80, rect))
        d = ezvwx.read(
            plan(
                placement(),
                resources=resources,
                names={9: "破線", 18: "格子"},
                catalog=catalog,
            )
        )
        self.assertEqual(d.classes[0].style.line_weight_mils, 10)
        self.assertEqual(d.hatches[18].name, "格子")
        self.assertEqual(len(d.hatches[18].lines), 2)
        self.assertEqual(d.line_types[9].name, "破線")
        (obj,) = d.top_plan().entities
        attr = obj.attributes
        self.assertEqual(attr.unresolved, 0)
        self.assertEqual((attr.effective.fill_id, attr.local.fill_pattern), (18, 1))
        result, dxf = convert(d)
        ir = result.document
        (block,) = ir["tables"]["blocks"].values()
        red, blue, outline = block["entities"]
        self.assertEqual(
            [red["color"], blue["color"], outline["color"]],
            ["#FF0000CC", "#0000FFCC", "#0000FF99"],
        )
        self.assertAlmostEqual(outline["lineweight_mm"], 0.254)
        self.assertAlmostEqual(
            ir["tables"]["linetypes"][outline["linetype"]]["pattern_mm"][1], -1.27
        )
        self.assertEqual(outline["linetype_scale"], 100)
        self.assertEqual(red["kind"], "HATCH")
        self.assertFalse(red["solid"])
        self.assertEqual(red["pattern_lines"][0]["offset"], [0.0, 6.35])
        self.assertAlmostEqual(red["pattern_lines"][0]["dashes"][0], 19.05)
        self.assertEqual(blue["pattern_lines"][0]["angle"], 90)
        hatch1, hatch2, border = dxf.blocks[dxf.modelspace()[0].dxf.name]
        self.assertAlmostEqual(hatch1.transparency, 0.2)
        self.assertAlmostEqual(hatch2.transparency, 0.2)
        self.assertAlmostEqual(border.transparency, 0.4)
        self.assertEqual(border.dxf.linetype, outline["linetype"])
        self.assertEqual(len(hatch1.pattern.lines), 1)

    def test_unresolved_patterns_keep_references_and_report_a_partial_conversion(self):
        b = frame()
        struct.pack_into("<i", b, 0x50, -44)
        struct.pack_into("<i", b, 0x64, -51)
        d = ezvwx.read(plan(b, resources=[named(120, 0x90, 51)]))
        result, _ = convert(d)
        self.assertEqual(result.statistics["status"], "partial")
        self.assertEqual(
            {i.code for i in result.diagnostics},
            {"vwx.missing_linetype", "vwx.gradient_fill"},
        )
        e = result.document["entities"][0]
        self.assertEqual(
            e["metadata"]["vwx"]["attributes"]["effective"]["fill_pattern"], -51
        )
