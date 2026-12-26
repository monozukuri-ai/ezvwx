"""Synthetic planar geometry, text and symbol fixtures."""

import math
import struct
from dataclasses import dataclass

from drawing_fixtures import (
    BODY_START,
    DEFAULT_CLASS,
    ROOT_OWNER,
    SETTINGS_START,
    envelope,
    layer,
    line,
    name_field,
    record,
    tables,
    terminator,
)


@dataclass
class Node:
    value: bytearray
    children: tuple | None = None
    auxiliary: tuple = ()


def stream(objects, *, resources=(), names=None, catalog=None):
    data = bytearray()
    next_owner = ROOT_OWNER

    def write(item, owner, *, last_aux=False):
        nonlocal next_owner
        node = item if isinstance(item, Node) else Node(item)
        b = bytearray(node.value)
        struct.pack_into("<Q", b, 0x26, owner)
        if last_aux:
            struct.pack_into("<Q", b, 8, 0)
        if node.auxiliary:
            struct.pack_into("<Q", b, 0x10, 0x123456)
        address = BODY_START + len(data)
        data.extend(b)
        if node.children is None and not node.auxiliary:
            return
        next_owner += 0x100
        sub = next_owner
        for j, child in enumerate(node.auxiliary):
            write(child, sub, last_aux=j + 1 == len(node.auxiliary))
        if node.children is not None:
            for child in node.children:
                write(child, sub)
            data.extend(terminator(sub, address))

    for table in tables() if catalog is None else catalog:
        write(table, ROOT_OWNER)
    if names:
        fields = b"".join(
            struct.pack("<I", k) + name_field(v) for k, v in names.items()
        )
        b = record(55, 0x5C + len(fields))
        struct.pack_into("<I", b, 0x58, len(names))
        b[0x5C:] = fields
        write(b, ROOT_OWNER)
    for resource in resources:
        write(resource, ROOT_OWNER)
    write(Node(layer("平面"), tuple(objects)), ROOT_OWNER)
    data.extend(terminator(ROOT_OWNER, SETTINGS_START))
    return data


def plan(*objects, export=False, **kwargs):
    return envelope(stream(objects, **kwargs), inches=False, export=export)


def offsets(data):
    pos = 0
    while pos < len(data):
        yield pos
        pos += struct.unpack_from("<Q", data, pos)[0]


def named(kind, length, key):
    item = record(kind, length)
    struct.pack_into("<I", item, 0x1A, key)
    return item


def group(*items, cls=DEFAULT_CLASS, auxiliary=()):
    return Node(record(11, 0xD0, class_id=cls), items, auxiliary)


def segment(p1=(0, 0), p2=(80, 0), cls=DEFAULT_CLASS):
    b = line(0, cls)
    struct.pack_into("<4d", b, 0x68, p1[1], p1[0], p2[1], p2[0])
    return b


def frame(kind=3, x=0, y=0, w=370, h=125, angle=0, diameters=(0, 0)):
    b = record(kind, 204 if kind == 13 else 188, class_id=DEFAULT_CLASS)
    rad = math.radians(angle)
    struct.pack_into("<6d", b, 0x8C, y, x, math.sin(rad), math.cos(rad), w, h)
    if kind == 13:
        dx, dy = diameters
        struct.pack_into("<dd", b, 0xBC, dy, dx)
    return b


def arc(start=0, sweep=360, radius=75, center=(230, 170)):
    b = record(6, 210, class_id=DEFAULT_CLASS)
    x, y = center

    def yx(deg):
        return y + radius * math.sin(math.radians(deg)), x + radius * math.cos(
            math.radians(deg)
        )

    end = start + sweep
    struct.pack_into("<8d", b, 0x90, *yx(start), *yx(end), y, x, 90 - end, sweep)
    return b


def polygon(points, closed=True, controls=None):
    kind, stride = (21, 36) if controls else (5, 16)
    b = record(kind, 0x90 + stride * len(points), class_id=DEFAULT_CLASS)
    struct.pack_into("<BH", b, 0x8D, int(closed), len(points))
    for i, (x, y) in enumerate(points):
        pos = 0x90 + stride * i
        struct.pack_into("<dd", b, pos, y, x)
        if controls:
            visible, typ, radius = controls[i]
            struct.pack_into(
                "<BBHd", b, pos + 16, 0x80 if visible else 0, typ, 0, radius
            )
    return b


def definition(key, *children):
    return Node(named(16, 0x98, key), children)


def placement(key=80, at=(200, 300), angle=0, scale=(1, 1), *, plugin=False):
    b = record(86 if plugin else 15, 0x150 if plugin else 280, class_id=DEFAULT_CLASS)
    rad = math.radians(angle)
    c, s = math.cos(rad), math.sin(rad)
    if not plugin:
        struct.pack_into("<I", b, 0x8E, key)
        struct.pack_into("<dd", b, 0x100, *scale)
    struct.pack_into(
        "<12d", b, 0xF0 if plugin else 0x96, c, s, 0, -s, c, 0, 0, 0, 1, *at, 0
    )
    return b


def label(text, lines=(0,), styles=((0, 0, 4.0),), runs=((0, 0),)):
    encoded = text.encode("utf-16le")
    n = len(encoded) // 2
    size = 0x106 + 2 * len(lines) + 38 * len(styles) + 4 * len(runs) + 10 * n
    b = record(10, size, class_id=DEFAULT_CLASS)
    struct.pack_into("<H", b, 0xA6, n)
    struct.pack_into(
        "<8d", b, 0xA8, 220.0, 100.0, 0.0, 1.0, 0.0, 0.0, -6.0 * len(lines), 200.0
    )
    b[0xE8:0xEA] = bytes([1, 2])
    struct.pack_into("<H", b, 0xF6, n)
    struct.pack_into("<3H", b, 0x100, len(lines), len(styles), len(runs))
    pos = 0x106
    for offset in lines:
        struct.pack_into("<H", b, pos, offset)
        pos += 2
    for font, flags, height in styles:
        struct.pack_into("<HHHd", b, pos + 16, font, flags, 257, height)
        pos += 38
    for start, index in runs:
        struct.pack_into("<HH", b, pos, start, index)
        pos += 4
    for i in range(n):
        struct.pack_into("<d", b, pos + i * 8, 2.0)
    b[-len(encoded) :] = encoded
    return b
