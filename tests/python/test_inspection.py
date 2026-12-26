import struct
import tempfile
import unittest
from pathlib import Path

import ezvwx


class TestInspectFile(unittest.TestCase):
    def test_installed_api_detects_snappy_and_accepts_pathlike(self):
        record = bytearray(80)
        struct.pack_into("<Q", record, 0, len(record))
        record[0x19] = 250
        # Raw Snappy: output length, literal with one extra length byte, payload.
        block = bytes([80, 0xF0, 79]) + record
        data = bytearray(0x98)
        data.extend(struct.pack("<I", len(block)) + block)
        struct.pack_into(">I4xI", data, 0, 4, 0x94)
        struct.pack_into("<I", data, 0x94, 4)
        data[0x3A:0x45] = b"VectorWorks"
        struct.pack_into(">I", data, 0x54, len(data))
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "検査.vwx"
            path.write_bytes(data)
            info = ezvwx.inspect_file(path)
        self.assertIsInstance(info, ezvwx.Inspection)
        self.assertEqual(
            (info.profile, info.chunk_count, info.record_count), ("snappy64", 1, 1)
        )
        self.assertEqual(info.type_counts, {250: 1})
        self.assertEqual(info.first_offsets, {250: 0})

    def test_io_and_format_errors(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "test.vwx"
            with self.assertRaises(FileNotFoundError):
                ezvwx.inspect_file(path)
            path.write_bytes(b"")
            with self.assertRaisesRegex(ezvwx.InspectionError, "file offset 0x0"):
                ezvwx.inspect_file(str(path))
