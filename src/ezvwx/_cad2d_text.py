"""Preserve raw VWX text and emit editable TEXT / MTEXT."""

import math
from collections.abc import Mapping
from dataclasses import dataclass
from typing import Any

from ._core import Text, TextStyle

_BREAKS = "\r\n\x85\u2028\u2029"


def _safe_family(name: str) -> bool:
    return bool(name.strip()) and all(ord(c) >= 32 and c not in r"\{};|" for c in name)


@dataclass(frozen=True, slots=True)
class FontOverride:
    """Target font family and its cap height per em, for explicit DXF substitution."""

    family: str
    cap_height_ratio: float = 1.0

    def __post_init__(self) -> None:
        if not _safe_family(self.family):
            raise ValueError("Invalid font family for MTEXT")
        if not math.isfinite(self.cap_height_ratio) or self.cap_height_ratio <= 0:
            raise ValueError("cap_height_ratio must be positive and finite")


def _font_metrics(
    style: TextStyle, fonts: Mapping[str, FontOverride]
) -> tuple[str | None, float]:
    override = fonts.get(style.font_name) if style.font_name else None
    if not override:
        return style.font_name, style.height
    height = style.height * override.cap_height_ratio
    if not math.isfinite(height) or height <= 0:
        raise ValueError("Invalid substituted text height")
    return override.family, height


def _open_style(
    s: TextStyle,
    metrics: tuple[str | None, float],
    base: tuple[str | None, float],
    color: int | None,
) -> str:
    parts = []
    # A font family must not be able to terminate an MTEXT formatting group.
    name, height = metrics
    change_font = name != base[0] or bool(s.style_bits & 3)
    if change_font and name and _safe_family(name):
        parts.append(rf"\f{name}|b{s.style_bits & 1}|i{(s.style_bits >> 1) & 1};")
    if color is not None:
        parts.append(rf"\c{color};")
    if height != base[1]:
        ratio = f"{height / base[1]:.12f}".rstrip("0").rstrip(".")
        if ratio in ("0", "inf"):
            raise ValueError("Invalid relative text height")
        parts.append(rf"\H{ratio}x;")
    if s.style_bits & 4:
        parts.append(r"\L")
    return "".join(parts)


def _mtext(
    obj: Text,
    metrics: list[tuple[str | None, float]],
    base: tuple[str | None, float],
    colors: dict[int, int],
) -> str:
    styles = obj.styles
    starts = {r.start: r.style_index for r in obj.runs}
    soft = set(obj.soft_wraps)
    result = []
    offset = 0
    previous = ""
    active = False
    for ch in obj.text:
        if offset in soft:
            result.append(r"\P")
        if offset in starts:
            if active:
                result.append("}")
            index = starts[offset]
            style = styles[index]
            prefix = _open_style(
                style, metrics[index], base, colors.get(style.color_index)
            )
            active = bool(prefix)
            if active:
                result.extend(("{", prefix))
        if ch in _BREAKS:
            if (previous, ch) != ("\r", "\n"):
                result.append(r"\P")
        elif ch in "\\{}":
            result.append("\\" + ch)
        elif ch == "\t" or ord(ch) >= 32:
            result.append(ch)
        else:
            result.append(rf"\U+{ord(ch):04X}")
        offset += 2 if ord(ch) > 0xFFFF else 1
        previous = ch
    if active:
        result.append("}")
    return "".join(result)


def text_data(
    obj: Text,
    tables: dict[str, Any],
    meta: dict[str, Any],
    fonts: Mapping[str, FontOverride],
    colors: dict[int, int],
) -> dict[str, Any]:
    """Use the saved breaks instead of reflowing with a substitute font."""
    meta.update(
        text=obj.text,
        font_index=obj.font_index,
        font_name=obj.font_name,
        style_bits=obj.style_bits,
        vertical_alignment=obj.vertical_alignment,
        height=obj.height,
        width=obj.width,
        box_height=obj.box_height,
        line_starts=obj.line_starts,
        soft_wraps=obj.soft_wraps,
        runs=[{"start": r.start, "style_index": r.style_index} for r in obj.runs],
        styles=[
            {
                "font_index": s.font_index,
                "font_name": s.font_name,
                "style_bits": s.style_bits,
                "height": s.height,
                "color_index": s.color_index,
            }
            for s in obj.styles
        ],
        advances=obj.advances,
    )
    metrics = [_font_metrics(s, fonts) for s in obj.styles]
    base = metrics[obj.runs[0].style_index]
    result: dict[str, Any] = {
        "insert": list(obj.insert),
        "height": base[1],
        "rotation": obj.rotation,
    }
    if base[0]:
        name = f"VWX_Font_{obj.font_index}"
        tables["text_styles"][name] = {"family": base[0]}
        result["style"] = name
    if (
        obj.kind == "TEXT"
        and not obj.style_bits
        and all(ord(ch) >= 32 for ch in obj.text)
    ):
        result.update(text=obj.text, halign=obj.halign, valign=obj.valign)
    else:
        # MTEXT offers top, middle and bottom, but no baseline anchor.
        valign = {1: "top", 2: "top", 3: "middle", 4: "bottom", 5: "bottom"}[
            obj.vertical_alignment
        ]
        result.update(
            kind="MTEXT",
            text=_mtext(obj, metrics, base, colors),
            attach=valign + "_" + obj.halign,
            width=0.0,
        )
    return result
