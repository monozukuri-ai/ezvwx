"""Create small synthetic VWX records and drawing streams."""

import math
import struct

SETTINGS_START = 0x94
SETTINGS_LEN = 0x9E0
BODY_START = SETTINGS_START + SETTINGS_LEN
ROOT_OWNER = 0x1000
DEFAULT_CLASS = 3
STRUCTURAL_CLASS = 43
HIDDEN_CLASS = 71


def record(kind, size, owner=ROOT_OWNER, class_id=0):
    data = bytearray(size)
    struct.pack_into("<QQ", data, 0, size, 0x05792CA4)
    data[0x19] = kind
    struct.pack_into("<I", data, 0x20, class_id)
    struct.pack_into("<Q", data, 0x26, owner)
    if kind in (2, 3, 4, 5, 6, 10, 13, 21) and size >= 0x68:
        struct.pack_into("<iB", data, 0x50, 2, 5)
        data[0x5E:0x60] = bytes([100, 100])
    return data


def name_field(name):
    encoded = name.encode("utf-16le")
    return struct.pack("<I", len(encoded)) + encoded


def tables():
    classes = [
        (DEFAULT_CLASS, "基準", 0),
        (STRUCTURAL_CLASS, "構造", 0),
        (HIDDEN_CLASS, "非表示", -1),
    ]
    fields = b"".join(struct.pack("<I", i) + name_field(n) for i, n, _ in classes)
    names = record(55, 0x5C + len(fields))
    struct.pack_into("<I", names, 0x58, len(classes))
    names[0x5C:] = fields
    result = [names]
    for class_id, _, visibility in classes:
        data = record(94, 0xB8)
        struct.pack_into("<H", data, 0x1A, class_id)
        struct.pack_into("<h", data, 0xB6, visibility)
        result.append(data)
    fonts = record(74, 0x52 + 518)
    struct.pack_into("<H", fonts, 0x50, 1)
    font_name = "ＭＳ ゴシック".encode("utf-16le")
    fonts[0x56 : 0x56 + len(font_name)] = font_name
    return result + [fonts]


def layer(name, visibility=0, kind=1, auxiliary=False):
    names = name_field(name) + name_field("配置図" if kind == 2 else "")
    data = record(31, 0x292 + len(names))
    struct.pack_into("<h", data, 0xD8, visibility)
    struct.pack_into("<d", data, 0xF8, 100.0)
    data[0x23C] = kind
    data[0x292:] = names
    if auxiliary:
        struct.pack_into("<Q", data, 0x10, 0x5400)
    return data


def line(owner, class_id=DEFAULT_CLASS, y=200.0):
    data = record(2, 0x8C, owner, class_id)
    struct.pack_into("<dddd", data, 0x68, y, 100.0, y, 1010.0)
    return data


def text(owner):
    encoded = "建具Ａ１".encode("utf-16le")
    units = len(encoded) // 2
    data = record(10, 0x132 + 10 * units, owner, DEFAULT_CLASS)
    angle = math.radians(30.0)
    struct.pack_into(
        "<dddd", data, 0xA8, 220.0, 100.0, math.sin(angle), math.cos(angle)
    )
    data[0xE8:0xEA] = bytes([1, 2])  # top center
    struct.pack_into("<H", data, 0xF6, units)
    struct.pack_into("<4H", data, 0x100, 1, 1, 1, 0)
    struct.pack_into("<d", data, 0x11E, 3.5)
    data[-len(encoded) :] = encoded
    return data


def terminator(owner, parent_address):
    data = record(0, 0x58, owner)
    struct.pack_into("<Q", data, 8, 0)
    struct.pack_into("<Q", data, 0x50, parent_address)
    return data


def envelope(stream, inches, *, export=False):
    # One raw Snappy literal. The fixture sizes all use a two-byte varint.
    size = len(stream)
    assert 256 <= size < 0x4000
    block = bytes([0x80 | (size & 0x7F), size >> 7, 0xF4])
    if export:
        stream = bytearray(stream)
        pos = 0
        while pos < size:
            if stream[pos + 0x19] == 0:
                struct.pack_into("<Q", stream, pos + 0x50, 0)
            length = struct.unpack_from("<Q", stream, pos)[0]
            assert length >= 0x50
            pos += length
        assert pos == size
    block += struct.pack("<H", size - 1) + stream
    data = bytearray(BODY_START)
    struct.pack_into(">I4xI", data, 0, SETTINGS_LEN, SETTINGS_START)
    data[0x0E:0x20] = (b"VectorWorks 214" if export else b"VW27.0.6 VW27.0.6").ljust(
        18, b"\0"
    )
    struct.pack_into(">I", data, 0x34, 214)
    data[0x3A:0x45] = b"VectorWorks"
    struct.pack_into("<I", data, SETTINGS_START, SETTINGS_LEN)
    struct.pack_into("<d", data, SETTINGS_START + 0x118, 1.0 if inches else 25.4)
    name = ("inch" if inches else "ミリメートル").encode("utf-16le")
    name_pos = SETTINGS_START + 0x132
    data[name_pos : name_pos + len(name)] = name
    data.extend(struct.pack("<I", len(block)) + block)
    struct.pack_into(">II", data, 0x50, 679396, len(data))
    return bytes(data)


def drawing(case, *, export=False):
    """Create an empty drawing, a line, a text object or a nested visibility case."""
    stream = bytearray().join(tables())
    floor_owner, upstairs_owner = 0x2000, 0x3000
    floor_address = BODY_START + len(stream)
    stream.extend(layer("平面", auxiliary=case == "scope"))
    if case == "scope":
        attached = line(floor_owner, y=1)
        struct.pack_into("<Q", attached, 8, 0)  # end of layer's aux list
        stream.extend(attached)
        group_address = BODY_START + len(stream)
        stream.extend(record(11, 0xD0, floor_owner, DEFAULT_CLASS))
        stream.extend(line(0x4000, y=2))
        stream.extend(terminator(0x4000, group_address))
        stream.extend(line(floor_owner, HIDDEN_CLASS, y=3))
        stream.extend(record(250, 0x50, floor_owner, DEFAULT_CLASS))
        stream.extend(record(250, 0x50, floor_owner, DEFAULT_CLASS))
        stream.extend(record(2, 0x50, floor_owner, DEFAULT_CLASS))  # endpoints missing
        stream.extend(
            line(floor_owner, 99, y=8)
        )  # unknown class, visibility unresolved
        stream.extend(line(floor_owner, y=4))
    elif case == "11":
        stream.extend(text(floor_owner))
    elif case in ("01", "02", "04"):
        stream.extend(
            line(floor_owner, STRUCTURAL_CLASS if case == "02" else DEFAULT_CLASS)
        )
    elif case not in ("00", "03"):
        raise ValueError(case)
    stream.extend(terminator(floor_owner, floor_address))

    upstairs_address = BODY_START + len(stream)
    stream.extend(layer("別階", visibility=-1 if case == "scope" else 0))
    if case == "03":
        stream.extend(line(upstairs_owner))
    if case == "scope":
        stream.extend(line(upstairs_owner, y=5))
        stream.extend(line(upstairs_owner, HIDDEN_CLASS, y=6))
    stream.extend(terminator(upstairs_owner, upstairs_address))

    if case == "scope":
        sheet_address = BODY_START + len(stream)
        stream.extend(layer("S-01", kind=2))
        stream.extend(line(0x5000, y=7))
        stream.extend(terminator(0x5000, sheet_address))
    stream.extend(terminator(ROOT_OWNER, SETTINGS_START))
    return envelope(stream, inches=case == "04", export=export)
