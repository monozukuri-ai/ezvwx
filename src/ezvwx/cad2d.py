"""Convert VWX drawings to cad2d-ir and editable DXF."""

import math
import re
from collections import Counter
from collections.abc import Iterable, Mapping
from dataclasses import replace
from typing import Any

import cad2d_ir
from cad2d_ir import (
    CURRENT_IR_VERSION,
    ImportDiagnostic,
    ImportResult,
)

from ._cad2d_dimension import dimension, local_definition
from ._cad2d_dxf import to_dxf_text, write_dxf
from ._cad2d_geometry import (
    ELLIPSE_FILL_TOLERANCE,
    EntityData,
    conic,
    conic_loop,
    path,
    path_loop,
    strokes,
)
from ._cad2d_image import image_data
from ._cad2d_markers import markers
from ._cad2d_sheet import Selection, paper_data, select, viewport_data
from ._cad2d_style import Paint, attribute_data, style_data
from ._cad2d_text import FontOverride, text_data
from ._cad2d_worksheet import worksheet_data
from ._core import Container, Ellipse, Image, Layer, Line, Polyline, Text, Worksheet
from .document import Document, Entity, Origin, TopPlan

__all__ = ["FontOverride", "to_dxf_text", "to_ir", "to_sheet_ir", "write_dxf"]


def _layer_info(layer: Layer) -> dict[str, Any]:
    return {
        "id": layer.id,
        "name": layer.name,
        "visibility": layer.visibility,
        "scale": layer.scale,
        "sheet_title": layer.sheet_title,
    }


def _layer_names(layers: Iterable[Layer]) -> dict[int, str]:
    """Keep legal names verbatim and retain the original name in metadata."""
    used: set[str] = set()
    names = {}
    for layer in layers:
        label = re.sub(r'[\x00-\x1f<>/\\":;?*|=,]|^\*', "_", layer.name).strip()
        base = label[:200] or f"VWX_Layer_{layer.id}"
        name = base
        i = 0
        while name.casefold() in used or (
            layer.kind == "sheet" and name.casefold() == "model"
        ):
            i += 1
            name = f"{base}_{i}"
        used.add(name.casefold())
        names[layer.id] = name
    return names


def _container_info(c: Container) -> dict[str, Any]:
    info: dict[str, Any] = {
        "id": c.id,
        "kind": c.kind,
        "type_code": c.type_code,
        "name": c.name,
        "definition_id": c.definition_id,
        "can_insert": c.can_insert,
        "path": c.path,
        "class_id": c.class_id,
        "layer_id": c.layer_id,
        "transform": list(c.transform),
        "record_ids": c.record_ids,
        "parameter_record_id": c.parameter_record_id,
        "child_ids": c.child_ids,
        "excluded_ids": c.excluded_ids,
        "entity_count": c.entity_count,
    }
    if c.linked_layer_id is not None:
        info.update(
            linked_layer_id=c.linked_layer_id,
            link_flags=c.link_flags,
            duplicate_of=c.duplicate_of,
        )
    if c.dimension:
        info["dimension"] = local_definition(c.dimension)
    wall = c.wall
    if wall:
        info["wall"] = {
            "start": list(wall.start),
            "end": list(wall.end),
            "thickness": wall.thickness,
            "bottom": wall.bottom,
            "top": wall.top,
            "style_key": wall.style_key,
            "components": [
                {
                    "name": p.name,
                    "class_id": p.class_id,
                    "left": p.left,
                    "right": p.right,
                    "thickness": p.thickness,
                }
                for p in wall.components
            ],
        }
    return info


