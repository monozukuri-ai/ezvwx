import hashlib
import io
import tempfile
import unittest
from pathlib import Path

from drawing_fixtures import DEFAULT_CLASS, HIDDEN_CLASS, STRUCTURAL_CLASS, drawing

import ezvwx


class TestDocument(unittest.TestCase):
    def test_three_argument_top_plan_preserves_legacy_construction(self):
        for case, status, skipped in (
            ("00", "empty", 0),
            ("01", "ok", 0),
            ("scope", "partial", 4),
        ):
            with self.subTest(case=case):
                current = ezvwx.read(drawing(case)).top_plan()
                plan = ezvwx.TopPlan(
                    current.entities, current.diagnostics, current.layer_ids
                )
                self.assertEqual(plan.entities, current.entities)
                self.assertEqual(plan.status, status)
                self.assertEqual(plan.skipped_direct_objects, skipped)
                self.assertEqual(plan.origin, "internal")

    def test_empty_design_layers_and_unused_classes_survive_readfile(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "空図面.vwx"
            path.write_bytes(drawing("00"))
            doc = ezvwx.readfile(path)
        self.assertEqual([layer.name for layer in doc.design_layers], ["平面", "別階"])
        self.assertEqual({c.name for c in doc.classes}, {"基準", "構造", "非表示"})
        self.assertEqual(len(doc.top_plan().entities), 0)
        self.assertEqual(len(doc.top_plan().diagnostics), 0)

    def test_independent_class_layer_and_display_unit_changes(self):
        for case, layer_name, class_id, unit_name, units_per_inch in (
            ("01", "平面", DEFAULT_CLASS, "ミリメートル", 25.4),
            ("02", "平面", STRUCTURAL_CLASS, "ミリメートル", 25.4),
            ("03", "別階", DEFAULT_CLASS, "ミリメートル", 25.4),
            ("04", "平面", DEFAULT_CLASS, "inch", 1.0),
        ):
            with self.subTest(case=case):
                doc = ezvwx.read(drawing(case))
                (entity,) = doc.top_plan().entities
                layer_id = next(
                    layer.id for layer in doc.design_layers if layer.name == layer_name
                )
                self.assertEqual(entity.kind, "LINE")
                self.assertEqual(
                    (entity.layer_id, entity.class_id), (layer_id, class_id)
                )
                self.assertEqual(tuple(entity.start), (100.0, 200.0))
                self.assertEqual(tuple(entity.end), (1010.0, 200.0))
                self.assertEqual(
                    (doc.units.name, doc.units.units_per_inch),
                    (unit_name, units_per_inch),
                )

    def test_japanese_text_position_and_font_slot(self):
        doc = ezvwx.read(drawing("11"))
        (entity,) = doc.top_plan().entities
        self.assertEqual((entity.kind, entity.text), ("TEXT", "建具Ａ１"))
        self.assertEqual(tuple(entity.insert), (100, 220))
        self.assertEqual(entity.font_name, "ＭＳ ゴシック")
        self.assertEqual(entity.height, 3.5)
        self.assertAlmostEqual(entity.rotation, 30.0)
        self.assertEqual((entity.halign, entity.valign), ("center", "top"))

    def test_group_children_respect_selection_and_visibility(self):
        doc = ezvwx.read(drawing("scope"))
        self.assertEqual([layer.name for layer in doc.design_layers], ["平面", "別階"])
        plan = doc.top_plan()
        self.assertEqual([e.start[1] for e in plan.entities], [2.0, 4.0])
        (group,) = plan.containers
        child, direct = plan.entities
        self.assertEqual((group.kind, group.entity_count), ("GROUP", 1))
        self.assertEqual(child.parent_id, group.id)
        self.assertEqual(child.path, [group.layer_id, group.id, child.id])
        self.assertEqual(direct.parent_id, direct.layer_id)
        self.assertEqual(plan.status, "partial")
        self.assertEqual(plan.hidden_count, 1)
        self.assertEqual(plan.skipped_direct_objects, 4)
        self.assertEqual(
            {(d.code, d.type_code, d.count) for d in plan.diagnostics},
            {
                ("unsupported_object", 250, 2),
                ("unsupported_geometry", 2, 1),
                ("unresolved_class", 2, 1),
            },
        )
        self.assertTrue(all(d.offset > 0 for d in plan.diagnostics))
        (upstairs,) = [layer for layer in doc.design_layers if layer.name == "別階"]
        explicit = doc.top_plan(layer_ids=[upstairs.id])
        self.assertEqual([e.start[1] for e in explicit.entities], [5.0])
        self.assertEqual(len(explicit.diagnostics), 0)
        self.assertEqual(len(doc.top_plan(layer_ids=[]).entities), 0)
        (sheet,) = doc.sheet_layers
        self.assertEqual((sheet.name, sheet.sheet_title), ("S-01", "配置図"))
        with self.assertRaises(ValueError):
            doc.top_plan(layer_ids=[sheet.id])

    def test_layer_membership_requires_an_unambiguous_terminator(self):
        from drawing_fixtures import (
            BODY_START,
            envelope,
            layer,
            line,
            tables,
            terminator,
        )

        prefix = b"".join(tables())
        address = BODY_START + len(prefix)
        normal = layer("平面")
        aux = layer("平面", auxiliary=True)
        segment = line(0x2000)
        end = terminator(0x2000, address)
        for reason, records in (
            ("missing design-layer terminator", [normal, segment]),
            (
                "ambiguous design-layer owner",
                [normal, segment, terminator(0x3000, address)],
            ),
            (
                "ambiguous design-layer owner",
                [normal, segment, end, terminator(0x3000, address)],
            ),
            ("unterminated layer auxiliary list", [aux, segment, end]),
        ):
            with (
                self.subTest(reason=reason),
                self.assertRaisesRegex(ezvwx.InspectionError, reason),
            ):
                ezvwx.read(envelope(prefix + b"".join(records), inches=False))

    def test_read_rejects_invalid_or_unsupported_input(self):
        with self.assertRaises(ezvwx.InspectionError):
            ezvwx.read(b"")
        newer = bytearray(drawing("01"))
        newer[0x17:0x1F] = b"VW31.0.0"
        with self.assertRaises(ezvwx.UnsupportedVersionError):
            ezvwx.read(bytes(newer))


class TestCad2dIr(unittest.TestCase):
    def test_six_synthetic_drawings_through_strict_ir_and_dxf(self):
        import cad2d_ir
        import ezdxf
        from cad2d_ir import convert_ir_to_dxf_text, validate_ir

        from ezvwx.cad2d import to_ir

        for case in ("00", "01", "02", "03", "04", "11"):
            with self.subTest(case=case):
                data = drawing(case)
                doc = ezvwx.read(data)
                result = to_ir(doc)
                ir = result.document
                validate_ir(ir, strict_jsonschema=True)
                expected_format = (
                    "vwx" if hasattr(cad2d_ir, "convert_vwx_file_to_ir") else "unknown"
                )
                self.assertEqual(ir["source"]["format"], expected_format)
                self.assertEqual(ir["source"]["metadata"]["native_format"], "vwx")
                self.assertEqual(
                    ir["source"]["sha256"], hashlib.sha256(data).hexdigest()
                )
                source_tables = ir["header"]["metadata"]["vwx"]
                layer_ids = {
                    layer["name"]: layer["id"]
                    for layer in source_tables["design_layers"]
                }
                self.assertEqual(set(layer_ids), {"平面", "別階"})
                self.assertEqual(
                    {c["id"]: c["name"] for c in source_tables["classes"]},
                    {
                        DEFAULT_CLASS: "基準",
                        STRUCTURAL_CLASS: "構造",
                        HIDDEN_CLASS: "非表示",
                    },
                )
                export = convert_ir_to_dxf_text(ir, target_version="AC1024")
                dxf = ezdxf.read(io.StringIO(export.dxf_text))
                self.assertEqual(dxf.header["$INSUNITS"], 4)
                entities = list(dxf.modelspace())
                if case == "00":
                    self.assertEqual(ir["entities"], [])
                    self.assertEqual(entities, [])
                    continue
                layer_name = "別階" if case == "03" else "平面"
                class_name = "構造" if case == "02" else "基準"
                class_id = STRUCTURAL_CLASS if case == "02" else DEFAULT_CLASS
                (ir_entity,) = ir["entities"]
                provenance = ir_entity["metadata"]["vwx"]
                self.assertEqual(
                    (provenance["class_id"], provenance["class_name"]),
                    (class_id, class_name),
                )
                self.assertEqual(
                    (provenance["layer_id"], provenance["layer_name"]),
                    (layer_ids[layer_name], layer_name),
                )
                (entity,) = entities
                self.assertEqual(entity.dxf.layer, layer_name)
                if case == "11":
                    self.assertEqual(entity.dxftype(), "TEXT")
                    self.assertEqual(entity.dxf.text, "建具Ａ１")
                    self.assertAlmostEqual(entity.dxf.rotation, 30.0)
                    self.assertAlmostEqual(entity.dxf.height, 3.5)
                    self.assertEqual((entity.dxf.halign, entity.dxf.valign), (1, 3))
                    self.assertEqual(tuple(entity.dxf.align_point), (100.0, 220.0, 0.0))
                else:
                    self.assertEqual(entity.dxftype(), "LINE")
                    self.assertEqual(tuple(entity.dxf.start), (100.0, 200.0, 0.0))
                    self.assertEqual(tuple(entity.dxf.end), (1010.0, 200.0, 0.0))
                    self.assertAlmostEqual(
                        entity.dxf.start.distance(entity.dxf.end), 910.0
                    )

    def test_partial_import_exposes_diagnostics_with_source_offsets(self):
        from ezvwx.cad2d import to_ir

        doc = ezvwx.read(drawing("scope"))
        result = to_ir(doc)
        self.assertEqual(result.statistics["skipped_direct_objects"], 4)
        self.assertEqual(
            [
                (d.code, d.source_kind, d.details["count"], d.details["stream_offset"])
                for d in result.diagnostics
            ],
            [
                (f"vwx.{d.code}", str(d.type_code), d.count, d.offset)
                for d in doc.top_plan().diagnostics
            ],
        )
        upstairs = next(layer for layer in doc.design_layers if layer.name == "別階")
        selected = to_ir(doc, layer_ids=[upstairs.id])
        self.assertEqual(selected.diagnostics, [])
        (entity,) = selected.document["entities"]
        self.assertEqual(entity["layer"], "別階")
        self.assertFalse(result.document["tables"]["layers"]["別階"]["visible"])
        self.assertTrue(selected.document["tables"]["layers"]["別階"]["visible"])
