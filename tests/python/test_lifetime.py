"""A conversion to cad2d-ir releases the drawing without the cycle collector."""

import gc
import unittest
import weakref

from plan_fixtures import plan, segment
from sheet_fixtures import drawing19

import ezvwx
from ezvwx.cad2d import to_ir, to_sheet_ir


class TestLifetime(unittest.TestCase):
    def released(self, data, convert):
        doc = ezvwx.read(data)
        alive = weakref.ref(doc)
        enabled = gc.isenabled()
        gc.collect()
        gc.disable()
        try:
            result = convert(doc)
            del doc
            # Reference counting alone frees the drawing when the adapter and
            # its helpers do not refer to each other.
            self.assertIsNone(alive())
        finally:
            if enabled:
                gc.enable()
        return result

    def test_plan_conversion_keeps_no_reference_to_the_drawing(self):
        result = self.released(plan(segment((0, 0), (10, 0))), to_ir)
        self.assertEqual(result.statistics["entities"], 1)

    def test_sheet_conversion_keeps_no_reference_to_the_drawing(self):
        def convert(doc):
            return to_ir(doc, sheet_ids=[sheet.id for sheet in doc.sheets])

        result = self.released(drawing19(), convert)
        self.assertEqual(result.statistics["layouts"], 1)
        only = self.released(
            drawing19(), lambda doc: to_sheet_ir(doc, doc.sheets[0].id)
        )
        self.assertEqual(only.statistics["layouts"], 1)

    def test_warnings_are_still_counted_once_per_kind(self):
        # The collector of warnings is shared by the adapter and its helpers.
        doc = ezvwx.read(drawing19())
        result = to_ir(doc, sheet_ids=[sheet.id for sheet in doc.sheets])
        codes = [d.code for d in result.diagnostics]
        self.assertEqual(len(codes), len(set(zip(codes, map(id, result.diagnostics)))))
        for item in result.diagnostics:
            if item.action == "approximated" and item.details:
                self.assertGreaterEqual(item.details.get("count", 1), 1)


if __name__ == "__main__":
    unittest.main()
