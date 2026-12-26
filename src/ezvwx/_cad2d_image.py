"""Embedded raster placement and clipping, independent of image libraries."""

import base64
import hashlib
import math

from ._cad2d_geometry import EntityData
from ._cad2d_style import Warn
from ._core import Image


def image_name(data: bytes, mime_type: str) -> str:
    suffix = "png" if mime_type == "image/png" else "jpg"
    return f"vwx-{hashlib.sha256(data).hexdigest()}.{suffix}"


def image_data(obj: Image, base: EntityData, warn: Warn) -> EntityData:
    data = obj.data
    meta = base["metadata"]["vwx"]
    a, b = obj.axis_x
    c, d = obj.axis_y
    width, height = math.hypot(a, b), math.hypot(c, d)
    meta.update(axis_x=[a, b], axis_y=[c, d], pixels=list(obj.pixels))
    if obj.crop_vertices:
        meta["crop_vertices"] = [[*v.point, v.bulge] for v in obj.crop_vertices]
    if obj.crop_ellipse:
        meta["crop_ellipse"] = [list(p) for p in obj.crop_ellipse]
    if obj.crop_vertices or obj.crop_ellipse:
        warn(
            obj, "image_crop", "Image clipping requires the VWX boundary in IR metadata"
        )
    if a * d - b * c < 0 or abs(a * c + b * d) > 1e-8 * width * height:
        warn(
            obj,
            "image_axes",
            "Image reflection or skew requires the full VWX axes in IR metadata",
        )
    return base | {
        "insert": list(obj.origin),
        "width": width,
        "height": height,
        "rotation": math.degrees(math.atan2(b, a)),
        "name": image_name(data, obj.mime_type),
        "mime_type": obj.mime_type,
        "data": base64.b64encode(data).decode("ascii"),
    }
