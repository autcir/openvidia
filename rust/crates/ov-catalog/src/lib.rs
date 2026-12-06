//! Python bindings for `openvidia/catalog.py`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use pyo3::prelude::*;

pub mod js;
pub mod port;
pub mod pyconv;
pub mod pynum;

#[allow(unused_imports)]
use pynum::Num;

use serde_json::Value;

fn error(message: String) -> PyErr {
    use pyo3::exceptions as e;
    let (kind, text) = message.split_once(": ").unwrap_or(("", message.as_str()));
    let text = text.to_string();
    match kind {
        "TypeError" => e::PyTypeError::new_err(text),
        "KeyError" => e::PyKeyError::new_err(text),
        "IndexError" => e::PyIndexError::new_err(text),
        "OverflowError" => e::PyOverflowError::new_err(text),
        "ZeroDivisionError" => e::PyZeroDivisionError::new_err(text),
        "AttributeError" => e::PyAttributeError::new_err(text),
        "RuntimeError" => e::PyRuntimeError::new_err(text),
        "NotImplementedError" => e::PyNotImplementedError::new_err(text),
        "LookupError" => e::PyLookupError::new_err(text),
        "ArithmeticError" => e::PyArithmeticError::new_err(text),
        "UnicodeError" => e::PyUnicodeError::new_err(text),
        "ValueError" => e::PyValueError::new_err(text),
        _ => e::PyValueError::new_err(message),
    }
}

fn parse_build_metadata_inner(html: String) -> Result<Value, String> {
    let out = port::parse_build_metadata(html)?;
    Ok(out)
}

/// `parse_build_metadata`.
#[pyfunction]
#[pyo3(name = "parse_build_metadata", signature = (html))]
fn parse_build_metadata(py: Python<'_>, html: String) -> PyResult<Py<PyAny>> {
    parse_build_metadata_inner(html)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn parse_detail_api_ids_inner(html: String) -> Result<Value, String> {
    let out = port::parse_detail_api_ids(html)?;
    Ok(out)
}

/// `parse_detail_api_ids`.
#[pyfunction]
#[pyo3(name = "parse_detail_api_ids", signature = (html))]
fn parse_detail_api_ids(py: Python<'_>, html: String) -> PyResult<Py<PyAny>> {
    parse_detail_api_ids_inner(html)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(parse_build_metadata, m)?)?;
    m.add_function(wrap_pyfunction!(parse_detail_api_ids, m)?)?;
    Ok(())
}
