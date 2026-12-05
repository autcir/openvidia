//! Python bindings for `openvidia/failover.py`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use pyo3::prelude::*;

pub mod configh;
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

fn served_headers_inner(
    model: String,
    failover: Option<Bound<'_, PyAny>>,
) -> Result<serde_json::Value, String> {
    let failover: Option<serde_json::Value> = match &failover {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let out = port::served_headers(model, failover)?;
    Ok(out)
}

/// `served_headers`.
#[pyfunction]
#[pyo3(name = "served_headers", signature = (model, failover=None))]
fn served_headers(
    py: Python<'_>,
    model: String,
    failover: Option<Bound<'_, PyAny>>,
) -> PyResult<Py<PyAny>> {
    served_headers_inner(model, failover)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn model_class_inner(
    model: String,
    opts: Option<Bound<'_, PyAny>>,
) -> Result<Option<String>, String> {
    let opts: Option<serde_json::Value> = match &opts {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let out = port::model_class(model, opts)?;
    Ok(out)
}

/// `model_class`.
#[pyfunction]
#[pyo3(name = "model_class", signature = (model, opts=None))]
fn model_class(model: String, opts: Option<Bound<'_, PyAny>>) -> PyResult<Option<String>> {
    model_class_inner(model, opts).map_err(error)
}

fn explicit_targets_inner(
    opts: Bound<'_, PyAny>,
    model: String,
) -> Result<Option<Vec<String>>, String> {
    let opts: serde_json::Value = crate::pyconv::FromPy::from_py(&opts)?;
    let out = port::explicit_targets(opts, model)?;
    Ok(out)
}

/// `explicit_targets`.
#[pyfunction]
#[pyo3(name = "explicit_targets", signature = (opts, model))]
fn explicit_targets(py: Python<'_>, opts: Bound<'_, PyAny>, model: String) -> PyResult<Py<PyAny>> {
    explicit_targets_inner(opts, model)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn get_fallback_model_inner(
    state: Bound<'_, PyAny>,
    requested_model: String,
    validations: Option<Bound<'_, PyAny>>,
) -> Result<Option<String>, String> {
    let state: serde_json::Value = crate::pyconv::FromPy::from_py(&state)?;
    let validations: Option<serde_json::Value> = match &validations {
        None => None,
        Some(v) => Some(crate::pyconv::FromPy::from_py(v)?),
    };
    let out = port::get_fallback_model(state, requested_model, validations)?;
    Ok(out)
}

/// `get_fallback_model`.
#[pyfunction]
#[pyo3(name = "get_fallback_model", signature = (state, requested_model, validations=None))]
fn get_fallback_model(
    state: Bound<'_, PyAny>,
    requested_model: String,
    validations: Option<Bound<'_, PyAny>>,
) -> PyResult<Option<String>> {
    get_fallback_model_inner(state, requested_model, validations).map_err(error)
}

fn fallback_allowed_inner(
    requested_model: String,
    strict_header: Option<String>,
) -> Result<bool, String> {
    let out = port::fallback_allowed(requested_model, strict_header)?;
    Ok(out)
}

/// `fallback_allowed`.
#[pyfunction]
#[pyo3(name = "fallback_allowed", signature = (requested_model, strict_header))]
fn fallback_allowed(requested_model: String, strict_header: Option<String>) -> PyResult<bool> {
    fallback_allowed_inner(requested_model, strict_header).map_err(error)
}

fn circuit_retry_after_inner(state: Bound<'_, PyAny>, model: String) -> Result<i64, String> {
    let state: serde_json::Value = crate::pyconv::FromPy::from_py(&state)?;
    let out = port::circuit_retry_after(state, model)?;
    Ok(out)
}

/// `circuit_retry_after`.
#[pyfunction]
#[pyo3(name = "circuit_retry_after", signature = (state, model))]
fn circuit_retry_after(state: Bound<'_, PyAny>, model: String) -> PyResult<i64> {
    circuit_retry_after_inner(state, model).map_err(error)
}

fn queue_message_inner(model: String, retry_after: Option<i64>) -> Result<String, String> {
    let out = port::queue_message(model, retry_after)?;
    Ok(out)
}

/// `queue_message`.
#[pyfunction]
#[pyo3(name = "queue_message", signature = (model, retry_after=None))]
fn queue_message(model: String, retry_after: Option<i64>) -> PyResult<String> {
    queue_message_inner(model, retry_after).map_err(error)
}

fn circuit_message_inner(
    model: String,
    retry_after: i64,
    reason: String,
) -> Result<String, String> {
    let out = port::circuit_message(model, retry_after, reason)?;
    Ok(out)
}

/// `circuit_message`.
#[pyfunction]
#[pyo3(name = "circuit_message", signature = (model, retry_after, reason))]
fn circuit_message(model: String, retry_after: i64, reason: String) -> PyResult<String> {
    circuit_message_inner(model, retry_after, reason).map_err(error)
}

fn log_path_inner() -> Result<serde_json::Value, String> {
    let out = port::log_path()?;
    Ok(out)
}

/// `log_path`.
#[pyfunction]
#[pyo3(name = "log_path", signature = ())]
fn log_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    log_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn record_failover_inner(swap: Bound<'_, PyAny>) -> Result<(), String> {
    let swap: serde_json::Value = crate::pyconv::FromPy::from_py(&swap)?;
    port::record_failover(swap)?;
    Ok(())
}

/// `record_failover`.
#[pyfunction]
#[pyo3(name = "record_failover", signature = (swap))]
fn record_failover(swap: Bound<'_, PyAny>) -> PyResult<()> {
    record_failover_inner(swap).map_err(error)
}

fn recent_counts_inner(hours: f64) -> Result<serde_json::Value, String> {
    let out = port::recent_counts(hours)?;
    Ok(out)
}

/// `recent_counts`.
#[pyfunction]
#[pyo3(name = "recent_counts", signature = (hours=24.0))]
fn recent_counts(py: Python<'_>, hours: f64) -> PyResult<Py<PyAny>> {
    recent_counts_inner(hours)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(served_headers, m)?)?;
    m.add_function(wrap_pyfunction!(model_class, m)?)?;
    m.add_function(wrap_pyfunction!(explicit_targets, m)?)?;
    m.add_function(wrap_pyfunction!(get_fallback_model, m)?)?;
    m.add_function(wrap_pyfunction!(fallback_allowed, m)?)?;
    m.add_function(wrap_pyfunction!(circuit_retry_after, m)?)?;
    m.add_function(wrap_pyfunction!(queue_message, m)?)?;
    m.add_function(wrap_pyfunction!(circuit_message, m)?)?;
    m.add_function(wrap_pyfunction!(log_path, m)?)?;
    m.add_function(wrap_pyfunction!(record_failover, m)?)?;
    m.add_function(wrap_pyfunction!(recent_counts, m)?)?;
    Ok(())
}
