"""Prepare shared model geometry, sheet graphics and viewport windows."""

import math
from collections import defaultdict
from collections.abc import Iterable, Iterator
from dataclasses import dataclass, field, replace

from ._cad2d_geometry import EntityData
from ._core import Ellipse, Image, Line, Polyline, Sheet, Text, Viewport, Worksheet
from .document import Document, DocumentIssue, Entity, Origin, TopPlan

Point = tuple[float, float]
Bounds = tuple[float, float, float, float]
Path = tuple[int, ...]


@dataclass
class Selection:
    model: TopPlan
    paper: list[tuple[Sheet, TopPlan]]
    views: dict[int, TopPlan]
    # Normally each design layer can be frozen as a unit. When per-view
    # class changes hide just a subset, separate only the affected geometry.
    masks: dict[Path, frozenset[int]] = field(default_factory=dict)

    def repartition(self) -> None:
        """Use one instance per path even when a class is visible in only one view."""
        base = self.model
        primitives = {tuple(e.path): e for e in base.entities}
        groups = {tuple(c.path): c for c in base.containers}
        contexts: dict[Path, set[int]] = defaultdict(set)
        by_layer: dict[int, set[int]] = defaultdict(set)
        different_gray = False
        for view_id, view in self.views.items():
            for layer in view.layer_ids:
                by_layer[layer].add(view_id)
            for entity in view.entities:
                key = tuple(entity.path)
                different_gray |= primitives.setdefault(key, entity).gray != entity.gray
                contexts[key].add(view_id)
            for group in view.containers:
                key = tuple(group.path)
                groups.setdefault(key, group)
                contexts[key].add(view_id)
        for key in primitives.keys() | groups.keys():
            mask = contexts.get(key, set())
            if mask != by_layer[key[0]]:
                self.masks[key] = frozenset(mask)
        issues = list(base.issues)
        if different_gray:
            issues.append(
                DocumentIssue(
                    "viewport_gray",
                    "Per-viewport gray overrides share the first resolved color in model space",
                )
            )
        if len(primitives) > len(base.entities):
            issues.append(
                DocumentIssue(
                    "viewport_only_geometry",
                    "Model includes geometry revealed by viewport class overrides",
                )
            )
        self.model = replace(
            base,
            entities=tuple(primitives.values()),
            containers=tuple(groups.values()),
            issues=tuple(issues),
        )


def select(
    doc: Document,
    layer_ids: Iterable[int] | None,
    sheet_ids: Iterable[int] | None,
    blocks: bool,
    origin: Origin,
) -> Selection:
    """A sheet brings in its own visible design layers, even when hidden globally."""
    sheets = {s.id: s for s in doc.sheets}
    requested = list(dict.fromkeys(() if sheet_ids is None else sheet_ids))
    unknown = set(requested) - sheets.keys()
    if unknown:
        raise ValueError(f"Unknown sheet IDs: {unknown}")
    paper = [
        (sheets[i], doc.sheet_plan(i, block_coordinates=blocks)) for i in requested
    ]
    views = {
        view_id: doc.viewport_plan(
            view_id, paper_coordinates=False, origin=origin, block_coordinates=blocks
        )
        for _, plan in paper
        for view_id in plan.projected_viewport_ids
    }
    wanted = None if layer_ids is None else set(layer_ids)
    if views:
        if wanted is None:
            wanted = {
                l.id for l in doc.design_layers if l.visibility in ("visible", "gray")
            }
        for view in views.values():
            wanted.update(view.layer_ids)
    model = doc.top_plan(wanted, block_coordinates=blocks, origin=origin)
    plans = [model, *(p for _, p in paper), *views.values()]
    # A cyclic definition or a definition shown differently on two sheets
    # cannot be represented by sharing a single INSERT and definition.
    if blocks and any(
        d.code
        in {"symbol_cycle", "layer_link_cycle", "depth_limit", "invalid_placement"}
        for p in plans
        for d in p.diagnostics
    ):
        return select(doc, model.layer_ids, requested, False, origin)
    result = Selection(model, paper, views)
    if views:
        result.repartition()
        if blocks and result.masks:
            resolved = select(doc, model.layer_ids, requested, False, origin)
            if any(c.kind == "INSERT" for c in model.containers):
                resolved.model = replace(
                    resolved.model,
                    issues=(
                        *resolved.model.issues,
                        DocumentIssue(
                            "viewport_symbols",
                            "Expanded symbol definitions to preserve viewport class visibility",
                        ),
                    ),
                )
            return resolved
    return result


def _anchors(obj: Entity) -> Iterator[Point]:
    if isinstance(obj, Line):
        yield obj.start
        yield obj.end
    elif isinstance(obj, Text):
        x, y = obj.insert
        # A conservative rectangle includes rotated text in uncropped views.
        # The saved box may itself be unavailable on old records.
        a = math.radians(obj.rotation)
        c, s = abs(math.cos(a)), abs(math.sin(a))
        w, h = obj.width or obj.height, obj.box_height or obj.height
        dx, dy = c * w + s * h, s * w + c * h
        yield x - dx, y - dy
        yield x + dx, y + dy
    elif isinstance(obj, Polyline):
        vertices = obj.vertices
        for i, vertex in enumerate(vertices):
            yield vertex.point
            if vertex.bulge and (i + 1 < len(vertices) or obj.closed):
                end = vertices[(i + 1) % len(vertices)].point
                # A circular segment fits inside the chord's bounding box
                # expanded by its sagitta, for either winding direction.
                margin = abs(vertex.bulge) * math.dist(vertex.point, end) * 0.5
                for x, y in (vertex.point, end):
                    yield x - margin, y - margin
                    yield x + margin, y + margin
    elif isinstance(obj, Ellipse):
        # Retain the parametric extrema that belong to this directed arc.
        angles = [obj.start_deg, obj.start_deg + obj.sweep_deg]
        for a, b in zip(obj.axis_x, obj.axis_y):
            start = math.degrees(math.atan2(b, a))
            for t in (start, start + 180):
                if (
                    math.copysign(1.0, obj.sweep_deg) * (t - obj.start_deg)
                ) % 360 <= abs(obj.sweep_deg):
                    angles.append(t)
        for angle in angles:
            t = math.radians(angle)
            x, y = obj.center
            yield (
                x + obj.axis_x[0] * math.cos(t) + obj.axis_y[0] * math.sin(t),
                y + obj.axis_x[1] * math.cos(t) + obj.axis_y[1] * math.sin(t),
            )
    elif isinstance(obj, (Image, Worksheet)):
        x, y = obj.origin
        a, b = obj.axis_x
        c, d = obj.axis_y
        yield from ((x, y), (x + a, y + b), (x + c, y + d), (x + a + c, y + b + d))


