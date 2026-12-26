# ezvwx-core

A Rust reader for 2D geometry, design layers and sheets in Vectorworks VWX
drawings. It reads the saved file directly and requires Rust 1.83 or newer.

```rust
use ezvwx_core::{Document, Error};

fn main() -> Result<(), Error> {
    let doc = Document::open("drawing.vwx")?;
    for layer in &doc.tables.layers {
        if let Some(plan) = doc.contents.get(&layer.id) {
            println!("{}: {} entities", layer.name, plan.entities.len());
            for issue in plan.diagnostics() {
                eprintln!("{} ({} occurrences)", issue.message, issue.count);
            }
        }
    }
    Ok(())
}
```

Use `Document::parse(&bytes)` for in-memory data. `Document::paper_contents`
holds sheet graphics separately from the model geometry. For record-level
access, `IndexedFile::parse(&bytes)` exposes the record index and uncompressed
bytes, including records without a geometry decoder.

This is an alpha reader. Unsupported objects can leave gaps in the result.
The [project README](https://github.com/monozukuri-ai/ezvwx) describes file
coverage, limitations and the Python interface.

Released under the MIT License. See `LICENSE` and `THIRD_PARTY_NOTICES.txt`.
