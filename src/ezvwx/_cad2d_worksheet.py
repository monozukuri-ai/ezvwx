"""Saved worksheet grid and cached values as editable paper or model graphics."""

import math
from collections.abc import Mapping
from itertools import accumulate

from ._cad2d_geometry import EntityData
from ._cad2d_style import Warn
from ._cad2d_text import FontOverride
from ._core import Worksheet


def _literal(text: str) -> str:
    """Keep cell contents out of the MTEXT formatting language."""
    result = []
    for ch in text.replace("\r\n", "\n"):
        if ch in "\r\n\u0085\u2028\u2029":
            result.append(r"\P")
        elif ch in "\\{}":
            result.append("\\" + ch)
        elif ord(ch) < 32:
            result.append(rf"\U+{ord(ch):04X}")
        else:
            result.append(ch)
    return "".join(result)


def worksheet_data(
    obj: Worksheet,
    base: EntityData,
    tables: EntityData,
    fonts: tuple[str, ...],
    overrides: Mapping[str, FontOverride],
    warn: Warn,
) -> list[EntityData]:
    warn(
        obj,
        "worksheet_style",
        "Saved worksheet values only. Cell formatting, grid, alignment and number locale are approximate.",
    )
    columns = obj.column_widths_pt
    rows = obj.row_heights_pt
    cells = obj.cells
    x = list(accumulate(columns, initial=0))
    y = list(accumulate(rows, initial=0))
    a, b = obj.axis_x
    c, d = obj.axis_y
    height = math.hypot(c, d) / y[-1]
    angle = math.degrees(math.atan2(b, a))

    def point(u: float, v: float) -> list[float]:
        u /= x[-1]
        v /= y[-1]
        return [obj.origin[0] + a * u + c * v, obj.origin[1] + b * u + d * v]

    parts: list[EntityData] = []
    source = base["metadata"]["vwx"]
    secondary = base | {
        "metadata": {"vwx": source | {"worksheet_entity_id": base["id"]}}
    }
    base["metadata"] = {
        "vwx": source
        | {
            "worksheet": {
                "definition_id": obj.definition_id,
                "database_id": obj.database_id,
                "name": obj.name,
                "origin": list(obj.origin),
                "axis_x": list(obj.axis_x),
                "axis_y": list(obj.axis_y),
                "column_widths_pt": columns,
                "row_heights_pt": rows,
            }
        }
    }
    if obj.gray:
        base["color"] = secondary["color"] = "#808080"

    def line(u0: int, v0: int, u1: int, v1: int) -> None:
        data = secondary if parts else base
        parts.append(
            data
            | {
                "kind": "LINE",
                "id": f"{base['id']}-g{len(parts)}" if parts else base["id"],
                "lineweight_mm": 0.05,
                "p1": point(u0, v0),
                "p2": point(u1, v1),
            }
        )

    merged = {
        (cell.row, col)
        for cell in cells
        for col in range(cell.column, cell.column + cell.column_span - 1)
    }
    for j, v in enumerate(y):
        for i, u in enumerate(x):
            if i < len(columns):
                line(u, v, x[i + 1], v)
            if j < len(rows) and (j + 1, i) not in merged:
                line(u, v, u, y[j + 1])

    for cell in cells:
        row, col = cell.row, cell.column
        numeric = cell.number is not None
        text = repr(cell.number).removesuffix(".0") if numeric else cell.text or ""
        start, end = x[col - 1], x[col + cell.column_span - 1]
        padding = min(2.0, (end - start) * 0.1)
        u_text = end - padding if numeric else start + padding
        v_text = y[row] - rows[row - 1] * 0.1
        part = secondary | {
            "id": f"{base['id']}-r{row}c{col}",
            "kind": "MTEXT",
            "insert": point(u_text, v_text),
            "rotation": angle,
            "text": _literal(text),
            "width": 0.0,
            "attach": "bottom_right" if numeric else "bottom_left",
            "metadata": {
                "vwx": secondary["metadata"]["vwx"]
                | {
                    "cell": {
                        "row": row,
                        "column": col,
                        "column_span": cell.column_span,
                        "source_row": cell.source_row,
                        "subrow": cell.subrow,
                        "kind": cell.kind,
                        "number": cell.number,
                        "text": cell.text,
                        "font_index": cell.font_index,
                        "raw_font_index": cell.raw_font_index,
                        "size_pt": cell.size_pt,
                    }
                }
            },
        }
        # Cap/em ratio measured on the default Arial worksheet in the reference DXF.
        ratio = 1464 / 2048
        if cell.font_index < len(fonts):
            name = fonts[cell.font_index]
            override = overrides.get(name)
            if override:
                name, ratio = override.family, override.cap_height_ratio
            style = f"VWX_Font_{cell.font_index}"
            tables["text_styles"][style] = {"family": name}
            part["style"] = style
        part["height"] = (cell.size_pt or rows[row - 1] * 0.75) * height * ratio
        parts.append(part)
    return parts
