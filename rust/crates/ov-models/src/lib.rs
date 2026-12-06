//! Python bindings for `openvidia/model_profiles.py`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use pyo3::prelude::*;

pub mod js;
pub mod port;
pub mod pyconv;
pub mod pynum;

#[allow(unused_imports)]
use pynum::Num;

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

fn register_exact_profile_inner(model_id: String, profile: Bound<'_, PyAny>) -> Result<(), String> {
    let profile: serde_json::Value = crate::pyconv::FromPy::from_py(&profile)?;
    port::register_exact_profile(model_id, profile)?;
    Ok(())
}

/// `register_exact_profile`.
#[pyfunction]
#[pyo3(name = "register_exact_profile", signature = (model_id, profile))]
fn register_exact_profile(model_id: String, profile: Bound<'_, PyAny>) -> PyResult<()> {
    register_exact_profile_inner(model_id, profile).map_err(error)
}

fn register_namespace_profile_inner(
    pattern: String,
    profile: Bound<'_, PyAny>,
) -> Result<(), String> {
    let profile: serde_json::Value = crate::pyconv::FromPy::from_py(&profile)?;
    port::register_namespace_profile(pattern, profile)?;
    Ok(())
}

/// `register_namespace_profile`.
#[pyfunction]
#[pyo3(name = "register_namespace_profile", signature = (pattern, profile))]
fn register_namespace_profile(pattern: String, profile: Bound<'_, PyAny>) -> PyResult<()> {
    register_namespace_profile_inner(pattern, profile).map_err(error)
}

fn get_profile_inner(model_id: Option<String>) -> Result<serde_json::Value, String> {
    let out = port::get_profile(model_id)?;
    Ok(out)
}

/// `get_profile`.
#[pyfunction]
#[pyo3(name = "get_profile", signature = (model_id))]
fn get_profile(py: Python<'_>, model_id: Option<String>) -> PyResult<Py<PyAny>> {
    get_profile_inner(model_id)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(register_exact_profile, m)?)?;
    m.add_function(wrap_pyfunction!(register_namespace_profile, m)?)?;
    m.add_function(wrap_pyfunction!(get_profile, m)?)?;
    Ok(())
}
