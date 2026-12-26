"""Asymmetric placement controls 14–18 and parametric plan caches."""

import math
import struct
import unittest

from drawing_fixtures import DEFAULT_CLASS, HIDDEN_CLASS, SETTINGS_START, layer, record
from ezdxf.disassemble import recursive_decompose
from plan_fixtures import (
    Node,
    arc,
    definition,
    frame,
    group,
    named,
    placement,
    plan,
    segment,
)
from sheet_fixtures import sheet, viewport
from test_plan_geometry import convert

import ezvwx
from ezvwx.cad2d import to_sheet_ir


def mark(*extra):
    return definition(80, segment(), segment((80, 0), (80, 30)), *extra)


def vertices(lines):
    first, last = lines
    return first.start, first.end, last.end


def tag(name):
    b = record(76, 84)
    b[80:] = name
    return b


def plugin_format(key):
    b = named(47, 0x60 + 136 * 2, key)
    struct.pack_into("<H", b, 0x50, 2)
    struct.pack_into("<H", b, 0x58, 1)
    for pos, code, offset, name in [(0x60, 3, 0, "Width"), (0x60 + 136, 4, 8, "Label")]:
        struct.pack_into("<HH", b, pos, code, offset)
        value = name.encode("utf-16le")
        b[pos + 8 : pos + 8 + len(value)] = value
    return b


def param(key):
    desc = "建具Ａ１".encode("utf-16le")
    b = record(48, 0x56 + 16 + len(desc))
    struct.pack_into("<IHdII", b, 0x50, key, 0, 820.0, len(desc), 16)
    b[-len(desc) :] = desc
    return b