def _diagnostics(plan: TopPlan) -> list[ImportDiagnostic]:
    result = [
        ImportDiagnostic(
            code=f"vwx.{d.code}",
            severity="warning",
            message=d.message,
            source_id=str(d.first_id),
            source_kind=str(d.type_code),
            action=d.action,
            details={
                "layer_id": d.layer_id,
                "class_id": d.class_id,
                "count": d.count,
                "stream_offset": d.offset,
                "path": d.path,
            },
        )
        for d in plan.diagnostics
    ]
    result.extend(
        ImportDiagnostic(
            code=f"vwx.{issue.code}",
            severity="warning",
            message=issue.message,
            source_id=str(issue.record_id) if issue.record_id is not None else None,
        )
        for issue in plan.issues
    )
    return result


def _insert(obj: Container, name: str) -> EntityData:
    a, b, c, d, x, y = obj.block_transform
    sx = math.hypot(a, b)
    sy = (a * d - b * c) / sx
    return {
        "block": name,
        "insert": [x, y],
        "rotation": math.degrees(math.atan2(b, a)),
        "scale": [sx, sy],
    }


class _Notes:
    """One warning per code, layer and record type, with its number of occurrences."""

    def __init__(self, diagnostics: list[ImportDiagnostic]):
        self.diagnostics = diagnostics
        self.seen: dict[tuple[str, int, int], dict[str, Any]] = {}

    def __bool__(self) -> bool:
        return bool(self.seen)

    def warn(self, obj: Entity | Container, code: str, message: str) -> None:
        key = (code, obj.layer_id, obj.type_code)
        if key not in self.seen:
            details = {
                "layer_id": obj.layer_id,
                "path": obj.path,
                "stream_offset": obj.offset,
                "count": 0,
            }
            self.seen[key] = details
            self.diagnostics.append(
                ImportDiagnostic(
                    code=f"vwx.{code}",
                    severity="warning",
                    message=message,
                    source_id=str(obj.id),
                    source_kind=str(obj.type_code),
                    action="approximated",
                    details=details,
                )
            )
        self.seen[key]["count"] += 1


