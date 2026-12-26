"""Plan geometry in cad2d-ir 0.19.1 coordinates."""

import math
from typing import Any

from ._core import Ellipse, Polyline

Vertex = list[float]
EntityData = dict[str, Any]
ELLIPSE_FILL_TOLERANCE = 0.001


def conic(obj: Ellipse) -> EntityData:
    """Keep the directed sweep, including reflections and zero crossings."""
    center = list(obj.center)
    if obj.radius is not None:
        result = {"center": center, "radius": obj.radius}
        if obj.kind == "ARC":
            assert obj.start_angle is not None and obj.sweep_angle is not None
            result.update(
                start_angle=obj.start_angle,
                end_angle=(obj.start_angle + obj.sweep_angle) % 360,
                ccw=obj.sweep_angle > 0,
            )
        return result

    # Rotate the parameter frame to the longer principal axis. A rotated
    # ellipse inside a non-uniform INSERT may have non-orthogonal saved axes.
    a, b = obj.axis_x
    c, d = obj.axis_y
    phi = 0.5 * math.atan2(2 * (a * c + b * d), a * a + b * b - c * c - d * d)
    cs, sn = math.cos(phi), math.sin(phi)
    major = [a * cs + c * sn, b * cs + d * sn]
    det = a * d - b * c
    radius = math.hypot(*major)
    ratio = min(1.0, abs(det) / radius / radius)
    if math.isclose(abs(obj.sweep_deg), 360.0, rel_tol=0.0, abs_tol=1e-8):
        start, end, ccw = 0.0, math.tau, True
    else:
        sign = math.copysign(1.0, det)
        start = ((math.radians(obj.start_deg) - phi) * sign) % math.tau
        delta = math.radians(obj.sweep_deg) * sign
        end, ccw = (start + delta) % math.tau, delta > 0
    return {
        "center": center,
        "major_axis": major,
        "ratio": ratio,
        "start_param": start,
        "end_param": end,
        "ccw": ccw,
    }


def conic_loop(obj: Ellipse) -> list[Vertex] | None:
    """Only full conics have an unambiguous enclosed region."""
    if abs(abs(obj.sweep_deg) - 360) > 1e-8:
        return None
    x, y = obj.center
    if obj.radius is not None:
        r, t = obj.radius, math.tan(math.pi / 8)
        return [[x + r, y, t], [x, y + r, t], [x - r, y, t], [x, y - r, t]]
    a, b = obj.axis_x
    c, d = obj.axis_y
    # Interpolation error <= max(|point''|) * dt**2 / 8. Use a cap to
    # avoid unlimited expansion for a large ellipse with a tiny tolerance.
    n = math.tau * math.sqrt(math.hypot(a, b, c, d) / (8 * ELLIPSE_FILL_TOLERANCE))
    if not math.isfinite(n) or n > 65536:
        return None
    count = max(8, math.ceil(n))
    loop = []
    for i in range(count):
        angle = math.tau * i / count
        cs, sn = math.cos(angle), math.sin(angle)
        loop.append([x + a * cs + c * sn, y + b * cs + d * sn])
    return loop


def _half_arc(vertices: list[Vertex]) -> list[Vertex]:
    # An IR hatch needs three vertices, even for a circle made of two arcs.
    result = []
    for i, v in enumerate(vertices):
        if len(v) == 2 or not v[2]:
            result.append(v)
            continue
        x, y, t = v
        u, w = vertices[1 - i][:2]
        half = math.tan(math.atan(t) / 2)
        result.extend(
            [[x, y, half], [(x + u + (w - y) * t) / 2, (y + w - (u - x) * t) / 2, half]]
        )
    return result


def path(obj: Polyline) -> tuple[list[Vertex], list[int]]:
    vertices = []
    hidden = []
    raw = obj.vertices
    for i, v in enumerate(raw):
        pt = list(v.point)
        if v.bulge:
            pt.append(v.bulge)
        vertices.append(pt)
        if not v.visible and (obj.closed or i + 1 < len(raw)):
            hidden.append(i)
    return vertices, hidden


def path_loop(vertices: list[Vertex]) -> list[Vertex] | None:
    if len(vertices) > 2:
        return vertices
    loop = _half_arc(vertices)
    return loop if len(loop) >= 3 else None


def strokes(
    vertices: list[Vertex], closed: bool, hidden: list[int]
) -> list[EntityData]:
    """Split hidden segments without closing across the gap."""
    if not hidden:
        return [{"vertices": vertices, "closed": closed}]
    count = len(vertices) if closed else len(vertices) - 1
    if len(hidden) == count:
        # Keep an editable construction path, explicitly invisible in DXF.
        return [{"vertices": vertices, "closed": closed, "visible": False}]
    gaps = set(hidden)
    first = (hidden[0] + 1) % count if closed else 0
    result = []
    run: list[Vertex] = []
    for delta in range(count):
        i = (first + delta) % count
        if i in gaps:
            run = []
            continue
        run.append(vertices[i])
        if (not closed and i + 1 == count) or (i + 1) % count in gaps:
            run.append(vertices[(i + 1) % len(vertices)][:2])
            result.append({"vertices": run, "closed": False})
            run = []
    return result
