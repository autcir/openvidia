//! Pure model selection for native TeamSwarm workers. Only free, healthy
//! models are chosen; the bench score decides first, then latency and id.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelCandidate {
    pub id: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub free: bool,
    #[serde(default)]
    pub healthy: bool,
    #[serde(default)]
    pub circuit_open: bool,
    #[serde(default)]
    pub quality: Option<f64>,
    #[serde(default)]
    pub latency_s: Option<f64>,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub success: u64,
}

/// Role used by the TeamSwarm bench for an order.
pub fn role_for_order(order: &crate::order::Order) -> &'static str {
    if order.kind == "revisione" || order.role.contains("review") {
        return "revisione";
    }
    if order.kind == "testo" {
        return "testo";
    }
    if order.kind == "agente" || order.files.len() > 1 {
        return "agente";
    }
    "file"
}

/// Small deterministic complexity hint from the teamswarm complexity rules:
/// multiple files, long steps and gate/architecture words raise the level.
pub fn complexity_for_order(order: &crate::order::Order) -> &'static str {
    let text = format!("{} {}", order.goal, order.steps.join(" ")).to_lowercase();
    let hard_words = [
        "architecture",
        "architettura",
        "refactor",
        "race",
        "deadlock",
        "cancello",
        "sandbox",
        "campo",
        "transaction",
        "migration",
        "sicurezza",
        "security",
    ];
    if order.files.len() > 3
        || order.steps.len() > 12
        || hard_words.iter().any(|w| text.contains(w))
    {
        return "difficile";
    }
    if order.files.len() > 1 || order.steps.len() > 5 {
        return "media";
    }
    "semplice"
}

/// Pick the best free healthy model for a role. Returns `None` when no free
/// model can serve; a paid model is never selected silently.
pub fn pick_model(
    candidates: &[ModelCandidate],
    _role: &str,
    _complexity: &str,
) -> Option<ModelCandidate> {
    let mut eligible: Vec<&ModelCandidate> = candidates
        .iter()
        .filter(|candidate| {
            candidate.free
                && candidate.healthy
                && !candidate.circuit_open
                && !candidate.id.is_empty()
        })
        .collect();
    eligible.sort_by(|a, b| {
        let aq = a.quality.unwrap_or(-1.0);
        let bq = b.quality.unwrap_or(-1.0);
        bq.total_cmp(&aq)
            .then_with(|| {
                let al = a.latency_s.unwrap_or(f64::MAX);
                let bl = b.latency_s.unwrap_or(f64::MAX);
                al.total_cmp(&bl)
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    eligible.first().map(|candidate| (*candidate).clone())
}

/// Convert one row from OpenVidia's `/v1/models` response into a candidate.
pub fn candidate_from_catalog_row(row: &serde_json::Value) -> Option<ModelCandidate> {
    let id = row.get("id")?.as_str()?.to_string();
    if id == "openvidia" {
        return None;
    }
    let provider = row
        .get("provider")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("nim")
        .to_string();
    let free =
        provider == "nim" || row.get("free").and_then(serde_json::Value::as_bool) == Some(true);
    let health = row.get("health");
    let circuit_open = health
        .and_then(|h| h.get("circuit_open"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let consecutive = health
        .and_then(|h| h.get("consecutive_failures"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let healthy = !circuit_open && consecutive == 0;
    let latency_s = health
        .and_then(|h| h.get("median_ttft"))
        .and_then(serde_json::Value::as_f64);
    let requests = health
        .and_then(|h| h.get("requests"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let success = health
        .and_then(|h| h.get("success"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    Some(ModelCandidate {
        id,
        provider,
        free,
        healthy,
        circuit_open,
        quality: None,
        latency_s,
        requests,
        success,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cand(
        id: &str,
        free: bool,
        healthy: bool,
        quality: Option<f64>,
        latency: Option<f64>,
    ) -> ModelCandidate {
        ModelCandidate {
            id: id.into(),
            provider: if id.starts_with("on-") {
                "openrouter".into()
            } else {
                "nim".into()
            },
            free,
            healthy,
            circuit_open: false,
            quality,
            latency_s: latency,
            requests: 10,
            success: 10,
        }
    }

    #[test]
    fn picks_best_free_healthy_model_and_never_paid() {
        let candidates = vec![
            cand("paid/best", false, true, Some(1.0), Some(0.1)),
            cand("down/free", true, false, Some(1.0), Some(0.1)),
            cand("free/b", true, true, Some(0.8), Some(0.4)),
            cand("free/a", true, true, Some(0.8), Some(0.2)),
        ];
        let picked = pick_model(&candidates, "file", "semplice").unwrap();
        assert_eq!(picked.id, "free/a");
        assert!(
            pick_model(
                &[cand("paid/only", false, true, Some(1.0), None)],
                "file",
                "semplice"
            )
            .is_none()
        );
    }

    #[test]
    fn role_and_complexity_follow_the_order_shape() {
        let order = crate::order::Order {
            role: "provider-keys".into(),
            model: "auto".into(),
            kind: "file".into(),
            files: vec!["a".into(), "b".into()],
            reads: vec![],
            base: None,
            goal: "do it".into(),
            steps: vec!["one".into()],
            checks: vec!["ok".into()],
            source_path: "x.md".into(),
            ..Default::default()
        };
        assert_eq!(role_for_order(&order), "agente");
        assert_eq!(complexity_for_order(&order), "media");
    }

    #[test]
    fn catalog_row_becomes_candidate_with_health() {
        let row = json!({
            "id": "on-opr/nvidia/nemotron:free",
            "provider": "openrouter",
            "free": true,
            "health": {"circuit_open": false, "consecutive_failures": 0, "median_ttft": 0.7, "requests": 3, "success": 3}
        });
        let candidate = candidate_from_catalog_row(&row).unwrap();
        assert!(candidate.free && candidate.healthy);
        assert_eq!(candidate.latency_s, Some(0.7));
        assert!(candidate_from_catalog_row(&json!({"id": "openvidia"})).is_none());
        let nim =
            candidate_from_catalog_row(&json!({"id": "vendor/nim", "provider": "nim"})).unwrap();
        assert!(nim.free);
    }
}
