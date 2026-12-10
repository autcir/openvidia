//! Shapes for the Antigravity ("Cloud Code") backend endpoints that OpenVidia
//! answers locally instead of forwarding to Google. The response field names
//! were taken from the reference tests under `docs/antigravity/reference/tests`
//! (google-personal-flow, google-onboarding, cloudCodeDiscovery) and the
//! reference `proxy/modelCatalog.ts`.

use serde_json::{Value, json};

/// A model to advertise in `fetchAvailableModels`.
pub struct CloudModel {
    pub id: String,
    pub display_name: String,
    pub context_window: u32,
    pub max_output: u32,
}

/// Free-tier account, already onboarded, with a fixed local project. The app registers the project id and the
/// tier from this answer; without them it reports that no models are available for the account.
pub fn load_code_assist() -> Value {
    json!({
        "currentTier": {
            "id": "free-tier",
            "name": "OpenVidia",
            "description": "Local OpenVidia proxy",
        },
        "allowedTiers": [{"id": "free-tier", "isDefault": true}],
        "cloudaicompanionProject": "openvidia-cloud-code-project",
        "paidTier": {"usesGcpTos": false},
    })
}

/// Finished long-running onboarding operation.
pub fn onboard_user() -> Value {
    json!({
        "name": "operations/openvidia-onboard",
        "done": true,
        "response": {
            "@type": "type.googleapis.com/google.internal.cloud.code.v1internal.OnboardUserResponse",
            "cloudaicompanionProject": {
                "id": "openvidia-cloud-code-project",
                "name": "projects/openvidia-cloud-code-project",
            },
        },
    })
}

/// No experiments and no flags.
pub fn list_experiments() -> Value {
    json!({
        "experimentIds": [],
        "flags": [],
    })
}

/// Generous quota with a single bucket at full remaining fraction.
pub fn retrieve_user_quota_summary() -> Value {
    json!({
        "buckets": [{"bucketId": "generous", "remainingFraction": 1}],
    })
}

// Entry shape taken from the add-model project and the `ModelDetails` descriptor in the app binary.
pub fn fetch_available_models(models: &[CloudModel]) -> Value {
    // Each custom model needs its own native placeholder enum (`MODEL_PLACEHOLDER_M<n>`), a provider and a
    // tokenizer type; without them the app cannot resolve a "plan model" and refuses to run the agent.
    let entries: serde_json::Map<String, Value> = models
        .iter()
        .enumerate()
        .map(|(index, model)| {
            (
                model.id.clone(),
                json!({
                    "displayName": model.display_name,
                    "recommended": true,
                    "maxTokens": model.context_window,
                    "maxOutputTokens": model.max_output,
                    "tokenizerType": "LLAMA_WITH_SPECIAL",
                    "model": format!("MODEL_PLACEHOLDER_M{}", 400 + index),
                    "apiProvider": "API_PROVIDER_GOOGLE_GEMINI",
                    "modelProvider": "MODEL_PROVIDER_GOOGLE",
                }),
            )
        })
        .collect();
    // The model picker is built from `agentModelSorts` (groups of ids); the map alone shows an empty list.
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    json!({
        "models": Value::Object(entries),
        "defaultAgentModelId": ids.first().copied().unwrap_or(""),
        "agentModelSorts": [{
            "displayName": "OpenVidia",
            "groups": [{ "modelIds": ids }],
        }],
    })
}

/// Maps a Cloud Code method name to itself, or `None` when unknown.
pub fn route(method: &str) -> Option<&'static str> {
    match method {
        "loadCodeAssist" => Some("loadCodeAssist"),
        "onboardUser" => Some("onboardUser"),
        "listExperiments" => Some("listExperiments"),
        "retrieveUserQuotaSummary" => Some("retrieveUserQuotaSummary"),
        "fetchAvailableModels" => Some("fetchAvailableModels"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_models() -> Vec<CloudModel> {
        vec![
            CloudModel {
                id: "model-a".to_string(),
                display_name: "Model A".to_string(),
                context_window: 128_000,
                max_output: 16_000,
            },
            CloudModel {
                id: "model-b".to_string(),
                display_name: "Model B".to_string(),
                context_window: 64_000,
                max_output: 8_000,
            },
        ]
    }

    #[test]
    fn load_code_assist_reports_free_tier() {
        let body = load_code_assist();
        assert_eq!(body["allowedTiers"][0]["id"], "free-tier");
        assert_eq!(body["allowedTiers"][0]["isDefault"], true);
        assert_eq!(body["paidTier"]["usesGcpTos"], false);
        assert_eq!(body["currentTier"]["id"], "free-tier");
        assert_eq!(
            body["cloudaicompanionProject"],
            "openvidia-cloud-code-project"
        );
    }

    #[test]
    fn onboard_user_is_done_and_has_project() {
        let body = onboard_user();
        assert_eq!(body["done"], true);
        assert!(body["response"]["cloudaicompanionProject"]["id"].is_string());
        assert_eq!(
            body["response"]["@type"],
            "type.googleapis.com/google.internal.cloud.code.v1internal.OnboardUserResponse"
        );
    }

    #[test]
    fn list_experiments_is_empty() {
        let body = list_experiments();
        assert_eq!(body["experimentIds"].as_array().map(Vec::len), Some(0));
        assert_eq!(body["flags"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn retrieve_user_quota_summary_is_full() {
        let body = retrieve_user_quota_summary();
        assert_eq!(
            body["buckets"],
            json!([{"bucketId": "generous", "remainingFraction": 1}])
        );
    }

    #[test]
    fn fetch_available_models_keys_by_id() {
        let body = fetch_available_models(&sample_models());
        assert_eq!(body["models"].as_object().map(|m| m.len()), Some(2));
        assert_eq!(body["models"]["model-a"]["displayName"], "Model A");
        assert_eq!(body["models"]["model-a"]["maxTokens"], 128_000);
        assert_eq!(body["models"]["model-a"]["maxOutputTokens"], 16_000);
        assert_eq!(body["models"]["model-a"]["model"], "MODEL_PLACEHOLDER_M400");
        assert_eq!(body["models"]["model-b"]["model"], "MODEL_PLACEHOLDER_M401");
        assert_eq!(
            body["models"]["model-a"]["modelProvider"],
            "MODEL_PROVIDER_GOOGLE"
        );
        assert_eq!(body["models"]["model-b"]["displayName"], "Model B");
        assert_eq!(body["models"]["model-b"]["maxTokens"], 64_000);
        assert_eq!(body["models"]["model-b"]["maxOutputTokens"], 8_000);
        assert_eq!(body["defaultAgentModelId"], "model-a");
        assert_eq!(
            body["agentModelSorts"][0]["groups"][0]["modelIds"],
            serde_json::json!(["model-a", "model-b"])
        );
    }

    #[test]
    fn route_maps_known_methods_and_rejects_unknown() {
        assert_eq!(route("loadCodeAssist"), Some("loadCodeAssist"));
        assert_eq!(route("onboardUser"), Some("onboardUser"));
        assert_eq!(route("listExperiments"), Some("listExperiments"));
        assert_eq!(
            route("retrieveUserQuotaSummary"),
            Some("retrieveUserQuotaSummary")
        );
        assert_eq!(route("fetchAvailableModels"), Some("fetchAvailableModels"));
        assert_eq!(route("generateContent"), None);
        assert_eq!(route(""), None);
    }
}
