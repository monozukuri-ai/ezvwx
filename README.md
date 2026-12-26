# ezvwx

Read 2D drawings from Vectorworks `.vwx` files in Python or Rust. You can inspect
the file structure, extract a floor plan, read sheet annotations and export
selected layers or sheets to DXF. The reader runs without Vectorworks.

**Alpha software.** Some drawings yield partial geometry. Check the diagnostics
before using a measurement or sharing an export.

## Install

From a source checkout, use Python 3.10 or newer and Rust 1.83 or newer.
Run one of these commands in a virtual environment.

```sh
python -m pip install .            # Reader only
python -m pip install ".[cad2d]"   # Include cad2d-ir and DXF export
```

## Read a floor plan

Replace `drawing.vwx` with your file. To read bytes already in memory, use
`ezvwx.read(data)`.

```python
import ezvwx

doc = ezvwx.readfile("drawing.vwx")
for layer in doc.design_layers:
    print(layer.id, layer.name, layer.visibility)

plan = doc.top_plan()
print(plan.status, len(plan.entities), plan.skipped_direct_objects)
for issue in plan.diagnostics:
    print(issue.code, issue.message, issue.count)
for issue in plan.issues:
    print(issue.code, issue.message)
```

- `top_plan()` selects visible and gray design layers. Pass a list of layer IDs
  to choose layers explicitly, including hidden ones. Hidden classes still
  suppress their contents.
- Model coordinates are in millimeters from the internal origin. Use
  `doc.top_plan(origin="user")` for coordinates relative to the user origin.
- `plan.objects` lists direct children of the selected layers. `plan.entities`
  contains expanded geometry, text, images and worksheets. An entity's `path`
  distinguishes repeated placements of the same record.
- `plan.dimensions` lists visible dimensions. `doc.dimensions` also includes
  stored definitions and editing copies.

## Read sheets and viewports

```python
for sheet in doc.sheets:
    paper = doc.sheet_plan(sheet.id)
    print(sheet.name, sheet.paper_size_mm, paper.status, len(paper.entities))
    for view_id in paper.projected_viewport_ids:
        view = doc.viewport_plan(view_id)
        print(doc.viewports[view_id].scale, view.crop_bounds, len(view.entities))
```

`sheet_plan` returns paper graphics, annotations and saved views in paper
millimeters. `viewport_plan` returns the projected model geometry **before
clipping**. When available, `crop_bounds` gives the rectangular crop in paper
millimeters. Use `paper_coordinates=False` to get the geometry in model space.

## Export DXF

Install the `cad2d` extra and use the document from the first example.

```python
from ezvwx.cad2d import to_ir, to_sheet_ir, write_dxf

result = to_ir(doc, plan.layer_ids)
print(result.statistics["status"])
for issue in result.diagnostics:
    print(issue.code, issue.message)
if plan.entities:
    write_dxf(result, "plan.dxf")

if doc.sheets:
    sheet_result = to_sheet_ir(doc, doc.sheets[0].id)
    print(sheet_result.statistics["status"])
    write_dxf(sheet_result, "sheet.dxf")
```

`to_ir` preserves symbol placements as blocks by default. Use
`preserve_symbols=False` to expand them or pass `sheet_ids` to include multiple
layouts in one document.

**Images travel with the DXF.** `write_dxf` saves referenced PNG and JPEG files
beside the DXF. These files can contain pixels outside the visible crop.
Review them before sharing and keep them with the drawing.

## Compatibility and limits

The reader has been tested on selected files saved for 2014, 2017–2019 and
2021–2027. Coverage varies by object and file layout. For 2017, 2024 and
2025 the test files were exported from a newer version.

- The reader uses saved 2D graphics for walls, plug-in objects and some views.
  It does not regenerate 3D geometry, evaluate worksheet formulas, resolve
  external files or write VWX files.
- `partial` means the reader returned some content with issues. An `ok` result
  only means the reader detected no issues in the selection. Check critical
  geometry against the original drawing.
- `ezvwx.inspect_file("drawing.vwx")` reports the storage profile, record counts
  and offsets in the uncompressed stream. Structural inspection can succeed
  even when `readfile` raises `ezvwx.UnsupportedVersionError`. Malformed data
  can raise `ezvwx.InspectionError`. File access errors raise `OSError`.

## Rust and development

See the [Rust API example](https://github.com/monozukuri-ai/ezvwx/tree/main/crates/ezvwx-core).
The test suite generates its own drawings. After installing the `cad2d` extra,
run the following from the repository root.

```sh
cargo test --locked --workspace
python -I -m unittest discover -s tests/python -v
```

## License

ezvwx is an independent project released under the
[MIT License](https://github.com/monozukuri-ai/ezvwx/blob/main/LICENSE).
[Third-party notices](https://github.com/monozukuri-ai/ezvwx/blob/main/THIRD_PARTY_NOTICES.txt)
cover the Rust dependencies.