def _window(doc: Document, view: Viewport, projected: bool) -> Bounds:
    if view.crop_bounds is not None:
        return view.crop_bounds
    # Saved extents can be stale. A viewport with no crop must not hide
    # geometry just because it extends beyond the saved rectangle.
    x, y, r, t = view.bounds
    if projected:
        for e in doc.viewport_plan(view.id).entities:
            for u, v in _anchors(e):
                x, y, r, t = min(x, u), min(y, v), max(r, u), max(t, v)
    if r <= x or t <= y:
        # DXF and IR have no zero-width window. Retain the raw bounds in metadata.
        x, y, r, t = x - 0.5, y - 0.5, r + 0.5, t + 0.5
    return x, y, r, t


def _viewport_data(v: Viewport) -> EntityData:
    return {
        "id": v.id,
        "name": v.name,
        "title": v.title,
        "class_id": v.class_id,
        "scale": v.scale,
        "bounds": list(v.bounds),
        "center": list(v.center),
        "model_center": list(v.model_center) if v.model_center else None,
        "shift": list(v.shift),
        "projection": v.projection,
        "render_mode": v.render_mode,
        "use_embedded_classes": v.use_embedded_classes,
        "plan_matrix": list(v.plan_matrix),
        "view_matrix": list(v.view_matrix),
        "view_translation": list(v.view_translation),
        "model_to_sheet": list(v.model_to_sheet) if v.model_to_sheet else None,
        "annotation_to_sheet": list(v.annotation_to_sheet),
        "cache_to_sheet": list(v.cache_to_sheet),
        "layers": [
            {
                "key": l.key,
                "layer_id": l.layer_id,
                "visibility": l.visibility,
                "flags": l.flags,
            }
            for l in v.layers
        ],
        "classes": [
            {"class_id": c.class_id, "visibility": c.visibility, "flags": c.flags}
            for c in v.classes
        ],
        "annotation_ids": v.annotation_ids,
        "crop_ids": v.crop_ids,
        "cache_ids": v.cache_ids,
        "crop_bounds": list(v.crop_bounds) if v.crop_bounds else None,
    }


def viewport_data(
    doc: Document,
    view: Viewport,
    model: TopPlan | None,
    layer: str,
    frozen: list[str],
    source_format: str,
) -> EntityData:
    projected = model is not None and view.model_to_sheet is not None
    x, y, r, t = _window(doc, view, projected)
    u, v = (x + r) / 2, (y + t) / 2
    data: EntityData = {
        "id": f"vwx-{view.id}",
        "center": [u, v],
        "width": r - x,
        "height": t - y,
        "visible": projected,
        "layer": layer,
        "frozen_layers": frozen,
        "source": {
            "format": source_format,
            "id": str(view.id),
            "kind": "122",
            "metadata": {"native_format": "vwx"},
        },
        "metadata": {"vwx": _viewport_data(view)},
    }
    if model is not None and view.model_to_sheet is not None:
        a, b, c, d, tx, ty = view.model_to_sheet
        det = a * d - b * c
        ox, oy = doc.user_origin if model.origin == "user" else (0.0, 0.0)
        data.update(
            view_center=[
                (d * (u - tx) - c * (v - ty)) / det - ox,
                (a * (v - ty) - b * (u - tx)) / det - oy,
            ],
            view_height=(t - y) * view.scale,
            rotation=math.degrees(math.atan2(b, a)),
        )
        data["metadata"]["vwx"]["status"] = model.status
    return data


def paper_data(
    sheet: Sheet,
    plan: TopPlan,
    tab: int,
    name: str,
    entities: list[EntityData],
    views: list[EntityData],
) -> EntityData:
    paper: EntityData = {"units": "mm"}
    size = sheet.paper_size_mm or sheet.page_size_mm
    if size:
        paper["size_mm"] = list(size)
    if sheet.margins_mm:
        paper["margins_mm"] = list(sheet.margins_mm)
    return {
        "name": name,
        "tab_order": tab,
        "entities": entities,
        "viewports": views,
        "paper": paper,
        "metadata": {
            "vwx": {
                "id": sheet.id,
                "name": sheet.name,
                "title": sheet.title,
                "child_ids": sheet.child_ids,
                "page_center_mm": list(sheet.page_center_mm)
                if sheet.page_center_mm
                else None,
                "page_size_mm": list(sheet.page_size_mm)
                if sheet.page_size_mm
                else None,
                "paper_size_mm": list(sheet.paper_size_mm)
                if sheet.paper_size_mm
                else None,
                "status": plan.status,
            }
        },
    }
