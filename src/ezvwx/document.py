"""Design layers, sheet graphics, viewport projections and object relationships."""

from collections.abc import Iterable
from dataclasses import dataclass
from functools import cached_property
from os import PathLike
from typing import Literal

from . import _core
from ._core import (
    Color,
    Container,
    DesignViewport,
    Diagnostic,
    DimensionRecord,
    DrawingClass,
    Ellipse,
    Hatch,
    Image,
    Layer,
    LayerObject,
    Line,
    LineType,
    ObjectRecord,
    Polyline,
    Sheet,
    SymbolDefinition,
    Text,
    Units,
    Viewport,
    Worksheet,
)

Entity = Line | Text | Polyline | Ellipse | Image | Worksheet
Origin = Literal["internal", "user"]


@dataclass(frozen=True, slots=True)
class DocumentIssue:
    code: str
    message: str
    record_id: int | None = None


@dataclass(frozen=True, slots=True)
class TopPlan:
    """Occurrences in display order. A path, unlike an ID, identifies one placement."""

    entities: tuple[Entity, ...]
    diagnostics: tuple[Diagnostic, ...]
    layer_ids: tuple[int, ...]
    containers: tuple[Container, ...] = ()
    objects: tuple[LayerObject, ...] = ()
    hidden_count: int = 0
    non_plan_count: int = 0
    issues: tuple[DocumentIssue, ...] = ()
    block_coordinates: bool = False
    origin: Origin = "internal"
    space: Literal["model", "paper"] = "model"
    sheet_id: int | None = None
    viewport_id: int | None = None
    crop_bounds: tuple[float, float, float, float] | None = None

    projected_viewport_ids: tuple[int, ...] = ()

    @property
    def dimensions(self) -> tuple[Container, ...]:
        """Visible dimension occurrences, excluding editing copies."""
        return tuple(c for c in self.containers if c.kind == "DIMENSION")

    @property
    def skipped_direct_objects(self) -> int:
        """Selected top-level objects that supplied no supported visible primitives."""
        if not self.objects:
            # Legacy, manually constructed three-field plans have no root list.
            return sum(
                d.count
                for d in self.diagnostics
                if d.action == "skipped" and len(d.path) == 2
            )
        projected = set(self.projected_viewport_ids)
        return sum(
            obj.entity_count == 0 and obj.id not in projected for obj in self.objects
        )

    @property
    def status(
        self,
    ) -> Literal["no_layers", "hidden", "empty", "unsupported", "partial", "ok"]:
        if not self.layer_ids:
            return "no_layers"
        if not self.entities and not self.projected_viewport_ids:
            if self.objects or self.skipped_direct_objects:
                return "unsupported"
            return "hidden" if self.hidden_count else "empty"
        if self.diagnostics or self.issues or self.skipped_direct_objects:
            return "partial"
        return "ok"


