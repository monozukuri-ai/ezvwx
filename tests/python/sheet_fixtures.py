"""Synthetic VWX 2022 records, including control 19. No vendor files."""

import math
import struct
import zlib

from drawing_fixtures import DEFAULT_CLASS, ROOT_OWNER, layer, line, record
from plan_fixtures import Node, label, plan


def dimension(kind=0, *, display="910", override=False, class_id=DEFAULT_CLASS):
    b = record(63, 0x350, class_id=class_id)
    struct.pack_into("<H7d", b, 0x9C, kind, 200, 100, 200, 1010, 50, 0, 1)
    struct.pack_into("<d", b, 0x10E, 4)
    if override:
        raw = display.encode("utf-16le")
        b[0x11A : 0x11A + len(raw)] = raw
    else:
        b[0x24C] = 0x80
    markers = record(125, 0x64)
    struct.pack_into("<HHBBBBH", markers, 0x50, 0, 2048, 15, 2, 2, 1, 0)
    struct.pack_into("<HHBBBBH", markers, 0x5A, 0x103, 2048, 45, 1, 0, 1, 0)
    stroke = Node(line(ROOT_OWNER, y=250), auxiliary=(markers,))
    text = Node(record(11, 0xCC, class_id=DEFAULT_CLASS), (label(display),))
    return Node(b, (stroke, text))


def auxiliary(role, *children):
    tag = record(76, 0x54)
    tag[0x50:0x54] = role
    return Node(record(11, 0xCC, class_id=DEFAULT_CLASS), children, (tag,))


def viewport(*groups, scale=100.0, shift=(0.0, 0.0), angle=0.0, view=6, overrides=()):
    # plan() assigns key 0 to its one design layer.
    b = record(122, 0x33E + 8 * (1 + len(overrides)), class_id=DEFAULT_CLASS)
    struct.pack_into("<I", b, 0x1A, 23)
    struct.pack_into("<4d", b, 0x68, 40.0, -20.0, -20.0, 40.0)
    c, s = math.cos(math.radians(angle)), math.sin(math.radians(angle))
    struct.pack_into("<9d", b, 0x8C, c, s, 0, -s, c, 0, 0, 0, 1)
    struct.pack_into("<dd", b, 0xD4, *shift)
    struct.pack_into("<9d", b, 0x238, 1, 0, 0, 0, 1, 0, 0, 0, 1)
    struct.pack_into("<H", b, 0x298, view)
    struct.pack_into("<d", b, 0x2CC, scale)
    struct.pack_into("<HH", b, 0x33A, 1, len(overrides))
    for i, (key, vis) in enumerate(((0, 0), *overrides)):
        struct.pack_into("<IhH", b, 0x33E + 8 * i, key, vis, 1)
    return Node(b, auxiliary=groups)


def sheet(name, *objects, center=(0.0, 0.0)):
    b = layer(name, kind=2)
    struct.pack_into("<d", b, 0xF8, 1.0)
    struct.pack_into("<dd", b, 0x246, 12.0, 8.0)
    struct.pack_into("<dd", b, 0x26A, center[0] / 25.4, -center[1] / 25.4)
    printer = record(112, 0x7A)
    struct.pack_into(
        "<8iHH", printer, 0x56, -10, -20, 830, 1240, 0, 0, 800, 1200, 100, 100
    )
    return Node(b, objects, (printer,))


def drawing19(*, export=False):
    return plan(
        line(ROOT_OWNER),
        names={23: "1F"},
        resources=(sheet("Sht-1", viewport()),),
        export=export,
    )


def bitmap(*, crop=None):
    def chunk(kind, payload):
        return (
            struct.pack(">I", len(payload))
            + kind
            + payload
            + struct.pack(">I", zlib.crc32(kind + payload))
        )

    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 1, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(b"\x00\xff\x00\x00\x00\x00\xff"))
        + chunk(b"IEND", b"")
    )
    b = record(14, 0x190 + len(png) + len(png) % 2, class_id=DEFAULT_CLASS)
    struct.pack_into("<14d", b, 0x8C, 1, 0, 0, 0, 1, 0, 0, 0, 1, 20, 40, 0, 20, 10)
    struct.pack_into("<IIH", b, 0x128, 2, 1, 24)
    struct.pack_into("<I4s", b, 0x13A, 86, b" gnp")
    struct.pack_into("<HH", b, 0x15A, 2, 1)
    struct.pack_into("<I", b, 0x166, len(png))
    struct.pack_into("<HH", b, 0x18C, 24, 0xFFFF)
    b[0x190 : 0x190 + len(png)] = png
    groups = (
        ()
        if crop is None
        else (Node(record(11, 0xCC, class_id=DEFAULT_CLASS), (crop,)),)
    )
    return Node(b, auxiliary=groups)
