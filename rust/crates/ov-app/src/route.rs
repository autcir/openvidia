//! Request-time use of `instradamento.json`.
//!
//! How a client names its kind of work is not specified anywhere yet. This module
//! assumes (and documents) two optional headers: `x-openvidia-route:
//! <tipo>:<facile|medio|difficile>:<breve|lunga>` and `x-openvidia-agent: <agente>`.
//! Without the route header nothing changes.

use std::sync::PoisonError;

use axum::http::HeaderMap;
use ov_rotation::engine::KeyPool;

use crate::forward::{AppState, Failure};
use crate::routing::{Rules, Selection};
use serde_json::json;

pub const ROUTE_HEADER: &str = "x-openvidia-route";
pub const AGENT_HEADER: &str = "x-openvidia-agent";

/// `Ok(Some(model))` when a route picks a model, `Ok(None)` to keep the request as is,
/// `Err` (503 with `Retry-After`) when the route has no usable model and no
/// equal-or-stronger one: never a weaker model in silence.
pub fn choose(st: &AppState, headers: &HeaderMap) -> Result<Option<String>, Failure> {
    let Some(key) = headers.get(ROUTE_HEADER).and_then(|v| v.to_str().ok()) else {
        return Ok(None);
    };
    let agent = headers.get(AGENT_HEADER).and_then(|v| v.to_str().ok());
    let routing = st.routing.lock().unwrap_or_else(PoisonError::into_inner);
    let rules = Rules {
        // Proof of capability is not stored yet: a model counts as usable while its circuit is closed.
        has_proof: &|m| !st.pool.is_model_circuit_open(m),
        order: &|v| v,
        equal_or_stronger: &|_| None,
        retry_after_s: 15,
    };
    match routing.select(key, agent, &rules) {
        Selection::Model(m) | Selection::Fallback(m) => Ok(Some(m)),
        Selection::NoRoute => Ok(None),
        Selection::Unavailable { retry_after_s } => Err(Failure {
            status: 503,
            body: json!({"error": format!("no model with a valid proof for route {key}; retry in {retry_after_s} seconds")}),
            retry_after: Some(retry_after_s),
        }),
    }
}
