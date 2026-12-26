//! Python bindings for the ezvwx reader.

mod document;

use std::collections::BTreeMap;
use std::path::PathBuf;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

pyo3::create_exception!(
    _core,
    InspectionError,
    PyValueError,
    "VWX structure could not be inspected."
);

pyo3::create_exception!(
    _core,
    UnsupportedVersionError,
    InspectionError,
    "VWX saved version has no semantic reader."
);

fn convert_error(err: ezvwx_core::Error) -> PyErr {
    match err {
        ezvwx_core::Error::Io(io) => PyErr::from(io),
        ezvwx_core::Error::UnsupportedVersion { .. } => {
            UnsupportedVersionError::new_err(err.to_string())
        }
        _ => InspectionError::new_err(err.to_string()),
    }
}

/// Container measurements. Record positions are relative to the uncompressed stream.
#[pyclass(frozen, get_all, module = "ezvwx._core")]
struct Inspection {
    version_text: String,
    build: u32,
    profile: &'static str,
    file_size: usize,
    body_offset: usize,
    chunk_count: usize,
    max_expanded_block: usize,
    stream_bytes: usize,
    record_count: usize,
    min_record_bytes: usize,
    type_counts: BTreeMap<u8, usize>,
    first_offsets: BTreeMap<u8, usize>,
}

/// Inspect a VWX file and return container and record statistics.
#[pyfunction]
fn inspect_file(py: Python<'_>, path: PathBuf) -> PyResult<Inspection> {
    let info = py
        .detach(|| ezvwx_core::inspect_file(path))
        .map_err(convert_error)?;
    Ok(Inspection {
        version_text: info.version_text,
        build: info.build,
        profile: info.profile.as_str(),
        file_size: info.file_size,
        body_offset: info.body_offset,
        chunk_count: info.chunk_count,
        max_expanded_block: info.max_expanded_block,
        stream_bytes: info.stream_bytes,
        record_count: info.record_count,
        min_record_bytes: info.min_record_bytes,
        type_counts: info.type_counts,
        first_offsets: info.first_offsets,
    })
}

#[pymodule]
fn _core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    document::register(module)?;
    module.add(
        "UnsupportedVersionError",
        module.py().get_type::<UnsupportedVersionError>(),
    )?;
    module.add_class::<Inspection>()?;
    module.add("InspectionError", module.py().get_type::<InspectionError>())?;
    module.add_function(wrap_pyfunction!(inspect_file, module)?)?;
    Ok(())
}