class _Adapter:
    def __init__(
        self,
        doc: Document,
        selection: Selection,
        font_overrides: Mapping[str, FontOverride],
    ):
        self.doc = doc
        self.font_overrides = font_overrides
        self.selection = selection
        self.plan = plan = selection.model
        self.blocks = plan.block_coordinates
        self.layers = {l.id: l for l in doc.layers}
        self.source_format = (
            "vwx" if hasattr(cad2d_ir, "convert_vwx_file_to_ir") else "unknown"
        )
        self.dimension_count = 0
        self.link_variants: dict[tuple[int, ...], int] = {}
        self.classes = {c.id: c for c in doc.classes}
        self.labels = _layer_names((*doc.design_layers, *doc.sheet_layers))
        self.mask_names: dict[tuple[int, frozenset[int]], str] = {}
        self.model: list[EntityData] = []
        self.definitions: dict[str, EntityData] = {}
        self.tables: dict[str, Any] = {
            "layers": {
                self.labels[l.id]: {"visible": l.id in plan.layer_ids}
                for l in doc.design_layers
            },
            "text_styles": {},
            "linetypes": {},
            "blocks": self.definitions,
        }
        for sheet, _ in selection.paper:
            self.tables["layers"][self.labels[sheet.id]] = {"visible": True}
        self.diagnostics = _diagnostics(plan)
        self.notes = _Notes(self.diagnostics)
        # The style resolver keeps this callback. It belongs to the notes and
        # not to the adapter, so the two do not hold each other alive.
        self.warn = self.notes.warn
        self.paint = Paint(doc, self.tables, self.layers, self.blocks, self.warn)
        self.visits: Counter[int] = Counter()

    def layer_name(self, obj: Entity | Container) -> str:
        mask = self.selection.masks.get(tuple(obj.path))
        if mask is None:
            return self.labels[obj.layer_id]
        key = (obj.layer_id, mask)
        if key not in self.mask_names:
            names = {n.casefold() for n in self.tables["layers"]}
            i = len(self.mask_names) + 1
            while (name := f"{self.labels[obj.layer_id]}_VWX_{i}").casefold() in names:
                i += 1
            self.mask_names[key] = name
            self.tables["layers"][name] = {"visible": True}
        return self.mask_names[key]

    def base(self, obj: Entity | Container) -> EntityData:
        layer = self.layers[obj.layer_id]
        meta: dict[str, Any] = {
            "layer_id": layer.id,
            "layer_name": layer.name,
            "class_id": obj.class_id,
            "class_name": self.classes[obj.class_id].name,
            "parent_id": obj.parent_id,
            "path": obj.path,
            "gray": obj.gray,
            "transform": list(obj.block_transform if self.blocks else obj.transform),
        }
        attributes = obj.attributes
        if attributes:
            meta["attributes"] = attribute_data(attributes)
        self.visits[obj.id] += 1
        suffix = "" if self.visits[obj.id] == 1 else f"-{self.visits[obj.id]}"
        return {
            "id": f"vwx-{obj.id}{suffix}",
            "kind": obj.kind,
            "layer": self.layer_name(obj),
            "metadata": {"vwx": meta},
            "source": {
                "format": self.source_format,
                "id": str(obj.id),
                "kind": str(obj.type_code),
                "metadata": {"native_format": "vwx", "stream_offset": obj.offset},
            },
        }

    def primitive(self, obj: Entity) -> list[EntityData]:
        base = self.base(obj)
        meta = base["metadata"]["vwx"]
        if isinstance(obj, Worksheet):
            return worksheet_data(
                obj, base, self.tables, self.doc.fonts, self.font_overrides, self.warn
            )
        if isinstance(obj, Image):
            return [image_data(obj, base, self.warn)]
        attrs = obj.attributes
        style = attrs.effective if attrs else None
        ink = self.paint.pen(obj, style) if style else {}
        if isinstance(obj, Line):
            return [
                base | ink | {"p1": list(obj.start), "p2": list(obj.end)},
                *markers(obj, base, ink, self.layers[obj.layer_id].scale, self.warn),
            ]
        if isinstance(obj, Text):
            data = text_data(
                obj, self.tables, meta, self.font_overrides, self.paint.text_colors(obj)
            )
            if data.get("kind") == "MTEXT" and obj.vertical_alignment in (2, 4):
                self.warn(
                    obj, "text_alignment", "Approximated MTEXT baseline attachment"
                )
            if any(s.style_bits & ~7 for s in obj.styles):
                self.warn(
                    obj, "text_effect", "Unsupported text effects retained in metadata"
                )
            return [base | ink | data]
        if isinstance(obj, Polyline):
            vertices, hidden = path(obj)
            boundary = path_loop(vertices)
            pieces = strokes(vertices, obj.closed, hidden)
            if hidden:
                meta["hidden_segments"] = hidden
            if obj.approximation:
                base["approximation"] = {
                    "method": "polyline",
                    "source_kind": str(obj.type_code),
                    "segments": len(vertices) - int(not obj.closed),
                    "metadata": {"reason": obj.approximation},
                }
            if obj.type_code == 21:
                meta["controls"] = [
                    {
                        "point": list(c.point),
                        "kind": c.kind,
                        "flags": c.flags,
                        "radius": c.radius,
                        "visible": c.visible,
                        "control": list(c.control) if c.control else None,
                    }
                    for c in obj.controls
                ]
        else:
            pieces = [conic(obj)]
            boundary = conic_loop(obj) if style and style.fill_pattern else None
        fills = self.paint.fill(obj, style, boundary) if style else []
        # A hidden-line cache can hold thousands of disjoint strokes in
        # one path. Repeating all control vertices in each JSON entity would
        # make both serialization and the native export quadratic.
        secondary = base
        if "controls" in meta or "hidden_segments" in meta:
            shared = {
                k: v
                for k, v in meta.items()
                if k not in ("controls", "hidden_segments")
            }
            shared["path_entity_id"] = base["id"]
            secondary = base | {"metadata": {"vwx": shared}}
        result = []
        for n, fill in enumerate(fills):
            part = secondary | fill
            part["id"] = f"{base['id']}-f{n}"
            if isinstance(obj, Ellipse) and obj.radius is None:
                part["approximation"] = {
                    "method": "polyline",
                    "source_kind": "ELLIPSE",
                    "tolerance": ELLIPSE_FILL_TOLERANCE,
                }
                self.warn(
                    obj,
                    "ellipse_fill",
                    "Approximated the fill boundary of an analytical ellipse",
                )
            result.append(part)
        for n, piece in enumerate(pieces):
            part = (secondary if n else base) | ink | piece
            if n:
                part["id"] = f"{base['id']}-s{n}"
            result.append(part)
        result.extend(
            markers(obj, base, ink, self.layers[obj.layer_id].scale, self.warn)
        )
        return result

    def draw(self, plan: TopPlan, output: list[EntityData]) -> None:
        # Record numbers increase among siblings. Sorting paths puts INSERTs
        # between their neighbors and before the first child, even for a
        # definition whose own record occurs earlier in the stream.
        objects: list[Container | Entity] = list(plan.entities)
        link_ids = {c.id for c in plan.containers if c.kind == "LAYER_LINK"}
        dim_paths = {
            tuple(c.path) for c in plan.dimensions if c.entity_count and c.dimension
        }
        labels: dict[tuple[int, ...], Text] = {}
        if dim_paths:
            for text in plan.entities:
                if isinstance(text, Text):
                    path_ids = tuple(text.path)
                    for n in range(len(path_ids) - 1, 1, -1):
                        if path_ids[:n] in dim_paths:
                            labels.setdefault(path_ids[:n], text)
                            break
        objects.extend(
            c
            for c in plan.containers
            if c.entity_count
            and ((self.blocks and c.kind == "INSERT") or tuple(c.path) in dim_paths)
        )
        targets: dict[tuple[int, ...], list[EntityData]] = {(): output}
        for obj in sorted(objects, key=lambda x: x.path):
            prefix = tuple(obj.path)
            depth = obj.block_depth if self.blocks else 0
            dest = targets.get(prefix[:depth])
            if dest is None:
                # This instance's definition was already emitted.
                continue
            if dim_paths:
                for n in range(len(prefix) - 1, depth, -1):
                    if prefix[:n] in dim_paths:
                        dest = targets[prefix[:n]]
                        break
            if isinstance(obj, Container):
                if obj.kind == "DIMENSION":
                    self.dimension_count += 1
                    name = f"*D{self.dimension_count}"
                    dest.append(
                        dimension(
                            obj,
                            self.doc.dimensions[obj.id],
                            labels.get(prefix),
                            name,
                            self.blocks,
                            self.base(obj),
                        )
                    )
                    # Keep the drawing exactly once in the anonymous dimension block.
                    cache: list[EntityData] = []
                    self.definitions[name] = {
                        "base_point": [0.0, 0.0],
                        "entities": cache,
                    }
                    targets[prefix] = cache
                    continue
                if not obj.can_insert:
                    self.warn(
                        obj,
                        "flattened_symbol",
                        "Expanded a skewed symbol in its parent coordinates to preserve geometry",
                    )
                    continue
                name = f"VWX_{obj.definition_id}_{obj.layer_id}" + (
                    "_gray" if obj.gray else ""
                )
                # The same symbol can have a different subset of visible
                # children in annotations of two viewports on one sheet.
                if plan.space == "paper" and obj.root_id in self.doc.viewports:
                    name += f"_vp{obj.root_id}"
                if link_ids:
                    # References of the same symbol can be clipped by different
                    # class settings in a nested design layer viewport.
                    # Keep names short even for deep nesting.
                    links = tuple(i for i in prefix if i in link_ids)
                    if links:
                        name += f"_link{self.link_variants.setdefault(links, len(self.link_variants) + 1)}"
                base = self.base(obj)
                base["metadata"]["vwx"].update(
                    name=obj.name, definition_id=obj.definition_id
                )
                dest.append(base | _insert(obj, name))
                if name not in self.definitions:
                    block: list[EntityData] = []
                    self.definitions[name] = {
                        "base_point": [0.0, 0.0],
                        "entities": block,
                        "metadata": {
                            "vwx": {
                                "name": obj.name,
                                "definition_id": obj.definition_id,
                                "representative_path": obj.path,
                            }
                        },
                    }
                    targets[tuple(obj.path)] = block
            else:
                dest.extend(self.primitive(obj))

    def layouts(self) -> list[EntityData]:
        layouts: list[EntityData] = []
        lookup = {s.id: i for i, s in enumerate(self.doc.sheets, 1)}
        for sheet, plan in self.selection.paper:
            entities: list[EntityData] = []
            self.diagnostics.extend(
                _diagnostics(
                    replace(
                        plan,
                        issues=tuple(
                            i for i in plan.issues if i not in self.doc.issues
                        ),
                    )
                )
            )
            self.draw(plan, entities)
            views = []
            for v in sheet.viewports:
                model = self.selection.views.get(v.id)
                if model is not None:
                    # Warnings for the default plan were already reported. Keep
                    # new occurrences revealed by visibility overrides.
                    self.diagnostics.extend(
                        _diagnostics(
                            replace(
                                model,
                                issues=(),
                                diagnostics=tuple(
                                    d
                                    for d in model.diagnostics
                                    if d not in self.plan.diagnostics
                                ),
                            )
                        )
                    )
                frozen = [
                    self.labels[l.id]
                    for l in self.doc.design_layers
                    if model is None or l.id not in model.layer_ids
                ]
                frozen.extend(
                    name
                    for (_, mask), name in self.mask_names.items()
                    if v.id not in mask
                )
                views.append(
                    viewport_data(
                        self.doc,
                        v,
                        model,
                        self.labels[sheet.id],
                        frozen,
                        self.source_format,
                    )
                )
            name = self.labels[sheet.id]
            layout = paper_data(sheet, plan, lookup[sheet.id], name, entities, views)
            layout["metadata"]["vwx"]["containers"] = [
                _container_info(c) for c in plan.containers
            ]
            layouts.append(layout)
        return layouts

    def status(self, layouts: list[EntityData]) -> str:
        if not layouts:
            return (
                "partial"
                if self.notes and self.plan.status == "ok"
                else self.plan.status
            )
        if self.model or any(l["entities"] for l in layouts):
            return "partial" if self.diagnostics else "ok"
        if self.diagnostics or self.plan.skipped_direct_objects:
            return "unsupported"
        return (
            "hidden"
            if self.plan.hidden_count
            or any(p.hidden_count for _, p in self.selection.paper)
            else "empty"
        )

    def result(self) -> ImportResult:
        self.draw(self.plan, self.model)
        layouts = self.layouts()
        doc = self.doc
        plan = self.plan
        source_tables = {
            "display_unit": doc.units.display_name,
            "saved_unit_name": doc.units.name,
            "unit_format_code": doc.units.format_code,
            "unit_symbol": doc.units.symbol,
            "user_origin": list(doc.user_origin),
            "origin": plan.origin,
            "units_per_inch": doc.units.units_per_inch,
            "design_layers": [
                _layer_info(l) | {"ir_name": self.labels[l.id]}
                for l in doc.design_layers
            ],
            "sheet_layers": [_layer_info(l) for l in doc.sheet_layers],
            "design_viewports": [
                {
                    "id": v.id,
                    "settings_id": v.settings_id,
                    "link_ids": v.link_ids,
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
                        {
                            "class_id": c.class_id,
                            "visibility": c.visibility,
                            "flags": c.flags,
                        }
                        for c in v.classes
                    ],
                }
                for v in doc.design_viewports.values()
            ],
            "classes": [
                {
                    "id": c.id,
                    "name": c.name,
                    "visibility": c.visibility,
                    "style": style_data(c.style) if c.style else None,
                }
                for c in doc.classes
            ],
            "containers": [_container_info(c) for c in plan.containers],
            "symbol_definitions": [
                {"id": d.id, "key": d.key, "name": d.name, "child_ids": d.child_ids}
                for d in doc.symbol_definitions.values()
            ],
            "colors": self.paint.palette,
            "hatches": self.paint.patterns,
            "fill_types": {str(k): v for k, v in doc.fills.items()},
        }
        document: EntityData = {
            "format": "cad2d-ir",
            "version": CURRENT_IR_VERSION,
            "source": {
                "format": self.source_format,
                "version": doc.version_text,
                "sha256": doc.sha256,
                "metadata": {"native_format": "vwx", "layout": doc.layout},
            },
            "header": {
                "units": "mm",
                "angle_unit": "deg",
                "coord_space": "world",
                "metadata": {"vwx": source_tables},
            },
            "tables": self.tables,
            "entities": self.model,
        }
        if layouts:
            document["layouts"] = layouts
        status = self.status(layouts)
        return ImportResult(
            document=document,
            diagnostics=self.diagnostics,
            statistics={
                "status": status,
                "completeness": "partial"
                if status in ("partial", "unsupported")
                else "complete",
                "layouts": len(layouts),
                "viewports": sum(len(l["viewports"]) for l in layouts),
                "projected_viewports": len(self.selection.views),
                "paper_entities": sum(len(l["entities"]) for l in layouts),
                "paper_direct_objects": sum(
                    len(p.objects) for _, p in self.selection.paper
                ),
                "skipped_paper_objects": sum(
                    p.skipped_direct_objects for _, p in self.selection.paper
                ),
                "entities": len(self.model),
                "by_kind": dict(Counter(e["kind"] for e in self.model)),
                "direct_objects": len(plan.objects),
                "skipped_direct_objects": plan.skipped_direct_objects,
                "expanded_primitives": len(plan.entities),
                "containers": len(plan.containers),
                "dimensions": self.dimension_count,
                "blocks": len(self.definitions),
                "block_entities": sum(
                    len(b["entities"]) for b in self.definitions.values()
                ),
                "hidden_class_objects": plan.hidden_count,
                "excluded_non_plan_objects": plan.non_plan_count,
            },
        )