class TestPlacement(unittest.TestCase):
    def close(self, actual, expected):
        for p, q in zip(actual, expected, strict=True):
            self.assertLess(math.dist(p, q), 0.001)

    def test_14_to_16_rotated_mirrored_scaled_and_repeated(self):
        for angle, scale, expected in [
            (0, (1, 1), [(200, 300), (280, 300), (280, 330)]),
            (90, (1, 1), [(200, 300), (200, 380), (170, 380)]),
            (0, (-1, 1), [(200, 300), (120, 300), (120, 330)]),
            (90, (2, -3), [(200, 300), (200, 460), (290, 460)]),
        ]:
            with self.subTest(angle=angle, scale=scale):
                doc = ezvwx.read(
                    plan(
                        placement(angle=angle, scale=scale),
                        placement(at=(0, 0)),
                        resources=[mark(), definition(81, frame())],
                        names={80: "非対称", 81: "未使用"},
                    )
                )
                p = doc.top_plan()
                self.assertEqual(len(doc.symbol_definitions), 2)
                self.assertEqual(len(p.containers), 2)
                ref = p.containers[0]
                self.assertEqual(
                    doc.symbol_definitions[ref.definition_id].name, "非対称"
                )
                self.close(vertices(p.entities[:2]), expected)
                local = doc.top_plan(block_coordinates=True)
                self.assertTrue(local.block_coordinates)
                self.assertFalse(p.block_coordinates)
                self.close(vertices(local.entities[:2]), [(0, 0), (80, 0), (80, 30)])
                item = local.entities[0]
                self.assertEqual(item.path[: item.block_depth], ref.path)
                a, _, b, _ = p.entities
                self.assertEqual(a.id, b.id)
                self.assertNotEqual(a.path, b.path)
                self.assertEqual(a.path, [a.layer_id, ref.id, ref.definition_id, a.id])
                result, dxf = convert(doc)
                self.assertEqual(len(result.document["tables"]["blocks"]), 1)
                self.assertEqual(
                    [e.dxftype() for e in dxf.modelspace()], ["INSERT", "INSERT"]
                )
                lines = list(recursive_decompose(dxf.modelspace()))
                self.assertEqual(len(lines), 4)
                self.close(
                    [
                        lines[0].dxf.start.vec2,
                        lines[0].dxf.end.vec2,
                        lines[1].dxf.end.vec2,
                    ],
                    expected,
                )
                flat, _ = convert(doc, preserve_symbols=False)
                self.assertEqual(len({e["id"] for e in flat.document["entities"]}), 4)
                self.assertEqual(flat.document["tables"]["blocks"], {})

    def test_17_nested_blocks_and_18_hybrid_operands(self):
        solid = Node(record(24, 0x90, class_id=DEFAULT_CLASS), (frame(),))
        parent = definition(81, group(placement(angle=90)))
        doc = ezvwx.read(
            plan(
                placement(81, at=(500, 50)),
                resources=[mark(solid), parent],
                export=True,
            )
        )
        p = doc.top_plan()
        self.assertEqual(p.non_plan_count, 1)
        self.close(vertices(p.entities), [(700, 350), (700, 430), (670, 430)])
        result, dxf = convert(doc)
        self.assertEqual(len(result.document["tables"]["blocks"]), 2)
        first, last = recursive_decompose(dxf.modelspace())
        self.close(
            [first.dxf.start.vec2, first.dxf.end.vec2, last.dxf.end.vec2],
            vertices(p.entities),
        )

    def test_document_origin_is_applied_once_to_model_space(self):
        parent = definition(81, group(placement(angle=90)))
        for export in (False, True):
            buf = bytearray(
                plan(
                    placement(81, at=(500, 50)),
                    segment(),
                    resources=[mark(), parent],
                    export=export,
                )
            )
            struct.pack_into("<2d", buf, SETTINGS_START + 0x882, -170, 923)
            d = ezvwx.read(bytes(buf))
            self.assertEqual(d.user_origin, (923, -170))
            p = d.top_plan(origin="user")
            self.assertEqual(p.origin, "user")
            expected = [(-223, 520), (-223, 600), (-253, 600)]
            self.close(vertices(p.entities[:2]), expected)
            self.assertEqual(p.entities[2].start, (-923, 170))
            inside = d.top_plan(origin="user", block_coordinates=True)
            self.assertEqual(inside.containers[0].block_transform[-2:], (-423, 220))
            self.assertEqual(inside.containers[1].block_transform[-2:], (0, 0))
            self.assertEqual(inside.containers[2].block_transform[-2:], (200, 300))
            self.close(vertices(inside.entities[:2]), [(0, 0), (80, 0), (80, 30)])
            for blocks in (True, False):
                result, dxf = convert(d, origin="user", preserve_symbols=blocks)
                metadata = result.document["header"]["metadata"]["vwx"]
                self.assertEqual(metadata["origin"], "user")
                self.assertEqual(metadata["user_origin"], [923, -170])
                a, b, c = recursive_decompose(dxf.modelspace())
                self.close([a.dxf.start.vec2, a.dxf.end.vec2, b.dxf.end.vec2], expected)
                self.assertEqual(c.dxf.start.vec2, (-923, 170))
            self.assertEqual(d.top_plan().entities[2].start, (0, 0))
            with self.assertRaises(ValueError):
                d.top_plan(origin="sheet")
            struct.pack_into("<d", buf, SETTINGS_START + 0x882, math.nan)
            with self.assertRaisesRegex(ezvwx.InspectionError, "origin"):
                ezvwx.read(bytes(buf))

    def test_shear_is_baked_only_into_the_affected_placement(self):
        skew = placement()
        struct.pack_into("<d", skew, 0x96 + 24, 0.5)
        parent = definition(81, skew, placement(at=(0, 0)))
        doc = ezvwx.read(plan(placement(81, at=(500, 50)), resources=[mark(), parent]))
        p = doc.top_plan()
        self.assertEqual([c.can_insert for c in p.containers], [True, False, True])
        self.close(vertices(p.entities[:2]), [(700, 350), (780, 350), (795, 380)])
        block = doc.top_plan(block_coordinates=True)
        self.close(vertices(block.entities[:2]), [(200, 300), (280, 300), (295, 330)])
        result, dxf = convert(doc)
        self.assertIn("vwx.flattened_symbol", {d.code for d in result.diagnostics})
        self.assertEqual(result.statistics["blocks"], 2)
        exploded = list(recursive_decompose(dxf.modelspace()))
        self.assertEqual(len(exploded), 4)
        for actual, expected in zip(exploded, p.entities, strict=True):
            self.close(
                [actual.dxf.start.vec2, actual.dxf.end.vec2],
                [expected.start, expected.end],
            )

    def test_cycle_missing_definition_tilt_and_duplicate_keys(self):
        cycle = definition(80, segment(), placement(80))
        bad = placement()
        struct.pack_into("<d", bad, 0x96 + 16, 1)
        doc = ezvwx.read(plan(placement(), placement(500), bad, resources=[cycle]))
        p = doc.top_plan()
        self.assertEqual(
            {d.code for d in p.diagnostics},
            {"unresolved_symbol", "symbol_cycle", "invalid_placement"},
        )
        self.assertEqual(len(p.entities), 1)
        result, dxf = convert(doc)
        self.assertEqual(result.statistics["skipped_direct_objects"], 2)
        self.assertEqual(len(dxf.modelspace()), 1)
        self.assertEqual(dxf.modelspace()[0].dxftype(), "LINE")
        duplicate = ezvwx.read(plan(placement(), resources=[mark(), mark()])).top_plan()
        self.assertEqual(duplicate.diagnostics[0].code, "unresolved_symbol")
        self.assertEqual(duplicate.status, "unsupported")

    def test_anisotropic_circle_is_an_ellipse_and_reflection_reverses_arc(self):
        doc = ezvwx.read(
            plan(
                placement(scale=(2, -3)),
                placement(scale=(-1, 1)),
                resources=[definition(80, arc(350, 40))],
            )
        )
        result, dxf = convert(doc, preserve_symbols=False)
        ellipse, mirror = result.document["entities"]
        self.assertEqual(ellipse["kind"], "ELLIPSE")
        self.assertAlmostEqual(ellipse["ratio"], 2 / 3)
        self.assertFalse(ellipse["ccw"])
        self.assertFalse(mirror["ccw"])
        self.assertAlmostEqual(mirror["start_angle"], 190.0)
        saved = dxf.modelspace()[0]
        source = doc.top_plan().entities[0]
        rad = math.radians(source.start_deg)
        expected = [
            source.center[i]
            + source.axis_x[i] * math.cos(rad)
            + source.axis_y[i] * math.sin(rad)
            for i in range(2)
        ]
        self.close([saved.end_point.vec2], [expected])

    def test_hidden_definition_class_and_auxiliary_preview_never_draw(self):
        aux = group(frame())
        d = ezvwx.read(
            plan(
                Node(placement(), None, (aux,)),
                resources=[definition(80, segment(), group(frame(), cls=HIDDEN_CLASS))],
            )
        )
        p = d.top_plan()
        self.assertEqual([e.kind for e in p.entities], ["LINE"])
        self.assertEqual(p.hidden_count, 1)

    def test_wall_components_and_plugin_in_wall_using_only_saved_output(self):
        b = record(68, 0x100, class_id=DEFAULT_CLASS)
        struct.pack_into("<4d", b, 0x9E, 0.0, 0.0, 0.0, 2000.0)
        struct.pack_into("<3d", b, 0xBF, 130.0, 2500.0, 0.0)
        struct.pack_into("<I", b, 0xF7, 93)
        comp = record(69, 0x52 + 284 * 3)
        struct.pack_into("<H", comp, 0x50, 3)
        for j, (name, left, right) in enumerate(
            [("石膏", 65.0, 52.5), ("軸組", 52.5, -52.5), ("石膏", -52.5, -65.0)]
        ):
            pos = 0x52 + j * 284
            n = name.encode("utf-16le")
            comp[pos : pos + len(n)] = n
            struct.pack_into("<I", comp, pos + 0x86, DEFAULT_CLASS)
            struct.pack_into("<dd", comp, pos + 0x8E, left, right)
        door = Node(
            placement(plugin=True, at=(820, 0), angle=90), (segment(),), (param(91),)
        )
        wall = Node(b, (segment((0, 65), (2000, 65)), door), (comp,))
        doc = ezvwx.read(
            plan(wall, resources=[plugin_format(91)], names={91: "Door", 93: "木造"})
        )
        p = doc.top_plan()
        outer, inside = p.containers
        self.assertEqual((outer.kind, outer.name), ("WALL", "木造"))
        self.assertEqual(outer.wall.end, (2000.0, 0.0))
        self.assertEqual(
            [c.thickness for c in outer.wall.components], [12.5, 105.0, 12.5]
        )
        self.assertEqual(outer.wall.components[1].name, "軸組")
        self.assertEqual(inside.name, "Door")
        self.assertEqual(inside.parent_id, outer.id)
        self.assertEqual(p.entities[1].end, (820.0, 80.0))
        r = doc.record(inside.parameter_record_id)
        self.assertTrue(r.parametric)
        self.assertEqual(
            [(f.name, f.value) for f in r.fields],
            [("Width", 820.0), ("Label", "建具Ａ１")],
        )
        with self.assertRaises(KeyError):
            doc.record(outer.id)
        result, _ = convert(doc)
        wall_meta, door_meta = result.document["header"]["metadata"]["vwx"][
            "containers"
        ]
        self.assertEqual(wall_meta["wall"]["thickness"], 130.0)
        self.assertEqual(door_meta["record_ids"], [r.id])

    def test_editable_marionette_geometry_and_node_network_are_not_placements(self):
        items = (
            group(segment(), auxiliary=(tag(b"gorp"),)),
            group(group(placement(80)), auxiliary=(tag(b"gtap"),)),
            placement(81, at=(10, 20)),
        )
        plugin = Node(placement(plugin=True, at=(20, 5)), items, (param(91),))
        doc = ezvwx.read(
            plan(
                plugin,
                resources=[plugin_format(91), mark(), definition(81, frame())],
                names={91: "MarionetteObject3D"},
            )
        )
        p = doc.top_plan()
        self.assertEqual(p.containers[0].excluded_ids, p.containers[0].child_ids[:2])
        self.assertEqual(p.entities[0].vertices[-1].point, (30.0, 25.0))
        self.assertEqual(len(p.entities), 1)


