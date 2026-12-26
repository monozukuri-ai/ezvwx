"""Container integrity in the native and older-version export encodings."""

import struct
import unittest

from drawing_fixtures import (
    BODY_START,
    DEFAULT_CLASS,
    HIDDEN_CLASS,
    drawing,
    envelope,
    record,
    tables,
)
from plan_fixtures import group, label, offsets, plan, segment, stream

import ezvwx
from ezvwx.cad2d import to_ir


class TestLayout(unittest.TestCase):
    def test_alternate_layout_preserves_the_six_controls_and_hierarchy(self):
        for case in ("00", "01", "02", "03", "04", "11", "scope"):
            with self.subTest(case=case):
                native = ezvwx.read(drawing(case))
                export = ezvwx.read(drawing(case, export=True))
                self.assertEqual(native.layout, "native_2022")
                self.assertEqual(export.layout, "export_2022")
                self.assertEqual(native.layers, export.layers)
                self.assertEqual(native.classes, export.classes)
                self.assertEqual(native.units, export.units)
                self.assertEqual(native.top_plan(), export.top_plan())

    def test_mismatched_versions_and_cross_layout_links(self):
        for exported in (True, False):
            data = bytearray(drawing("01", export=exported))
            data[0x37] = 215
            with self.assertRaises(ezvwx.UnsupportedVersionError):
                ezvwx.read(bytes(data))
            data[0x37] = 214
            data[14:32] = drawing("01", export=not exported)[14:32]
            with self.assertRaisesRegex(ezvwx.InspectionError, "parent link"):
                ezvwx.read(bytes(data))
        data = bytearray(drawing("01"))
        data[23:31] = b"VW27.bad"
        with self.assertRaises(ezvwx.UnsupportedVersionError):
            ezvwx.read(bytes(data))

    def test_reject_crossed_sibling_lists_and_orphan_group(self):
        # Layer / outer group / inner group / two lines / end / end / end / end.
        for exported in (True, False):
            data = stream([group(group(segment(), segment()))])
            *_, outer, inner, a, b, end1, end2, _, _ = offsets(data)
            self.assertEqual(data[inner + 0x19], 11)
            data[a + 0x26 : a + 0x2E] = data[end2 + 0x26 : end2 + 0x2E]
            # Inner and outer owners now interleave.
            data[b + 0x26 : b + 0x2E], data[a + 0x26 : a + 0x2E] = (
                data[a + 0x26 : a + 0x2E],
                data[b + 0x26 : b + 0x2E],
            )
            with (
                self.subTest(exported=exported),
                self.assertRaisesRegex(ezvwx.InspectionError, "crossing owner"),
            ):
                ezvwx.read(envelope(data, False, export=exported))
            with self.assertRaisesRegex(
                ezvwx.InspectionError, "missing container list"
            ):
                ezvwx.read(
                    plan(
                        record(11, 0xD0, class_id=DEFAULT_CLASS),
                        segment(),
                        export=exported,
                    )
                )
            self.assertLess(outer, end1)

    def test_markers_do_not_replace_real_end_links(self):
        data = stream([group(segment())])
        *_, group_pos, child_pos, end_pos, _, _ = list(offsets(data))
        struct.pack_into("<Q", data, end_pos + 0x50, BODY_START + child_pos)
        with self.assertRaisesRegex(ezvwx.InspectionError, "parent link"):
            ezvwx.read(envelope(data, False))
        data = stream([segment()])
        *_, line_pos, _, _ = offsets(data)
        struct.pack_into("<Q", data, line_pos + 0x10, 42)
        with self.assertRaisesRegex(ezvwx.InspectionError, "missing auxiliary"):
            ezvwx.read(envelope(data, False))
        self.assertLess(group_pos, child_pos)

    def test_empty_unsupported_hidden_no_selection_and_unknown_table_values(self):
        empty = ezvwx.read(plan())
        self.assertEqual(empty.top_plan().status, "empty")
        self.assertEqual(empty.top_plan([]).status, "no_layers")
        unsupported = ezvwx.read(plan(record(24, 0x80, class_id=DEFAULT_CLASS)))
        self.assertEqual(unsupported.top_plan().status, "unsupported")
        self.assertEqual(to_ir(unsupported).statistics["skipped_direct_objects"], 1)
        hidden = ezvwx.read(plan(group(segment(), cls=HIDDEN_CLASS)))
        self.assertEqual(hidden.top_plan().status, "hidden")
        self.assertFalse(hidden.top_plan().entities)
        data = stream([segment()])
        *_, layer_pos, _, _, _ = offsets(data)
        struct.pack_into("<h", data, layer_pos + 0xD8, 17)
        doc = ezvwx.read(envelope(data, False))
        self.assertEqual(doc.top_plan().issues[0].code, "unknown_layer_visibility")
        self.assertEqual(len(doc.top_plan([doc.layers[0].id]).entities), 1)
        data[layer_pos + 0x23C] = 17
        doc = ezvwx.read(envelope(data, False))
        self.assertEqual(doc.layers[0].kind, "other")
        self.assertIn(
            "vwx.unknown_layer_kind", [i.code for i in to_ir(doc).diagnostics]
        )

    def test_gray_class_propagates_and_hidden_descendants_are_pruned(self):
        catalog = tables()
        struct.pack_into("<h", catalog[2], 0xB6, 2)
        doc = ezvwx.read(
            plan(
                group(segment(), group(segment(), cls=HIDDEN_CLASS), cls=43),
                catalog=catalog,
            )
        )
        view = doc.top_plan()
        self.assertEqual(len(view.entities), 1)
        self.assertTrue(view.entities[0].gray)
        self.assertEqual(view.hidden_count, 1)

    def test_missing_font_and_invalid_counts_are_not_silent(self):
        text = label("建具Ａ１")
        struct.pack_into("<H", text, 0xF6, 3)
        p = ezvwx.read(plan(text, label("B", styles=((99, 1, 3.5),)))).top_plan()
        self.assertEqual([e.text for e in p.entities], ["B"])
        self.assertIsNone(p.entities[0].font_name)
        self.assertEqual(
            {(d.code, d.action) for d in p.diagnostics},
            {("unsupported_geometry", "skipped"), ("unresolved_font", "preserved")},
        )
