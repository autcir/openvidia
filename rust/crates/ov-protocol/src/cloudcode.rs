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

fn model_entry(model: &CloudModel, placeholder: usize) -> Value {
    // Each custom model needs its own native placeholder enum (`MODEL_PLACEHOLDER_M<n>`), a provider and a
    // tokenizer type; without them the app cannot resolve a "plan model" and refuses to run the agent.
    // Entry shape taken from the add-model project and the `ModelDetails` descriptor in the app binary.
    json!({
        "displayName": model.display_name,
        "recommended": true,
        "maxTokens": model.context_window,
        "maxOutputTokens": model.max_output,
        "tokenizerType": "LLAMA_WITH_SPECIAL",
        "model": format!("MODEL_PLACEHOLDER_M{placeholder}"),
        "apiProvider": "API_PROVIDER_GOOGLE_GEMINI",
        "modelProvider": "MODEL_PROVIDER_GOOGLE",
    })
}

/// Only our models (no Google account, or Google unreachable).
pub fn fetch_available_models(models: &[CloudModel]) -> Value {
    let entries: serde_json::Map<String, Value> = models
        .iter()
        .enumerate()
        .map(|(index, model)| (model.id.clone(), model_entry(model, 400 + index)))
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

/// Adds our models to the real `fetchAvailableModels` answer of Google: native entries, defaults and sorts stay.
/// Placeholders already used by Google are skipped; our ids join every existing group, or a new sort if none.
pub fn merge_models(upstream: &Value, ours: &[CloudModel]) -> Value {
    let mut result = match upstream {
        Value::Object(map) => Value::Object(map.clone()),
        _ => json!({}),
    };
    if ours.is_empty() {
        return result;
    }
    let used: std::collections::BTreeSet<usize> = result
        .get("models")
        .and_then(Value::as_object)
        .map(|models| {
            models
                .values()
                .filter_map(|entry| entry.get("model").and_then(Value::as_str))
                .filter_map(|name| name.strip_prefix("MODEL_PLACEHOLDER_M"))
                .filter_map(|n| n.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    let mut next = 400;
    let mut entries = result
        .get("models")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for model in ours {
        while used.contains(&next) {
            next += 1;
        }
        entries.insert(model.id.clone(), model_entry(model, next));
        next += 1;
    }
    result["models"] = Value::Object(entries);
    let ids: Vec<Value> = ours.iter().map(|m| Value::String(m.id.clone())).collect();
    let mut attached = false;
    if let Some(sorts) = result
        .get_mut("agentModelSorts")
        .and_then(Value::as_array_mut)
    {
        for sort in sorts {
            let Some(groups) = sort.get_mut("groups").and_then(Value::as_array_mut) else {
                continue;
            };
            for group in groups {
                let Some(list) = group.get_mut("modelIds").and_then(Value::as_array_mut) else {
                    continue;
                };
                for id in &ids {
                    if !list.contains(id) {
                        list.push(id.clone());
                    }
                }
                attached = true;
            }
        }
    }
    if !attached {
        let sort = json!({"displayName": "OpenVidia", "groups": [{"modelIds": ids}]});
        match result
            .get_mut("agentModelSorts")
            .and_then(Value::as_array_mut)
        {
            Some(sorts) => sorts.push(sort),
            None => result["agentModelSorts"] = json!([sort]),
        }
    }
    result
}

/// Appends our ids to the `orchestrator-model-roles` flag of Google's `listExperiments` answer, so the agent
/// accepts them as orchestrator and executor. Anything that does not look as expected is returned unchanged.
pub fn merge_orchestrator_roles(upstream: &Value, ids: &[String]) -> Value {
    let mut result = upstream.clone();
    let Some(flags) = result.get_mut("flags").and_then(Value::as_array_mut) else {
        return result;
    };
    for flag in flags {
        if flag.get("name").and_then(Value::as_str) != Some("orchestrator-model-roles") {
            continue;
        }
        let Some(key) = ["stringValue", "string_value"]
            .into_iter()
            .find(|key| flag.get(*key).is_some_and(Value::is_string))
        else {
            continue;
        };
        let Some(mut roles) = flag
            .get(key)
            .and_then(Value::as_str)
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
        else {
            continue;
        };
        let mut changed = false;
        for role in ["orchestrators", "executors"] {
            let Some(list) = roles.get_mut(role).and_then(Value::as_array_mut) else {
                continue;
            };
            for id in ids {
                let value = Value::String(id.clone());
                if !list.contains(&value) {
                    list.push(value);
                    changed = true;
                }
            }
        }
        if changed {
            flag[key] = Value::String(roles.to_string());
        }
    }
    result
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

    #[test]
    fn merge_models_keeps_native_entries_and_skips_used_placeholders() {
        let upstream = json!({
            "models": {"gemini-x": {"displayName": "Gemini X", "model": "MODEL_PLACEHOLDER_M400"}},
            "defaultAgentModelId": "gemini-x",
            "agentModelSorts": [{"displayName": "Recommended", "groups": [{"modelIds": ["gemini-x"]}]}],
        });
        let out = merge_models(&upstream, &sample_models());
        assert_eq!(out["defaultAgentModelId"], "gemini-x");
        assert_eq!(out["models"]["gemini-x"]["displayName"], "Gemini X");
        assert_eq!(out["models"]["model-a"]["model"], "MODEL_PLACEHOLDER_M401");
        assert_eq!(out["models"]["model-b"]["model"], "MODEL_PLACEHOLDER_M402");
        assert_eq!(
            out["agentModelSorts"][0]["groups"][0]["modelIds"],
            json!(["gemini-x", "model-a", "model-b"])
        );
    }

    #[test]
    fn merge_models_creates_a_sort_when_google_sent_none() {
        let out = merge_models(&json!({"models": {}}), &sample_models());
        assert_eq!(out["agentModelSorts"][0]["displayName"], "OpenVidia");
        assert_eq!(out["models"].as_object().map(|m| m.len()), Some(2));
        assert_eq!(merge_models(&json!({"a": 1}), &[]), json!({"a": 1}));
    }

    #[test]
    fn merge_orchestrator_roles_appends_once() {
        let roles = json!({"orchestrators": ["g1"], "executors": ["g1"], "other": 5}).to_string();
        let upstream = json!({"flags": [
            {"name": "x", "stringValue": "keep"},
            {"name": "orchestrator-model-roles", "stringValue": roles},
        ]});
        let ids = vec!["model-a".to_string()];
        let once = merge_orchestrator_roles(&upstream, &ids);
        let twice = merge_orchestrator_roles(&once, &ids);
        assert_eq!(once, twice);
        let text = once["flags"][1]["stringValue"].as_str().unwrap_or("");
        let parsed: Value = serde_json::from_str(text).unwrap_or_default();
        assert_eq!(parsed["orchestrators"], json!(["g1", "model-a"]));
        assert_eq!(parsed["executors"], json!(["g1", "model-a"]));
        assert_eq!(parsed["other"], 5);
        assert_eq!(once["flags"][0]["stringValue"], "keep");
        let odd =
            json!({"flags": [{"name": "orchestrator-model-roles", "stringValue": "not json"}]});
        assert_eq!(merge_orchestrator_roles(&odd, &ids), odd);
    }
}
