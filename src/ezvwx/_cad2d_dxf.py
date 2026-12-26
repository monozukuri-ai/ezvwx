"""AC1024 export using the cad2d-ir entity writer and VWX-specific placement."""

import base64
import io
import math
from collections.abc import Iterator
from dataclasses import replace
from os import PathLike
from pathlib import Path
from typing import Any

from cad2d_ir import ImportResult, IrToDxfResult, convert_ir_to_dxf_text

from ._cad2d_geometry import EntityData
from ._cad2d_image import image_name

DocumentData = dict[str, Any]


def _scopes(doc: DocumentData) -> Iterator[tuple[str, list[EntityData]]]:
    yield "modelspace", doc["entities"]
    for key, block in doc["tables"].get("blocks", {}).items():
        yield "block:" + key, block["entities"]
    for layout in doc.get("layouts", ()):
        yield "layout:" + layout["name"], layout["entities"]


def _with_paper_blocks(doc: DocumentData) -> tuple[DocumentData, dict[str, EntityData]]:
    """Pass each paper entity through the same writer without losing later sheets.

    cad2d-ir exports a single paper layout. Temporary blocks give every sheet a
    distinct scope in one drawing, sharing the model, styles and handle space.
    They are removed as soon as the entities move to their destination layouts.
    """
    if not doc.get("layouts"):
        return doc, {}
    blocks = doc["tables"].get("blocks", {}).copy()
    taken = {name.casefold() for name in blocks}
    sheets = {}
    for n, layout in enumerate(doc["layouts"], 1):
        key = f"VWX_Paper_{n}"
        while key.casefold() in taken:
            key += "_"
        taken.add(key.casefold())
        sheets[key] = layout
        blocks[key] = {"base_point": [0.0, 0.0], "entities": layout["entities"]}
    model = doc.copy()
    del model["layouts"]
    model["tables"] = doc["tables"] | {"blocks": blocks}
    return model, sheets


def _add_view(layout: Any, view: EntityData, layer: str, order: int) -> None:
    enabled = view["visible"]
    angle = view.get("rotation", 0.0)
    x, y = view["view_center"] if enabled else view["center"]
    # DXF stores the center in the rotated display coordinate system.
    a = math.radians(angle)
    c, s = math.cos(a), math.sin(a)
    entity = layout.add_viewport(
        center=view["center"],
        size=(view["width"], view["height"]),
        view_center_point=(c * x - s * y, s * x + c * y),
        view_height=view.get("view_height", view["height"]),
        status=order if enabled else 0,
        dxfattribs={
            "layer": layer,
            "view_twist_angle": angle,
            "flags": 0x8060 if enabled else 0x28060,
        },
    )
    # 1 is the paper viewport. Some ezdxf versions count the newly
    # inserted viewport when assigning an ID and leave a gap at 2.
    entity.dxf.id = order
    entity.frozen_layers = view["frozen_layers"]


def _place_layouts(drawing: Any, sheets: dict[str, EntityData]) -> None:
    # The viewport outlines are editing aids. Paper graphics including
    # annotations and stored elevations stay on the original sheet layer.
    outline = "VWX_Viewports"
    while outline in drawing.layers:
        outline += "_"
    drawing.layers.add(outline, plot=False)
    for n, (key, sheet) in enumerate(sheets.items(), 1):
        name = sheet["name"]
        if n == 1:
            original = drawing.layout().name
            if original != name:
                if original.casefold() == name.casefold():
                    # ezdxf treats even case-only renames as a collision.
                    drawing.layouts.rename(original, key)
                    original = key
                drawing.layouts.rename(original, name)
            layout = drawing.layout(name)
        else:
            layout = drawing.layouts.new(name)
        layout.dxf_layout.dxf.taborder = n
        meta = sheet["metadata"]["vwx"]
        paper = sheet["paper"]
        if "size_mm" in paper:
            width, height = paper["size_mm"]
            cx, cy = meta["page_center_mm"] or (0.0, 0.0)
            left, bottom, right, top = paper.get("margins_mm", (0.0, 0.0, 0.0, 0.0))
            origin = ((width - left - right) / 2 - cx, (height - bottom - top) / 2 - cy)
            layout.page_setup(
                size=(width, height),
                margins=(top, right, bottom, left),
                units="mm",
                offset=origin,
                scale=(1.0, 1.0),
                name="VWX",
            )
        else:
            layout.reset_viewports()
        for i, view in enumerate(sheet["viewports"], 2):
            _add_view(layout, view, outline, i)
        block = drawing.blocks.get(key)
        for e in list(block):
            block.move_to_layout(e, layout)
        drawing.blocks.delete_block(key, safe=False)
    drawing.header["$TILEMODE"] = 0


