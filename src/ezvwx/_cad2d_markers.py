"""Resolved stroke-end graphics for linear and circular dimension caches."""

import math

from ._cad2d_geometry import EntityData
from ._cad2d_style import Warn
from ._core import Ellipse, Line, Marker, Polyline

Point = tuple[float, float]


def _metadata(mark: Marker) -> EntityData:
    return {
        "style": mark.style,
        "visible": mark.visible,
        "visibility_code": mark.visibility_code,
        "size_mm": mark.size_mm,
        "width_mm": mark.width_mm,
        "angle_deg": mark.angle_deg,
        "thickness": mark.thickness,
        "thickness_basis": mark.thickness_basis,
    }


def _endpoint(obj: Line | Ellipse | Polyline, end: bool) -> tuple[Point, Point] | None:
    """Endpoint and inward tangent. Preserve the drawing direction of arcs."""
    if isinstance(obj, Line):
        p, q = (obj.end, obj.start) if end else (obj.start, obj.end)
        return p, (q[0] - p[0], q[1] - p[1])
    if isinstance(obj, Polyline):
        vertices = obj.vertices
        if len(vertices) < 2 or obj.closed:
            return None
        a, b = (vertices[-1], vertices[-2]) if end else (vertices[0], vertices[1])
        angle = -2 * math.atan(-b.bulge if end else a.bulge)
        c, s = math.cos(angle), math.sin(angle)
        dx, dy = b.point[0] - a.point[0], b.point[1] - a.point[1]
        return a.point, (dx * c - dy * s, dx * s + dy * c)
    angle = math.radians(obj.start_deg + (obj.sweep_deg if end else 0))
    sign = math.copysign(-1.0, obj.sweep_deg) * (-1 if end else 1)
    c, s = math.cos(angle), math.sin(angle)
    u, v = obj.axis_x, obj.axis_y
    return (
        (obj.center[0] + u[0] * c + v[0] * s, obj.center[1] + u[1] * c + v[1] * s),
        (sign * (v[0] * c - u[0] * s), sign * (v[1] * c - u[1] * s)),
    )


def markers(
    obj: Line | Ellipse | Polyline,
    base: EntityData,
    ink: EntityData,
    scale: float,
    warn: Warn,
) -> list[EntityData]:
    pair = obj.markers
    if pair is None:
        return []
    base["metadata"]["vwx"]["markers"] = [_metadata(pair.start), _metadata(pair.end)]
    result = []
    for i, mark in enumerate((pair.start, pair.end)):
        if not mark.visible:
            continue
        axis = _endpoint(obj, bool(i))
        if axis is None or not (length := math.hypot(*axis[1])):
            warn(obj, "marker_axis", "No direction for the saved endpoint marker")
            continue
        (x, y), (u, v) = axis
        u, v = u / length, v / length

        def at(
            along: float, across: float, origin: Point = (x, y), unit: Point = (u, v)
        ) -> list[float]:
            return [
                origin[0] + along * unit[0] - across * unit[1],
                origin[1] + along * unit[1] + across * unit[0],
            ]

        shape = base | {k: ink[k] for k in ("color", "visible") if k in ink}
        shape["id"] = f"{base['id']}-m{i}"
        size = scale * mark.size_mm
        angle = math.radians(mark.angle_deg)
        if (mark.style == 0x500 and 0 < mark.angle_deg < 90) or (
            mark.style == 0x10C and mark.angle_deg == 0 and mark.width_mm > 0
        ):
            if mark.style == 0x500:
                # Both legs meet at the tip. There is no closing edge.
                start, end, half = 0.0, size, size * math.tan(angle)
            else:
                # Parallel strokes centered on the endpoint of the stair path.
                start, end, half = -size / 2, size / 2, scale * mark.width_mm / 2
            if mark.thickness_basis:
                warn(
                    obj,
                    "marker_weight",
                    "Used the parent stroke weight for a two-line endpoint marker",
                )
            if "lineweight_mm" in ink:
                shape["lineweight_mm"] = ink["lineweight_mm"]
            for n, side in enumerate((-half, half)):
                result.append(
                    shape
                    | {
                        "kind": "LINE",
                        "id": f"{shape['id']}-{n}",
                        "p1": at(start, 0 if mark.style == 0x500 else side),
                        "p2": at(end, side),
                    }
                )
            continue
        if mark.style == 0x103:
            dx = 0.5 * size * math.cos(angle)
            dy = 0.5 * size * math.sin(angle)
            shape.update(kind="LINE", p1=at(-dx, -dy), p2=at(dx, dy))
            if "lineweight_mm" in ink:
                shape["lineweight_mm"] = ink["lineweight_mm"]
        else:
            if mark.style == 0 and 0 < mark.angle_deg < 90:
                half = size * math.tan(angle)
                vertices = [at(0, 0), at(size, -half), at(size, half)]
            elif mark.style == 2 and mark.width_mm > 0:
                width = scale * mark.width_mm
                if width == size:
                    bulge = math.tan(math.pi / 8)
                    vertices = [
                        at(dx * size * 0.5, dy * size * 0.5) + [bulge]
                        for dx, dy in ((1, 0), (0, 1), (-1, 0), (0, -1))
                    ]
                else:
                    warn(
                        obj,
                        "marker_oval",
                        "Approximated an unequal-width round marker as an ellipse",
                    )
                    vertices = [
                        at(
                            0.5 * size * math.cos(t * math.pi / 16),
                            0.5 * width * math.sin(t * math.pi / 16),
                        )
                        for t in range(32)
                    ]
            else:
                warn(
                    obj,
                    "marker_style",
                    "Unsupported endpoint marker retained in metadata",
                )
                continue
            shape.update(
                kind="HATCH",
                solid=True,
                loops=[{"vertices": vertices, "is_outer": True}],
            )
        result.append(shape)
    return result
