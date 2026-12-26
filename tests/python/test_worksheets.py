"""Saved values, source rows and paper placement from generated VWX records."""

import struct
import unittest

from drawing_fixtures import DEFAULT_CLASS, record
from plan_fixtures import Node, named, plan, segment
from sheet_fixtures import sheet
from test_paper import reopen

import ezvwx
from ezvwx.cad2d import to_ir, to_sheet_ir


def grid(rows, *, detail=False):
    # Top-left is omitted. The last directory entry points past the last slot.
    size, start = (0x8C, 0x90) if detail else (0xC0, 0x222)
    height, width = len(rows) - 1, len(rows[0]) - 1
    slots = [c for row in rows for c in row][1:]
    header = 8 + 8 * (len(slots) + 1)
    buf = named(60 if detail else 18, start + header + sum(map(len, slots)), 125)
    struct.pack_into("<HH", buf, size, width, height)
    offset = header
    for i, data in enumerate([*slots, None]):
        if data or data is None:
            struct.pack_into("<I", buf, start + 12 + 8 * i, offset)
        if data:
            buf[start + offset : start + offset + len(data)] = data
            offset += len(data)
    return buf


def cell(value, *, detail=False, merged=False):
    text = isinstance(value, str)
    data = value.encode("utf-16le") if text else b"\x00\x01"
    buf = bytearray(112 if detail else 146)
    struct.pack_into("<2H", buf, 4, 65535 if detail else 0, 10)
    if merged:
        struct.pack_into("<B4H", buf, 17, 1, 1, 1, 1, 2)
    if detail and not text:
        buf[106:] = struct.pack("<Hd", 0, value)
        return buf
    buf[106] = (5 if detail else 0) if text else 1
    struct.pack_into("<I", buf, 108, len(data) // 2 if text else len(data))
    if not text:
        struct.pack_into("<d", buf, 114, value)
    return buf + data + (b"\0\0" if detail else b"")


def worksheet(*, database=False, value=51.75):
    columns = [b"", struct.pack("<3H", 1, 130, 0), struct.pack("<3H", 1, 130, 130)]
    main = grid(
        [
            columns,
            [
                struct.pack("<4H", 2, 13, 0, 0),
                cell("部屋名", merged=True),
                cell("", merged=True),
            ],
            [
                struct.pack("<4H", 4 if database else 2, 18 if database else 13, 13, 0),
                cell(value),
                b"",
            ],
        ]
    )
    aux = ()
    if database:
        aux = (
            grid(
                [
                    [b""] * 3,
                    [
                        struct.pack("<6H", 3, 13, 31, 0, 0, 0),
                        cell("和室", detail=True),
                        cell(17.25, detail=True),
                    ],
                    [
                        struct.pack("<6H", 3, 13, 44, 0, 0, 0),
                        cell("玄関", detail=True),
                        cell(2.75, detail=True),
                    ],
                ],
                detail=True,
            ),
        )
    image = record(56, 0xC0, class_id=DEFAULT_CLASS)
    struct.pack_into("<I", image, 0x8C, 125)
    for pos in (0x68, 0x90):
        struct.pack_into("<4d", image, pos, 20, 10, 20 - (39 if database else 26), 270)
    struct.pack_into("<d", image, 0xB0, 1)
    return image, Node(main, auxiliary=aux)


class WorksheetTests(unittest.TestCase):
    def test_sparse_formula(self):
        image, definition = worksheet()
        doc = ezvwx.read(plan(image, resources=(definition,), names={125: "表"}))
        (table,) = doc.top_plan().entities
        self.assertIsInstance(table, ezvwx.Worksheet)
        self.assertEqual(table.name, "表")
        self.assertEqual(table.column_widths_pt, [130, 130])
        self.assertEqual(table.row_heights_pt, [13, 13])
        self.assertEqual(table.cells[0].column_span, 2)
        self.assertEqual(table.cells[1].kind, "formula")
        self.assertEqual(table.cells[1].number, 51.75)
        result = to_ir(doc)
        self.assertIn("vwx.worksheet_style", [d.code for d in result.diagnostics])
        self.assertEqual(result.statistics["status"], "partial")
        layout = reopen(result).modelspace()
        self.assertEqual(len(layout.query("LINE")), 11)
        first, second = layout.query("MTEXT")
        self.assertEqual(first.text, "部屋名")
        self.assertEqual(second.text, "51.75")
        self.assertEqual(second.dxf.attachment_point, 9)
        self.assertAlmostEqual(second.dxf.insert.x, 138)
        self.assertAlmostEqual(second.dxf.insert.y, -4.7)

    def test_database_rows_replace_header_on_sheet(self):
        image, definition = worksheet(database=True)
        doc = ezvwx.read(
            plan(resources=(definition, sheet("Rooms", image)), export=True)
        )
        paper = doc.sheets[0]
        self.assertFalse(doc.top_plan().entities)
        (table,) = doc.sheet_plan(paper.id).entities
        self.assertIsNotNone(table.database_id)
        self.assertEqual(
            (table.cells[1].raw_font_index, table.cells[1].font_index), (65535, 0)
        )
        self.assertEqual(table.origin, (10, 20))
        self.assertEqual(table.axis_y, (0, -39))
        self.assertEqual(table.row_heights_pt, [13, 13, 13])
        self.assertEqual(
            [(c.row, c.source_row, c.subrow, c.text or c.number) for c in table.cells],
            [
                (1, 1, None, "部屋名"),
                (2, 2, 1, "和室"),
                (2, 2, 1, 17.25),
                (3, 2, 2, "玄関"),
                (3, 2, 2, 2.75),
            ],
        )
        drawing = reopen(to_sheet_ir(doc, paper.id))
        self.assertFalse(list(drawing.modelspace()))
        self.assertEqual(
            [t.text for t in drawing.layout("Rooms").query("MTEXT")],
            ["部屋名", "和室", "17.25", "玄関", "2.75"],
        )

    def test_bad_records_are_local(self):
        for case in (
            "duplicate",
            "missing",
            "not_finite",
            "directory",
            "counts",
            "placement",
            "database",
            "merged",
            "unicode",
        ):
            with self.subTest(case=case):
                image, definition = worksheet(
                    database=case == "database",
                    value=float("nan") if case == "not_finite" else 51.75,
                )
                resources = (definition,)
                if case == "duplicate":
                    resources *= 2
                if case == "missing":
                    resources = ()
                if case == "directory":
                    struct.pack_into("<I", definition.value, 0x222 + 12, 8)
                if case == "counts":
                    struct.pack_into("<2H", definition.value, 0xC0, 65535, 65535)
                if case == "placement":
                    struct.pack_into("<d", image, 0x68, 0.0)
                if case == "database":
                    definition.auxiliary = ()
                if case == "merged":
                    start = definition.value.index("部屋名".encode("utf-16le")) - 146
                    struct.pack_into("<H", definition.value, start + 24, 65535)
                if case == "unicode":
                    start = definition.value.index("部屋名".encode("utf-16le"))
                    struct.pack_into("<H", definition.value, start, 0xDC00)
                view = ezvwx.read(
                    plan(image, segment(), resources=resources)
                ).top_plan()
                self.assertEqual(view.skipped_direct_objects, 1)
                self.assertEqual(view.entities[0].kind, "LINE")
                self.assertEqual(view.diagnostics[0].code, "unsupported_geometry")