def to_ir(
    doc: Document,
    layer_ids: Iterable[int] | None = None,
    *,
    sheet_ids: Iterable[int] | None = None,
    preserve_symbols: bool = True,
    origin: Origin = "internal",
    font_overrides: Mapping[str, FontOverride] | None = None,
) -> ImportResult:
    """Convert plan geometry into cad2d-ir. Keep symbol placements by default.

    Layer and class IDs, original paths, saved and effective attributes, as well
    as wall and plug-in references remain available in VWX metadata.
    Optional overrides map a saved family to a target family and height ratio.
    No local font lookup or replacement is performed by default.
    Choose origin="user" for model coordinates relative to the VWX user origin.
    sheet_ids adds paper layouts and the design layers used by their viewports.
    By default only the selected design layers are converted.
    """
    selection = select(doc, layer_ids, sheet_ids, preserve_symbols, origin)
    return _Adapter(doc, selection, font_overrides or {}).result()


def to_sheet_ir(
    doc: Document,
    sheet_id: int,
    *,
    preserve_symbols: bool = True,
    origin: Origin = "internal",
    font_overrides: Mapping[str, FontOverride] | None = None,
) -> ImportResult:
    """One sheet plus the model geometry required by its visible plan windows."""
    return to_ir(
        doc,
        (),
        sheet_ids=(sheet_id,),
        preserve_symbols=preserve_symbols,
        origin=origin,
        font_overrides=font_overrides,
    )