def layer_link(key, flags=0):
    b = record(29, 0xF6, class_id=DEFAULT_CLASS)
    struct.pack_into("<12dIH", b, 0x8C, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, key, flags)
    return b


def linked_layer(key, *children):
    b = layer("Source", visibility=-1)
    struct.pack_into("<I", b, 0x1A, key)
    return Node(b, children)


def design_viewport(*, visibility=0, flags=0xC0):
    settings = record(76, 0x72 + 16)
    settings[0x50:0x54] = b"TVLD"
    struct.pack_into("<HH4s", settings, 0x5A, 1, 1, b"pvld")
    struct.pack_into("<IhHIhH", settings, 0x72, 82, 0, 1, HIDDEN_CLASS, visibility, 1)
    plug = placement(plugin=True, at=(100, 200))
    struct.pack_into("<d", plug, 0xF0, -1.0)
    return Node(plug, (layer_link(82, flags),), (param(91), settings))


class LayerLinkTests(unittest.TestCase):
    def test_nested_link_and_annotation_classes(self):
        src = linked_layer(
            82, segment((0, 10), (10, 10)), segment((0, 20), (10, 20), cls=HIDDEN_CLASS)
        )
        paper = sheet("A", viewport(overrides=((HIDDEN_CLASS, -1),)))
        doc = ezvwx.read(
            plan(
                design_viewport(),
                segment(cls=HIDDEN_CLASS),
                resources=(plugin_format(91), src, paper),
                names={91: "NNA_DesignLayerViewport"},
            )
        )
        (settings,) = doc.design_viewports.values()
        model = doc.top_plan()
        self.assertEqual(
            [(p.start, p.end) for p in model.entities],
            [((100, 210), (90, 210)), ((100, 220), (90, 220))],
        )
        plug, link = model.containers
        self.assertEqual(
            (plug.id, link.kind, link.link_flags), (settings.id, "LAYER_LINK", 0xC0)
        )
        self.assertEqual(settings.link_ids, [link.id])
        self.assertEqual(settings.layers[0].layer_id, link.linked_layer_id)
        self.assertEqual(link.linked_layer_id, doc.design_layers[0].id)
        self.assertEqual(
            model.entities[0].path[:-1],
            [doc.design_layers[1].id, plug.id, link.id, link.linked_layer_id],
        )
        self.assertEqual(model.hidden_count, 1)
        (vp,) = doc.viewports.values()
        window = doc.viewport_plan(vp.id)
        self.assertEqual(len(window.entities), 1)
        self.assertEqual(window.entities[0].start, (1.0, 2.1))
        self.assertIn("layer_link_visibility", [d.code for d in window.diagnostics])
        result = to_sheet_ir(doc, doc.sheets[0].id)
        self.assertEqual(result.statistics["status"], "partial")
        (ir_view,) = result.document["layouts"][0]["viewports"]
        self.assertEqual(
            [
                e["layer"] in ir_view["frozen_layers"]
                for e in result.document["entities"]
            ],
            [False, True],
        )

    def test_nested_class_precedence_requires_known_options(self):
        # The sheet hides the class that the placed unit explicitly shows.
        # Unknown option combinations and ambiguous directories stay conservative.
        for flags, count, preference, visible in (
            (0x1C88315D, 1, True, 2),
            (0x1888315D, 1, False, 1),
            (0x1C88315C, 1, None, 1),
            (0x1C88315D, 2, None, 1),
        ):
            with self.subTest(flags=flags, count=count):
                settings = record(76, 0x90)
                struct.pack_into("<4sH4s", settings, 0x50, b"TDMD", 5, b"ndpv")
                struct.pack_into(
                    "<HIHIHI", settings, 0x5A, 6, len(settings) - 0x66, 1, 42, 3, 48
                )
                struct.pack_into("<HIHI", settings, 0x84, 2, 0x10883159, 2, flags)
                paper = sheet(
                    "A",
                    viewport(
                        *(settings[:] for _ in range(count)),
                        overrides=((HIDDEN_CLASS, -1),),
                    ),
                )
                src = linked_layer(82, segment(), segment(cls=HIDDEN_CLASS))
                doc = ezvwx.read(
                    plan(
                        design_viewport(),
                        segment(cls=HIDDEN_CLASS),
                        resources=(plugin_format(91), src, paper),
                        names={91: "NNA_DesignLayerViewport"},
                    )
                )
                (vp,) = doc.viewports.values()
                self.assertIs(vp.use_embedded_classes, preference)
                plan_in_sheet = doc.viewport_plan(vp.id)
                self.assertEqual(len(plan_in_sheet.entities), visible)
                self.assertIn(
                    "layer_link_visibility", [d.code for d in plan_in_sheet.diagnostics]
                )
                self.assertEqual(len(doc.top_plan().entities), 2)

    def test_repeated_layer_only_collapses_identical_nested_placements(self):
        # Direct unit and wall references overlap. The wall itself references
        # that same unit. A separate host is still a separate occurrence.
        def host():
            settings = record(76, 0x72 + 16)
            settings[0x50:0x54] = b"TVLD"
            struct.pack_into("<HH4s", settings, 0x5A, 2, 0, b"pvld")
            struct.pack_into("<IhHIhH", settings, 0x72, 82, 0, 1, 83, 0, 1)
            return Node(
                placement(plugin=True),
                (layer_link(82, 0xC0), layer_link(83, 0xC0)),
                (param(91), settings),
            )

        for reflected, gray, repeated in (
            (False, False, True),
            (True, False, False),
            (False, True, False),
        ):
            with self.subTest(reflected=reflected, gray=gray):
                nested = design_viewport()
                struct.pack_into("<d", nested.value, 0xF0, -1 if reflected else 1)
                struct.pack_into("<dd", nested.value, 0x138, 0, 0)
                struct.pack_into("<h", nested.auxiliary[1], 0x76, 2 if gray else 0)
                src = linked_layer(82, segment())
                wall = linked_layer(83, nested, segment())
                doc = ezvwx.read(
                    plan(
                        host(),
                        host(),
                        resources=(plugin_format(91), src, wall),
                        names={91: "NNA_DesignLayerViewport"},
                    )
                )
                model = doc.top_plan()
                links = [c for c in model.containers if c.kind == "LAYER_LINK"]
                self.assertEqual(len(links), 6)
                self.assertEqual(len(model.entities), 4 if repeated else 6)
                for a, b in [(0, 2), (3, 5)]:
                    self.assertEqual(
                        links[b].duplicate_of, links[a].id if repeated else None
                    )
                self.assertEqual(
                    sum(
                        d.count
                        for d in model.diagnostics
                        if d.code == "repeated_layer_link"
                    ),
                    2 if repeated else 0,
                )

    def test_layer_links_are_local_and_cycle_checked(self):
        doc = ezvwx.read(
            plan(
                layer_link(82), resources=(linked_layer(82, layer_link(0), segment()),)
            )
        )
        p = doc.top_plan()
        self.assertEqual(len(p.entities), 1)
        self.assertEqual(p.diagnostics[0].code, "layer_link_cycle")
        self.assertEqual(p.status, "partial")
        self.assertEqual(p.entities[0].layer_id, doc.design_layers[1].id)
        for link in (layer_link(82), layer_link(82, 0xC0), layer_link(9999)):
            broken = ezvwx.read(
                plan(
                    link,
                    segment(),
                    resources=(
                        linked_layer(82, segment()),
                        linked_layer(82, segment()),
                    ),
                )
            )
            p = broken.top_plan()
            self.assertEqual(len(p.entities), 1)
            self.assertEqual(p.diagnostics[0].code, "unresolved_layer_link")

    def test_bad_design_layer_settings_never_reveal_hidden_geometry(self):
        for case in ("bad_flags", "truncated", "invalid_owner", "tilted"):
            with self.subTest(case=case):
                v = design_viewport(flags=0xF6 if case == "bad_flags" else 0xC0)
                if case == "truncated":
                    struct.pack_into("<H", v.auxiliary[1], 0x5A, 65535)
                if case == "tilted":
                    struct.pack_into("<d", v.children[0], 0x9C, 0.5)
                src = linked_layer(82, segment())
                doc = ezvwx.read(
                    plan(
                        v,
                        segment(),
                        resources=(plugin_format(91), src),
                        names={
                            91: "Door"
                            if case == "invalid_owner"
                            else "NNA_DesignLayerViewport"
                        },
                    )
                )
                p = doc.top_plan()
                self.assertEqual(len(p.entities), 1)
                self.assertIn("unresolved_layer_link", [d.code for d in p.diagnostics])
