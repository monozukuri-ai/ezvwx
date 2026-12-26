"""Dimension definitions and the saved display geometry use the same frame."""

import math

from ._cad2d_geometry import EntityData
from ._core import Container, Dimension, DimensionRecord, Text

Point = tuple[float, float]
_KINDS = {0: "LINEAR", 2: "ORDINATE", 3: "RADIAL", 4: "DIAMETER", 5: "ANGULAR"}


def local_definition(d: Dimension) -> EntityData:
    """Original dimension, before projection into the IR layout or block."""
    return {
        "kind_code": d.kind_code,
        "start": list(d.start),
        "end": list(d.end),
        "direction": list(d.direction),
        "offset": d.offset,
        "line_start": list(d.line_start),
        "line_end": list(d.line_end),
        "center": list(d.center) if d.center is not None else None,
        "measurement": d.measurement,
        "unit": "deg" if d.kind_code == 5 else "mm",
        "text_height": d.text_height,
        "text_gap": d.text_gap,
        "text_override": d.text_override,
        "standard": d.standard,
    }


def _midpoint(label: Text) -> list[float]:
    x, y = label.insert
    dx = (label.width or 0) * {"left": 0.5, "right": -0.5}.get(label.halign, 0.0)
    dy = (label.box_height or label.height) * {"top": -0.5, "bottom": 0.5}.get(
        label.valign, 0.0
    )
    angle = math.radians(label.rotation)
    c, s = math.cos(angle), math.sin(angle)
    return [x + dx * c - dy * s, y + dx * s + dy * c]


def dimension(
    obj: Container,
    record: DimensionRecord,
    label: Text | None,
    block: str,
    blocks: bool,
    base: EntityData,
) -> EntityData:
    d = obj.dimension
    assert d is not None
    a, b, c, f, tx, ty = obj.block_transform if blocks else obj.transform

    def point(p: Point) -> list[float]:
        x, y = p
        return [a * x + c * y + tx, b * x + f * y + ty]

    kind = _KINDS[d.kind_code]
    points: dict[str, list[float]] = {}
    definition: EntityData = {
        "points": points,
        "measurement": d.measurement,
        "block": block,
    }
    # Preserve the actual child text, including display rounding and overrides.
    # An absent label is not a request to generate a new measurement string.
    definition["text"] = " "
    if label is not None:
        definition.update(text=label.text or " ", text_rotation=label.rotation)
        points["text_midpoint"] = _midpoint(label)
    start, end = point(d.start), point(d.end)
    x, y = d.direction
    vx, vy = a * x + c * y, b * x + f * y
    if kind == "LINEAR":
        points.update(p1=start, p2=end, location=point(d.line_end))
        definition["rotation"] = math.degrees(math.atan2(vy, vx)) % 180
    elif kind == "ORDINATE":
        points.update(location=start, p1=end, p2=point(d.line_end))
        definition["axis"] = "x" if abs(vx) > abs(vy) else "y"
    elif kind in ("RADIAL", "DIAMETER"):
        points.update(location=start, p3=end)
    else:
        assert d.center is not None
        center = point(d.center)
        # VWX traverses the arc from the second ray towards the first.
        cx, cy = d.center
        theta = (
            math.atan2(d.end[1] - cy, d.end[0] - cx) + math.radians(d.measurement) * 0.5
        )
        middle = point(
            (cx + d.offset * math.cos(theta), cy + d.offset * math.sin(theta))
        )
        if a * f - b * c < 0:
            start, end = end, start
        points.update(p1=center, p2=end, p3=center, location=start, p4=middle)
    base["metadata"]["vwx"].update(
        dimension=local_definition(d),
        space=record.space,
        viewport_id=record.viewport_id,
        labels=record.labels,
        label_ids=record.label_ids,
        child_ids=obj.child_ids,
    )
    return base | {"dim_kind": kind, "definition": definition}
