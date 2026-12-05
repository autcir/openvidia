//! Python bindings for `openvidia/config.py`: generated from the signatures in `port.rs` by rust-anything.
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

fn config_dir_inner() -> Result<Value, String> {
    let out = port::config_dir()?;
    Ok(out)
}

/// `config_dir`.
#[pyfunction]
#[pyo3(name = "config_dir", signature = ())]
fn config_dir(py: Python<'_>) -> PyResult<Py<PyAny>> {
    config_dir_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn data_dir_inner() -> Result<Value, String> {
    let out = port::data_dir()?;
    Ok(out)
}

/// `data_dir`.
#[pyfunction]
#[pyo3(name = "data_dir", signature = ())]
fn data_dir(py: Python<'_>) -> PyResult<Py<PyAny>> {
    data_dir_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn httpx_timeout_kwargs_inner() -> Result<Value, String> {
    let out = port::httpx_timeout_kwargs()?;
    Ok(out)
}

/// `httpx_timeout_kwargs`.
#[pyfunction]
#[pyo3(name = "httpx_timeout_kwargs", signature = ())]
fn httpx_timeout_kwargs(py: Python<'_>) -> PyResult<Py<PyAny>> {
    httpx_timeout_kwargs_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn upstream_http2_inner() -> Result<bool, String> {
    let out = port::upstream_http2()?;
    Ok(out)
}

/// `upstream_http2`.
#[pyfunction]
#[pyo3(name = "upstream_http2", signature = ())]
fn upstream_http2() -> PyResult<bool> {
    upstream_http2_inner().map_err(error)
}

fn outbound_proxy_inner() -> Result<Option<String>, String> {
    let out = port::outbound_proxy()?;
    Ok(out)
}

/// `outbound_proxy`.
#[pyfunction]
#[pyo3(name = "outbound_proxy", signature = ())]
fn outbound_proxy() -> PyResult<Option<String>> {
    outbound_proxy_inner().map_err(error)
}

fn model_options_path_inner() -> Result<Value, String> {
    let out = port::model_options_path()?;
    Ok(out)
}

/// `model_options_path`.
#[pyfunction]
#[pyo3(name = "model_options_path", signature = ())]
fn model_options_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    model_options_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn model_options_inner() -> Result<Value, String> {
    let out = port::model_options()?;
    Ok(out)
}

/// `model_options`.
#[pyfunction]
#[pyo3(name = "model_options", signature = ())]
fn model_options(py: Python<'_>) -> PyResult<Py<PyAny>> {
    model_options_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn save_model_options_inner(opts: Bound<'_, PyAny>) -> Result<(), String> {
    let opts: Value = crate::pyconv::FromPy::from_py(&opts)?;
    port::save_model_options(opts)?;
    Ok(())
}

/// `save_model_options`.
#[pyfunction]
#[pyo3(name = "save_model_options", signature = (opts))]
fn save_model_options(opts: Bound<'_, PyAny>) -> PyResult<()> {
    save_model_options_inner(opts).map_err(error)
}

fn apply_model_options_inner(payload: Bound<'_, PyAny>) -> Result<Value, String> {
    let payload: Value = crate::pyconv::FromPy::from_py(&payload)?;
    let out = port::apply_model_options(payload)?;
    Ok(out)
}

/// `apply_model_options`.
#[pyfunction]
#[pyo3(name = "apply_model_options", signature = (payload))]
fn apply_model_options(py: Python<'_>, payload: Bound<'_, PyAny>) -> PyResult<Py<PyAny>> {
    apply_model_options_inner(payload)
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn config_path_inner() -> Result<Value, String> {
    let out = port::config_path()?;
    Ok(out)
}

/// `config_path`.
#[pyfunction]
#[pyo3(name = "config_path", signature = ())]
fn config_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    config_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn lock_path_inner() -> Result<Value, String> {
    let out = port::lock_path()?;
    Ok(out)
}

/// `lock_path`.
#[pyfunction]
#[pyo3(name = "lock_path", signature = ())]
fn lock_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    lock_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn is_valid_model_id_inner(model: String) -> Result<bool, String> {
    let out = port::is_valid_model_id(model)?;
    Ok(out)
}

/// `is_valid_model_id`.
#[pyfunction]
#[pyo3(name = "is_valid_model_id", signature = (model))]
fn is_valid_model_id(model: String) -> PyResult<bool> {
    is_valid_model_id_inner(model).map_err(error)
}

fn mask_key_inner(key: String) -> Result<String, String> {
    let out = port::mask_key(key)?;
    Ok(out)
}

/// `mask_key`.
#[pyfunction]
#[pyo3(name = "mask_key", signature = (key))]
fn mask_key(key: String) -> PyResult<String> {
    mask_key_inner(key).map_err(error)
}

fn load_saved_keys_file_inner() -> Result<Vec<String>, String> {
    let out = port::load_saved_keys_file()?;
    Ok(out)
}

/// `load_saved_keys_file`.
#[pyfunction]
#[pyo3(name = "load_saved_keys_file", signature = ())]
fn load_saved_keys_file() -> PyResult<Vec<String>> {
    load_saved_keys_file_inner().map_err(error)
}

fn atomic_write_inner(
    path: Bound<'_, PyAny>,
    content: String,
    mode: Option<i64>,
) -> Result<(), String> {
    let path: Value = crate::pyconv::FromPy::from_py(&path)?;
    port::atomic_write(path, content, mode)?;
    Ok(())
}

/// `atomic_write`.
#[pyfunction]
#[pyo3(name = "atomic_write", signature = (path, content, mode=None))]
fn atomic_write(path: Bound<'_, PyAny>, content: String, mode: Option<i64>) -> PyResult<()> {
    atomic_write_inner(path, content, mode).map_err(error)
}

fn save_keys_file_inner(keys: Vec<String>, create_backup: bool) -> Result<(), String> {
    port::save_keys_file(keys, create_backup)?;
    Ok(())
}

/// `save_keys_file`.
#[pyfunction]
#[pyo3(name = "save_keys_file", signature = (keys, create_backup=true))]
fn save_keys_file(keys: Vec<String>, create_backup: bool) -> PyResult<()> {
    save_keys_file_inner(keys, create_backup).map_err(error)
}

fn control_token_path_inner() -> Result<Value, String> {
    let out = port::control_token_path()?;
    Ok(out)
}

/// `control_token_path`.
#[pyfunction]
#[pyo3(name = "control_token_path", signature = ())]
fn control_token_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    control_token_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn control_token_inner() -> Result<String, String> {
    let out = port::control_token()?;
    Ok(out)
}

/// `control_token`.
#[pyfunction]
#[pyo3(name = "control_token", signature = ())]
fn control_token() -> PyResult<String> {
    control_token_inner().map_err(error)
}

fn harden_config_permissions_inner() -> Result<Vec<String>, String> {
    let out = port::harden_config_permissions()?;
    Ok(out)
}

/// `harden_config_permissions`.
#[pyfunction]
#[pyo3(name = "harden_config_permissions", signature = ())]
fn harden_config_permissions() -> PyResult<Vec<String>> {
    harden_config_permissions_inner().map_err(error)
}

fn presets_path_inner() -> Result<Value, String> {
    let out = port::presets_path()?;
    Ok(out)
}

/// `presets_path`.
#[pyfunction]
#[pyo3(name = "presets_path", signature = ())]
fn presets_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    presets_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn load_saved_presets_inner() -> Result<Vec<Value>, String> {
    let out = port::load_saved_presets()?;
    Ok(out)
}

/// `load_saved_presets`.
#[pyfunction]
#[pyo3(name = "load_saved_presets", signature = ())]
fn load_saved_presets(py: Python<'_>) -> PyResult<Py<PyAny>> {
    load_saved_presets_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn save_presets_file_inner(presets: Bound<'_, PyAny>) -> Result<(), String> {
    let presets: Value = crate::pyconv::FromPy::from_py(&presets)?;
    port::save_presets_file(presets)?;
    Ok(())
}

/// `save_presets_file`.
#[pyfunction]
#[pyo3(name = "save_presets_file", signature = (presets))]
fn save_presets_file(presets: Bound<'_, PyAny>) -> PyResult<()> {
    save_presets_file_inner(presets).map_err(error)
}

fn active_model_path_inner() -> Result<Value, String> {
    let out = port::active_model_path()?;
    Ok(out)
}

/// `active_model_path`.
#[pyfunction]
#[pyo3(name = "active_model_path", signature = ())]
fn active_model_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    active_model_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn save_active_model_inner(model: String) -> Result<(), String> {
    port::save_active_model(model)?;
    Ok(())
}

/// `save_active_model`.
#[pyfunction]
#[pyo3(name = "save_active_model", signature = (model))]
fn save_active_model(model: String) -> PyResult<()> {
    save_active_model_inner(model).map_err(error)
}

fn load_active_model_inner() -> Result<String, String> {
    let out = port::load_active_model()?;
    Ok(out)
}

/// `load_active_model`.
#[pyfunction]
#[pyo3(name = "load_active_model", signature = ())]
fn load_active_model() -> PyResult<String> {
    load_active_model_inner().map_err(error)
}

fn opencode_config_path_inner() -> Result<Value, String> {
    let out = port::opencode_config_path()?;
    Ok(out)
}

/// `opencode_config_path`.
#[pyfunction]
#[pyo3(name = "opencode_config_path", signature = ())]
fn opencode_config_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    opencode_config_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn jcode_config_path_inner() -> Result<Value, String> {
    let out = port::jcode_config_path()?;
    Ok(out)
}

/// `jcode_config_path`.
#[pyfunction]
#[pyo3(name = "jcode_config_path", signature = ())]
fn jcode_config_path(py: Python<'_>) -> PyResult<Py<PyAny>> {
    jcode_config_path_inner()
        .map_err(error)
        .and_then(|v| crate::pyconv::ToPy::to_py(&v, py))
}

fn upstream_endpoints_inner() -> Result<Vec<String>, String> {
    let out = port::upstream_endpoints()?;
    Ok(out)
}

/// `upstream_endpoints`.
#[pyfunction]
#[pyo3(name = "upstream_endpoints", signature = ())]
fn upstream_endpoints() -> PyResult<Vec<String>> {
    upstream_endpoints_inner().map_err(error)
}

fn redis_url_inner() -> Result<String, String> {
    let out = port::redis_url()?;
    Ok(out)
}

/// `redis_url`.
#[pyfunction]
#[pyo3(name = "redis_url", signature = ())]
fn redis_url() -> PyResult<String> {
    redis_url_inner().map_err(error)
}

#[pymodule]
#[pyo3(name = "_native")]
fn native_module(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(config_dir, m)?)?;
    m.add_function(wrap_pyfunction!(data_dir, m)?)?;
    m.add_function(wrap_pyfunction!(httpx_timeout_kwargs, m)?)?;
    m.add_function(wrap_pyfunction!(upstream_http2, m)?)?;
    m.add_function(wrap_pyfunction!(outbound_proxy, m)?)?;
    m.add_function(wrap_pyfunction!(model_options_path, m)?)?;
    m.add_function(wrap_pyfunction!(model_options, m)?)?;
    m.add_function(wrap_pyfunction!(save_model_options, m)?)?;
    m.add_function(wrap_pyfunction!(apply_model_options, m)?)?;
    m.add_function(wrap_pyfunction!(config_path, m)?)?;
    m.add_function(wrap_pyfunction!(lock_path, m)?)?;
    m.add_function(wrap_pyfunction!(is_valid_model_id, m)?)?;
    m.add_function(wrap_pyfunction!(mask_key, m)?)?;
    m.add_function(wrap_pyfunction!(load_saved_keys_file, m)?)?;
    m.add_function(wrap_pyfunction!(atomic_write, m)?)?;
    m.add_function(wrap_pyfunction!(save_keys_file, m)?)?;
    m.add_function(wrap_pyfunction!(control_token_path, m)?)?;
    m.add_function(wrap_pyfunction!(control_token, m)?)?;
    m.add_function(wrap_pyfunction!(harden_config_permissions, m)?)?;
    m.add_function(wrap_pyfunction!(presets_path, m)?)?;
    m.add_function(wrap_pyfunction!(load_saved_presets, m)?)?;
    m.add_function(wrap_pyfunction!(save_presets_file, m)?)?;
    m.add_function(wrap_pyfunction!(active_model_path, m)?)?;
    m.add_function(wrap_pyfunction!(save_active_model, m)?)?;
    m.add_function(wrap_pyfunction!(load_active_model, m)?)?;
    m.add_function(wrap_pyfunction!(opencode_config_path, m)?)?;
    m.add_function(wrap_pyfunction!(jcode_config_path, m)?)?;
    m.add_function(wrap_pyfunction!(upstream_endpoints, m)?)?;
    m.add_function(wrap_pyfunction!(redis_url, m)?)?;
    Ok(())
}