class Document:
    """Indexed document. Model points are (x, y) in millimetres."""

    def __init__(self, native: _core.NativeDocument):
        self._native = native
        self.layers: tuple[Layer, ...] = tuple(native.layers)
        self.design_layers = tuple(l for l in self.layers if l.kind == "design")
        self.sheet_layers = tuple(l for l in self.layers if l.kind == "sheet")
        self.classes: tuple[DrawingClass, ...] = tuple(native.classes)
        self.units: Units = native.units
        self.user_origin = native.user_origin
        self.fonts = tuple(native.fonts)
        self.record_ids = tuple(native.record_ids)
        issues = [
            DocumentIssue("style_resource", message, record)
            for record, message in native.style_issues
        ]
        for layer in self.layers:
            if layer.kind == "other":
                issues.append(
                    DocumentIssue(
                        "unknown_layer_kind",
                        "Unknown layer kind excluded from the plan",
                        layer.id,
                    )
                )
            if layer.visibility == "unknown":
                issues.append(
                    DocumentIssue(
                        "unknown_layer_visibility",
                        "Layer visibility is unknown",
                        layer.id,
                    )
                )
        self.issues = tuple(issues)

    @property
    def version_text(self) -> str:
        return self._native.version_text

    @property
    def layout(
        self,
    ) -> Literal[
        "native_2014",
        "export_2017",
        "native_2018",
        "export_2018",
        "native_2019",
        "native_2021",
        "native_2022",
        "export_2022",
        "native_2023",
        "export_2023",
        "export_2024",
        "export_2025",
        "native_2026",
        "export_2026",
        "native_2027",
    ]:
        return self._native.layout

    @property
    def sha256(self) -> str:
        return self._native.sha256

    @cached_property
    def dimensions(self) -> dict[int, DimensionRecord]:
        """All saved definitions including hidden and auxiliary copies."""
        return self._native.dimensions

    @cached_property
    def design_viewports(self) -> dict[int, DesignViewport]:
        """Local design layer viewport settings, keyed by plug-in record."""
        return self._native.design_viewports

    @cached_property
    def sheets(self) -> tuple[Sheet, ...]:
        """Paper layout records with verified viewport settings."""
        return tuple(self._native.sheets)

    @cached_property
    def viewports(self) -> dict[int, Viewport]:
        return {v.id: v for s in self.sheets for v in s.viewports}

    @cached_property
    def colors(self) -> dict[int, Color]:
        """Document palette, keyed by the original color index."""
        return self._native.colors

    @cached_property
    def line_types(self) -> dict[int, LineType]:
        return self._native.line_types

    @cached_property
    def hatches(self) -> dict[int, Hatch]:
        return self._native.hatches

    @cached_property
    def fills(self) -> dict[int, int]:
        """Name table key to native resource type, including unresolved fill styles."""
        return self._native.fills

    @cached_property
    def symbol_definitions(self) -> dict[int, SymbolDefinition]:
        """All definitions, keyed by record ID, including unused ones."""
        return self._native.symbol_definitions

    def record(self, record_id: int) -> ObjectRecord:
        """Return an attached object record by ID. Embedded code is never executed."""
        return self._native.record(record_id)

    def top_plan(
        self,
        layer_ids: Iterable[int] | None = None,
        *,
        block_coordinates: bool = False,
        origin: Origin = "internal",
    ) -> TopPlan:
        """Expand visible groups, placements and saved plan graphics.

        The default uses visible and gray design layers. Explicit IDs can also
        select a hidden design layer. Hidden classes suppress their subtrees.
        Objects count direct children, entities count expanded primitives.
        By default points are in model space. With block_coordinates=True,
        points are relative to the enclosing INSERT at path[:block_depth],
        in model space when block_depth is zero. Skewed placements are
        expanded in the enclosing frame because INSERT cannot store shear.
        origin="user" subtracts the document user origin once in model space.
        The default "internal" leaves the stored world coordinates unchanged.
        """
        if origin not in ("internal", "user"):
            raise ValueError("origin must be 'internal' or 'user'")
        if layer_ids is None:
            selected = [
                l.id for l in self.design_layers if l.visibility in ("visible", "gray")
            ]
        else:
            wanted = set(layer_ids)
            selected = [l.id for l in self.design_layers if l.id in wanted]
            unknown = wanted.difference(selected)
            if unknown:
                raise ValueError(f"Unknown design layer IDs: {unknown}")
        return self._select(selected, block_coordinates, origin)

    def sheet_plan(self, sheet_id: int, *, block_coordinates: bool = False) -> TopPlan:
        """Paper graphics, viewport annotations and non-plan caches in mm.

        Projected design geometry is available separately via viewport_plan().
        No model layers are superimposed on these entities.
        """
        return self._select([sheet_id], block_coordinates, "internal", sheet_id)

    def viewport_plan(
        self,
        viewport_id: int,
        *,
        paper_coordinates: bool = True,
        origin: Origin = "internal",
        block_coordinates: bool = False,
    ) -> TopPlan:
        """Re-evaluate layer and class visibility for one Top/Plan viewport.

        Points are in paper mm by default. Geometry is not cut at the crop
        boundary. crop_bounds is the rectangular clip in *paper* coordinates
        when known. For a model view select paper_coordinates=False.
        """
        if origin not in ("internal", "user"):
            raise ValueError("origin must be 'internal' or 'user'")
        viewport = self.viewports.get(viewport_id)
        if viewport is None:
            raise ValueError(f"Unknown viewport ID: {viewport_id}")
        parent = next(
            s for s in self.sheets if any(v.id == viewport_id for v in s.viewports)
        )
        visible = {
            l.layer_id for l in viewport.layers if l.visibility in ("visible", "gray")
        }
        selected = [layer.id for layer in self.design_layers if layer.id in visible]
        return self._select(
            selected, block_coordinates, origin, parent.id, viewport, paper_coordinates
        )

    def _select(
        self,
        selected: list[int],
        block_coordinates: bool,
        origin: Origin,
        sheet_id: int | None = None,
        viewport: Viewport | None = None,
        project: bool = False,
    ) -> TopPlan:
        sheet = sheet_id is not None and viewport is None
        entities, containers, diagnostics, objects, hidden, non_plan = (
            self._native.select(
                selected,
                block_coordinates,
                origin == "user",
                sheet,
                (viewport.id, project) if viewport else None,
            )
        )
        issues = self.issues
        if sheet_id is not None:
            issues += tuple(
                DocumentIssue("sheet_resource", issue.message, issue.id)
                for s in self.sheets
                if s.id == sheet_id
                for issue in s.issues
                if viewport is None or issue.id in (sheet_id, viewport.id)
            )
        return TopPlan(
            tuple(entities),
            tuple(diagnostics),
            tuple(selected),
            tuple(containers),
            tuple(objects),
            hidden,
            non_plan,
            issues,
            block_coordinates,
            origin,
            "paper" if sheet or project else "model",
            sheet_id,
            viewport.id if viewport else None,
            viewport.crop_bounds if viewport else None,
            tuple(
                c.id
                for c in containers
                if c.kind == "VIEWPORT"
                and self.viewports[c.id].model_to_sheet is not None
            )
            if sheet
            else (),
        )


def readfile(path: str | PathLike[str]) -> Document:
    """Open a supported VWX drawing and index its saved graphics."""
    return Document(_core.open_document(path))


def read(data: bytes) -> Document:
    """Read a VWX drawing from an immutable byte string."""
    return Document(_core.parse_document(data))
