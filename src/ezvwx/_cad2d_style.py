"""Class-resolved attributes and drawing resources for the plan adapter."""

from collections.abc import Callable
from math import atan2, degrees, hypot
from typing import Any

from ._cad2d_geometry import EntityData, Vertex
from ._core import Attributes, Hatch, Layer, Style, Text
from .document import Document, Entity

Warn = Callable[[Entity, str, str], None]


def style_data(style: Style) -> dict[str, int | float]:
    return {
        "line_style": style.line_style,
        "line_weight_mils": style.line_weight_mils,
        "pen_fore": style.pen_fore,
        "pen_back": style.pen_back,
        "fill_pattern": style.fill_pattern,
        "fill_fore": style.fill_fore,
        "fill_back": style.fill_back,
        "pen_opacity": style.pen_opacity,
        "fill_opacity": style.fill_opacity,
    }


def attribute_data(a: Attributes) -> dict[str, Any]:
    return {
        "by_class": a.by_class,
        "unresolved": a.unresolved,
        "local": style_data(a.local),
        "effective": style_data(a.effective),
    }


class Paint:
    def __init__(
        self,
        doc: Document,
        tables: dict[str, Any],
        layers: dict[int, Layer],
        blocks: bool,
        warn: Warn,
    ):
        self.doc = doc
        self.tables = tables
        self.layers = layers
        self.blocks = blocks
        self.warn = warn
        self.palette: dict[str, Any] = {}
        self.patterns: dict[str, Any] = {}

    def _color(self, obj: Entity, index: int, opacity: int) -> dict[str, Any]:
        color = self.doc.colors.get(index)
        if color is None:
            if self.doc.colors:
                self.warn(
                    obj,
                    "missing_color",
                    "Color index not present in the document palette",
                )
            return {}
        self.palette[str(index)] = {
            "rgb": list(color.rgb),
            "cmyk": list(color.cmyk),
            "name": color.name,
        }
        rgb = "#{:02X}{:02X}{:02X}".format(*color.rgb)
        if obj.gray:
            rgb = "#808080"
        if opacity < 100:
            rgb += f"{round(opacity * 255 / 100):02X}"
        return {"color": rgb}

    def text_colors(self, obj: Text) -> dict[int, int]:
        """MTEXT true color uses blue in the high byte and red in the low byte."""
        attrs = obj.attributes
        if obj.gray or (attrs and attrs.by_class & 0x10):
            return {}
        styles = obj.styles
        indexes = {styles[r.style_index].color_index for r in obj.runs}
        if len(indexes) <= 1:
            return {}
        colors = {}
        for index in sorted(indexes):
            if self._color(obj, index, 100):
                r, g, b = self.doc.colors[index].rgb
                colors[index] = r | (g << 8) | (b << 16)
        return colors

    def pen(self, obj: Entity, s: Style) -> EntityData:
        color = s.pen_back if s.line_style == 1 else s.pen_fore
        data = self._color(obj, color, s.pen_opacity)
        if isinstance(obj, Text):
            if s.pen_opacity == 0:
                data["visible"] = False
            return data
        data["lineweight_mm"] = s.line_weight_mm
        if s.line_style == 0 or s.line_weight_mils == 0 or s.pen_opacity == 0:
            data["visible"] = False
        if s.line_type_id is not None:
            key = s.line_type_id
            resource = self.doc.line_types.get(key)
            if resource:
                name = f"VWX_Line_{key}"
                self.tables["linetypes"][name] = {
                    "description": (resource.name or name)
                    .replace("\r", " ")
                    .replace("\n", " "),
                    "pattern_mm": [
                        v * 25.4 * (-1 if i % 2 else 1)
                        for i, v in enumerate(resource.dashes_inches)
                    ],
                }
                data.update(
                    linetype=name, linetype_scale=self.layers[obj.layer_id].scale
                )
            else:
                self.warn(
                    obj,
                    "missing_linetype",
                    "Line type unavailable, emitting continuous strokes",
                )
        elif s.line_style not in (0, 1, 2):
            self.warn(obj, "pen_pattern", "Bitmap pen pattern retained as an index")
        return data

    def fill(
        self, obj: Entity, s: Style, loop: list[Vertex] | None
    ) -> list[EntityData]:
        if s.fill_pattern == 0 or s.fill_opacity == 0:
            return []
        if loop is None:
            self.warn(
                obj, "fill_boundary", "No supported closed area for the saved fill"
            )
            return []
        boundary = [{"vertices": loop, "is_outer": True}]
        if s.fill_pattern in (1, 2):
            index = s.fill_back if s.fill_pattern == 1 else s.fill_fore
            return [
                dict(
                    kind="HATCH",
                    solid=True,
                    loops=boundary,
                    **self._color(obj, index, s.fill_opacity),
                )
            ]
        if s.fill_id is None:
            self.warn(
                obj,
                "bitmap_fill",
                "Bitmap fill preserved as a pattern number and colors",
            )
            return []
        key = s.fill_id
        hatch = self.doc.hatches.get(key)
        if hatch is None:
            kind = {108: "tile", 119: "image", 120: "gradient"}.get(
                self.doc.fills.get(key, 0), "unresolved"
            )
            self.warn(
                obj,
                f"{kind}_fill",
                f"Saved {kind} fill retained as a resource reference",
            )
            return []
        return self._hatch(obj, s, key, hatch, boundary)

    def _hatch(
        self, obj: Entity, s: Style, key: int, h: Hatch, boundary: list[EntityData]
    ) -> list[EntityData]:
        # Each IR HATCH has one pen. Combine levels only when the color and
        # line weight agree. Keep the separate levels and background flag.
        factor = 25.4 * (self.layers[obj.layer_id].scale if h.paper_space else 1.0)
        a, b, c, d, tx, ty = obj.block_transform if self.blocks else obj.transform

        def vector(p: tuple[float, float]) -> list[float]:
            x, y = p
            return [factor * (a * x + c * y), factor * (b * x + d * y)]

        groups: dict[tuple[int, int], list[EntityData]] = {}
        self.patterns[str(key)] = {
            "name": h.name,
            "flags": h.flags,
            "background": h.background,
            "levels": [
                {
                    "base_inches": list(z.base_inches),
                    "period_inches": list(z.period_inches),
                    "offset_inches": list(z.offset_inches),
                    "dash_fraction": z.dash_fraction,
                    "color": z.color,
                    "weight_mils": z.weight_mils,
                }
                for z in h.lines
            ],
        }
        for level in h.lines:
            x, y = vector(level.base_inches)
            dx, dy = vector(level.period_inches)
            ox, oy = vector(level.offset_inches)
            length = hypot(dx, dy)
            if abs(dx * oy - dy * ox) <= 1e-12 * length * hypot(ox, oy):
                self.warn(obj, "hatch_offset", "Hatch level has no transverse offset")
                continue
            line: EntityData = {
                "angle": degrees(atan2(dy, dx)) % 360,
                "base": [x + tx, y + ty],
                "offset": [ox, oy],
            }
            fraction = level.dash_fraction
            if fraction < 1.0:
                line["dashes"] = [length * fraction, length * (fraction - 1.0)]
            groups.setdefault((level.color, level.weight_mils), []).append(line)
        layers = []
        for number, ((index, weight), pattern) in enumerate(groups.items()):
            layers.append(
                dict(
                    kind="HATCH",
                    solid=False,
                    loops=boundary,
                    pattern=f"VWX_Hatch_{key}_{number}",
                    pattern_lines=pattern,
                    lineweight_mm=weight * 0.0254,
                    **self._color(obj, index, s.fill_opacity),
                )
            )
        return layers