def _image(entity: Any, meta: EntityData) -> None:
    width, height = meta["pixels"]
    entity.dxf.image_size = (width, height)
    entity.dxf.u_pixel = (*[a / width for a in meta["axis_x"]], 0)
    entity.dxf.v_pixel = (*[a / height for a in meta["axis_y"]], 0)
    if entity.image_def is not None:
        entity.image_def.dxf.image_size = (width, height)

    def pixel(x: float, y: float) -> tuple[float, float]:
        return x * width - 0.5, (1 - y) * height - 0.5

    if "crop_vertices" in meta:
        entity.set_boundary_path([pixel(x, y) for x, y, _ in meta["crop_vertices"]])
    elif "crop_ellipse" in meta:
        (x, y), (a, b), (c, d) = meta["crop_ellipse"]
        path = []
        for i in range(64):
            t = -math.tau * i / 64
            path.append(
                pixel(
                    x + a * math.cos(t) + c * math.sin(t),
                    y + b * math.cos(t) + d * math.sin(t),
                )
            )
        entity.set_boundary_path(path)
    else:
        entity.reset_boundary_path()


def _dimension(entity: Any, obj: EntityData) -> None:
    d = obj["definition"]
    # Each occurrence has a unique anonymous geometry block. Keep explicitly
    # placed text and distinguish X ordinate from Y ordinate dimensions.
    flags = 32
    if "text_midpoint" in d["points"]:
        flags |= 128
    if d.get("axis") == "x":
        flags |= 64
    entity.dxf.dimtype |= flags
    if obj["dim_kind"] == "ANGULAR":
        entity.dxf.actual_measurement = math.radians(d["measurement"])
    block = entity.get_geometry_block()
    if block is not None:
        block.block.dxf.flags |= 1


def to_dxf_text(result: ImportResult) -> IrToDxfResult:
    """Export named layouts, dimension caches, image references and RGBA opacity.

    DXF image references require sibling files. Use write_dxf for drawings
    with embedded images. The input IR and its diagnostics remain unchanged.
    """
    doc, sheets = _with_paper_blocks(result.document)
    output = convert_ir_to_dxf_text(doc, target_version="AC1024")
    selected = {
        (scope, obj["id"]): obj
        for scope, entities in _scopes(doc)
        for obj in entities
        if obj["kind"] in ("DIMENSION", "IMAGE")
        or isinstance(obj.get("color"), str)
        and len(obj["color"]) == 9
    }
    if not sheets and not selected:
        return output
    from ezdxf.filemanagement import read

    drawing = read(io.StringIO(output.dxf_text))
    scope_names = {
        "block:" + key: "layout:" + sheet["name"] for key, sheet in sheets.items()
    }
    for link in output.entity_map:
        key = link["scope"], link["ir_id"]
        if key[0] in scope_names:
            link["scope"] = scope_names[key[0]]
        obj = selected.pop(key, None)
        if obj is None:
            continue
        e = drawing.entitydb[link["handle"]]
        if obj["kind"] == "IMAGE":
            if obj.get("mime_type") == "image/png":
                # SHOW_IMAGE alone replaces each transparent pixel with its
                # stored RGB, which may be black even on a white sheet.
                e.dxf.flags |= 8
            if "vwx" in obj.get("metadata", {}):
                _image(e, obj["metadata"]["vwx"])
        elif obj["kind"] == "DIMENSION":
            _dimension(e, obj)
        if len(obj.get("color", "")) == 9:
            e.dxf.transparency = 0x02000000 | int(obj["color"][-2:], 16)
    if selected:
        raise ValueError("Missing DXF entity for VWX attributes")
    if any(obj["kind"] == "IMAGE" for _, entities in _scopes(doc) for obj in entities):
        drawing.set_raster_variables(frame=0, quality=1, units="mm")
    if sheets:
        _place_layouts(drawing, sheets)
    out = io.StringIO()
    drawing.write(out)
    return replace(output, dxf_text=out.getvalue())


def write_dxf(result: ImportResult, path: str | PathLike[str]) -> IrToDxfResult:
    """Write DXF with its referenced original image files in the same directory.

    Image bytes include pixels outside any clipping path. Existing images
    with different contents are never replaced.
    """
    target = Path(path)
    output = to_dxf_text(result)
    for _, entities in _scopes(result.document):
        for obj in entities:
            if obj["kind"] != "IMAGE":
                continue
            data = base64.b64decode(obj["data"], validate=True)
            name = image_name(data, obj["mime_type"])
            if obj["name"] != name or obj.get("href"):
                raise ValueError("Unexpected external image reference in VWX export")
            dest = target.with_name(name)
            if dest == target:
                raise ValueError("DXF file conflicts with a referenced image")
            try:
                with dest.open("xb") as fp:
                    fp.write(data)
            except FileExistsError:
                if dest.read_bytes() != data:
                    raise
    target.write_bytes(output.dxf_text.encode(output.encoding))
    return output
