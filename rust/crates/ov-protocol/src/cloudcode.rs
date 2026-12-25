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
    /// Effort levels the model accepts, already reduced to the suffixes the picker
    /// knows (`low`, `medium`, `high`, `xhigh`). Empty means no effort submenu.
    pub efforts: Vec<String>,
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

/// Effort suffixes the Antigravity picker knows, in submenu order.
pub const EFFORT_SUFFIXES: [&str; 4] = ["low", "medium", "high", "xhigh"];

/// `thinkingLevel` the app keeps on each variant (same scale as the add-model
/// reference: low 1, medium 2, high 3, xhigh 100).
fn thinking_level(suffix: &str) -> u32 {
    match suffix {
        "low" => 1,
        "medium" => 2,
        "high" => 3,
        "xhigh" => 100,
        _ => 0,
    }
}

fn effort_label(suffix: &str) -> &'static str {
    match suffix {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra high",
        _ => "",
    }
}

/// Maps the effort names upstream catalogs use onto the four suffixes the picker
/// knows: `max` settles on `xhigh`, the off levels (`none`, `minimal`) on `low`.
/// Duplicates are dropped and the result is ordered low → xhigh.
pub fn app_efforts(raw: &[&str]) -> Vec<String> {
    let mut out: Vec<&str> = Vec::new();
    for name in raw {
        let suffix = match *name {
            "none" | "minimal" | "low" => "low",
            "medium" => "medium",
            "high" => "high",
            "xhigh" | "max" => "xhigh",
            _ => continue,
        };
        if !out.contains(&suffix) {
            out.push(suffix);
        }
    }
    out.sort_by_key(|suffix| {
        EFFORT_SUFFIXES
            .iter()
            .position(|s| s == suffix)
            .unwrap_or(usize::MAX)
    });
    out.into_iter().map(str::to_string).collect()
}

fn variant_entry(model: &CloudModel, placeholder: usize, suffix: &str) -> Value {
    let mut entry = model_entry(model, placeholder);
    entry["displayName"] = json!(format!("{} ({})", model.display_name, effort_label(suffix)));
    entry["modelUrl"] = json!(format!("gemini-api://{}@{}", model.id, suffix));
    entry["supportsThinking"] = json!(true);
    entry["thinkingLevel"] = json!(thinking_level(suffix));
    entry
}

fn default_suffix<'a>(levels: &[&'a str]) -> &'a str {
    if levels.contains(&"high") {
        "high"
    } else {
        levels.last().copied().unwrap_or("low")
    }
}

/// One picker row: `key` is what the app sends back as the model id and `provider`
/// is the sort section it belongs to.
struct Row {
    key: String,
    provider: &'static str,
}

/// The entries our catalog advertises. A model with effort levels becomes one row
/// per level (`<id>-<suffix>` keys in `models`) plus a `groupedModels` entry, which
/// is what makes the picker fold them into one row with a "Thinking effort"
/// submenu; a model without efforts stays one row under its own id.
struct Catalog {
    models: serde_json::Map<String, Value>,
    grouped: serde_json::Map<String, Value>,
    rows: Vec<Row>,
}

fn build_catalog(models: &[CloudModel], mut slot: impl FnMut() -> usize) -> Catalog {
    let mut entries = serde_json::Map::new();
    let mut grouped = serde_json::Map::new();
    let mut rows = Vec::new();
    for model in models {
        let provider = provider_of(&model.id);
        let levels: Vec<&str> = model
            .efforts
            .iter()
            .map(String::as_str)
            .filter(|suffix| EFFORT_SUFFIXES.contains(suffix))
            .collect();
        if levels.is_empty() {
            entries.insert(model.id.clone(), model_entry(model, slot()));
            rows.push(Row {
                key: model.id.clone(),
                provider,
            });
            continue;
        }
        let mut supported = Vec::new();
        for suffix in &levels {
            let key = format!("{}-{}", model.id, suffix);
            entries.insert(key.clone(), variant_entry(model, slot(), suffix));
            rows.push(Row { key, provider });
            supported.push(json!({
                "thinkingSuffix": suffix,
                "thinkingDisplayName": effort_label(suffix),
            }));
        }
        grouped.insert(
            model.id.clone(),
            json!({
                "displayName": model.display_name,
                "defaultThinkingSuffix": default_suffix(&levels),
                "supportedThinkingLevels": supported,
            }),
        );
    }
    Catalog {
        models: entries,
        grouped,
        rows,
    }
}

/// Provider for a model id, used to split `agentModelSorts` into one section per
/// provider so the Antigravity model picker shows provider names and the models
/// of each provider underneath.
fn provider_of(id: &str) -> &'static str {
    if let Some(rest) = id.strip_prefix("on-") {
        match rest.split_once('/') {
            Some((provider, _)) => match provider {
                "nim" => "NVIDIA NIM",
                "opr" => "OpenRouter",
                "tkr" => "TokenRouter",
                "exp" => "Experiential",
                "zen" => "OpenCode Zen",
                _ => "OpenVidia",
            },
            None => "OpenVidia",
        }
    } else if id == "openvidia" {
        "OpenVidia"
    } else if id.starts_with("claude-") {
        "Anthropic"
    } else if id.contains('/') {
        // The unprefixed catalog is NVIDIA NIM.
        "NVIDIA NIM"
    } else {
        "OpenVidia"
    }
}

/// One `agentModelSorts` entry per provider, in a fixed order. Each entry has one
/// group holding the picker row keys of that provider.
fn provider_sorts(rows: &[Row]) -> Vec<Value> {
    const ORDER: &[&str] = &[
        "NVIDIA NIM",
        "OpenRouter",
        "TokenRouter",
        "Experiential",
        "OpenCode Zen",
        "Anthropic",
        "OpenVidia",
    ];
    let mut by_provider: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for row in rows {
        by_provider
            .entry(row.provider.to_string())
            .or_default()
            .push(row.key.clone());
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for provider in ORDER {
        if let Some(ids) = by_provider.get(*provider) {
            out.push(json!({
                "displayName": provider,
                "groups": [{"displayName": "Models", "modelIds": ids}],
            }));
            seen.insert(provider.to_string());
        }
    }
    for (provider, ids) in &by_provider {
        if !seen.contains(provider) {
            out.push(json!({
                "displayName": provider,
                "groups": [{"displayName": "Models", "modelIds": ids}],
            }));
        }
    }
    out
}

/// Only our models (no Google account, or Google unreachable).
pub fn fetch_available_models(models: &[CloudModel]) -> Value {
    let mut next = 400;
    let catalog = build_catalog(models, || {
        let placeholder = next;
        next += 1;
        placeholder
    });
    // The default row is the first model's default level: the grouped default for a
    // thinking model, the bare id otherwise.
    let default_id = models
        .first()
        .map(|model| {
            let levels: Vec<&str> = model
                .efforts
                .iter()
                .map(String::as_str)
                .filter(|suffix| EFFORT_SUFFIXES.contains(suffix))
                .collect();
            if levels.is_empty() {
                model.id.clone()
            } else {
                format!("{}-{}", model.id, default_suffix(&levels))
            }
        })
        .unwrap_or_default();
    let mut body = json!({
        "models": Value::Object(catalog.models),
        "defaultAgentModelId": default_id,
        "agentModelSorts": provider_sorts(&catalog.rows),
    });
    if !catalog.grouped.is_empty() {
        body["groupedModels"] = Value::Object(catalog.grouped);
    }
    body
}

/// Adds our models to the real `fetchAvailableModels` answer of Google: native entries, defaults and sorts stay.
/// Placeholders already used by Google are skipped; our row keys join every existing group, or new provider
/// sorts when there are none.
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
    let catalog = build_catalog(ours, || {
        while used.contains(&next) {
            next += 1;
        }
        let placeholder = next;
        next += 1;
        placeholder
    });
    let mut entries = result
        .get("models")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (key, entry) in catalog.models {
        entries.insert(key, entry);
    }
    result["models"] = Value::Object(entries);
    if !catalog.grouped.is_empty() {
        let mut grouped = result
            .get("groupedModels")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        for (key, entry) in catalog.grouped {
            grouped.insert(key, entry);
        }
        result["groupedModels"] = Value::Object(grouped);
    }
    // Our models go into one section per provider and never into Google's groups:
    // appending to every existing group mixed them into Google's sections and
    // listed them once per group (the `openvidia` alias showed up twice).
    let our_keys: std::collections::HashSet<&str> =
        catalog.rows.iter().map(|row| row.key.as_str()).collect();
    let mut sorts: Vec<Value> = Vec::new();
    if let Some(google_sorts) = result.get("agentModelSorts").and_then(Value::as_array) {
        for sort in google_sorts {
            let mut cleaned = sort.clone();
            if let Some(groups) = cleaned.get_mut("groups").and_then(Value::as_array_mut) {
                for group in groups {
                    if let Some(list) = group.get_mut("modelIds").and_then(Value::as_array_mut) {
                        list.retain(|id| {
                            id.as_str().map(|s| !our_keys.contains(s)).unwrap_or(true)
                        });
                    }
                }
            }
            sorts.push(cleaned);
        }
    }
    let mut ours = provider_sorts(&catalog.rows);
    ours.append(&mut sorts);
    result["agentModelSorts"] = Value::Array(ours);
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
                efforts: Vec::new(),
            },
            CloudModel {
                id: "model-b".to_string(),
                display_name: "Model B".to_string(),
                context_window: 64_000,
                max_output: 8_000,
                efforts: Vec::new(),
            },
        ]
    }

    fn model(id: &str, efforts: &[&str]) -> CloudModel {
        CloudModel {
            id: id.to_string(),
            display_name: id.to_string(),
            context_window: 128_000,
            max_output: 8192,
            efforts: efforts.iter().map(|s| s.to_string()).collect(),
        }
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
    fn thinking_models_become_rows_with_a_grouped_submenu() {
        let models = vec![
            model("on-nim/moonshotai/kimi-k3.1-pro", &["low", "high", "xhigh"]),
            model("model-b", &[]),
        ];
        let body = fetch_available_models(&models);
        // The base id is not a row: the picker only sees the variants.
        assert!(
            body["models"]
                .get("on-nim/moonshotai/kimi-k3.1-pro")
                .is_none()
        );
        assert_eq!(
            body["models"]["on-nim/moonshotai/kimi-k3.1-pro-low"]["displayName"],
            "on-nim/moonshotai/kimi-k3.1-pro (Low)"
        );
        assert_eq!(
            body["models"]["on-nim/moonshotai/kimi-k3.1-pro-low"]["supportsThinking"],
            true
        );
        assert_eq!(
            body["models"]["on-nim/moonshotai/kimi-k3.1-pro-low"]["thinkingLevel"],
            1
        );
        assert_eq!(
            body["models"]["on-nim/moonshotai/kimi-k3.1-pro-xhigh"]["thinkingLevel"],
            100
        );
        assert_eq!(
            body["models"]["on-nim/moonshotai/kimi-k3.1-pro-high"]["modelUrl"],
            "gemini-api://on-nim/moonshotai/kimi-k3.1-pro@high"
        );
        assert_eq!(body["models"]["model-b"]["displayName"], "model-b");
        // groupedModels folds the variants into one picker row with the submenu.
        assert_eq!(
            body["groupedModels"]["on-nim/moonshotai/kimi-k3.1-pro"]["displayName"],
            "on-nim/moonshotai/kimi-k3.1-pro"
        );
        assert_eq!(
            body["groupedModels"]["on-nim/moonshotai/kimi-k3.1-pro"]["defaultThinkingSuffix"],
            "high"
        );
        assert_eq!(
            body["groupedModels"]["on-nim/moonshotai/kimi-k3.1-pro"]["supportedThinkingLevels"],
            json!([
                {"thinkingSuffix": "low", "thinkingDisplayName": "Low"},
                {"thinkingSuffix": "high", "thinkingDisplayName": "High"},
                {"thinkingSuffix": "xhigh", "thinkingDisplayName": "Extra high"},
            ])
        );
        assert!(body["groupedModels"].get("model-b").is_none());
        // The sorts list the variant keys, never the bare id.
        let ids: Vec<Value> = body["agentModelSorts"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|sort| sort["groups"].as_array().into_iter().flatten())
            .flat_map(|group| group["modelIds"].as_array().into_iter().flatten())
            .cloned()
            .collect();
        assert!(ids.contains(&json!("on-nim/moonshotai/kimi-k3.1-pro-high")));
        assert!(!ids.contains(&json!("on-nim/moonshotai/kimi-k3.1-pro")));
        // The default is the first model's grouped default.
        assert_eq!(
            body["defaultAgentModelId"],
            "on-nim/moonshotai/kimi-k3.1-pro-high"
        );
    }

    #[test]
    fn app_efforts_maps_and_orders() {
        let raw = ["max", "none", "low", "xhigh", "medium", "high", "weird"];
        assert_eq!(app_efforts(&raw), vec!["low", "medium", "high", "xhigh"]);
        assert!(app_efforts(&[]).is_empty());
    }

    #[test]
    fn provider_sorts_splits_by_provider() {
        let models = vec![
            model("on-nim/a", &[]),
            model("on-opr/b", &[]),
            model("on-tkr/c", &[]),
            model("on-exp/d", &[]),
            model("on-zen/e", &[]),
            model("claude-x", &[]),
            model("openvidia", &[]),
            model("moonshotai/kimi-k3.1-pro", &[]),
        ];
        let body = fetch_available_models(&models);
        let names: Vec<&str> = body["agentModelSorts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|sort| sort["displayName"].as_str())
            .collect();
        assert_eq!(
            names,
            vec![
                "NVIDIA NIM",
                "OpenRouter",
                "TokenRouter",
                "Experiential",
                "OpenCode Zen",
                "Anthropic",
                "OpenVidia"
            ]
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
        // Our rows get their own provider section, never Google's group.
        assert_eq!(out["agentModelSorts"][0]["displayName"], "OpenVidia");
        assert_eq!(
            out["agentModelSorts"][0]["groups"][0]["modelIds"],
            json!(["model-a", "model-b"])
        );
        assert_eq!(out["agentModelSorts"][1]["displayName"], "Recommended");
        assert_eq!(
            out["agentModelSorts"][1]["groups"][0]["modelIds"],
            json!(["gemini-x"])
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
    fn merge_models_adds_variants_and_grouped_models() {
        let upstream = json!({
            "models": {"gemini-x": {"displayName": "Gemini X", "model": "MODEL_PLACEHOLDER_M400"}},
            "groupedModels": {"gemini-x": {"displayName": "Gemini X"}},
            "agentModelSorts": [{"displayName": "Recommended", "groups": [{"modelIds": ["gemini-x"]}]}],
        });
        let ours = vec![model("on-nim/moonshotai/kimi-k3.1-pro", &["low", "high"])];
        let out = merge_models(&upstream, &ours);
        assert_eq!(
            out["models"]["on-nim/moonshotai/kimi-k3.1-pro-low"]["model"],
            "MODEL_PLACEHOLDER_M401"
        );
        assert_eq!(
            out["models"]["on-nim/moonshotai/kimi-k3.1-pro-high"]["model"],
            "MODEL_PLACEHOLDER_M402"
        );
        assert_eq!(
            out["groupedModels"]["on-nim/moonshotai/kimi-k3.1-pro"]["defaultThinkingSuffix"],
            "high"
        );
        assert_eq!(out["groupedModels"]["gemini-x"]["displayName"], "Gemini X");
        assert_eq!(out["agentModelSorts"][0]["displayName"], "NVIDIA NIM");
        assert_eq!(
            out["agentModelSorts"][0]["groups"][0]["modelIds"],
            json!([
                "on-nim/moonshotai/kimi-k3.1-pro-low",
                "on-nim/moonshotai/kimi-k3.1-pro-high"
            ])
        );
        assert_eq!(out["agentModelSorts"][1]["displayName"], "Recommended");
        assert_eq!(
            out["agentModelSorts"][1]["groups"][0]["modelIds"],
            json!(["gemini-x"])
        );
    }

    #[test]
    fn merge_models_never_duplicates_our_ids_in_google_groups() {
        // Google sends two groups that list the same model: our rows must appear
        // once, in their provider section, and not leak into either group.
        let upstream = json!({
            "models": {
                "gemini-x": {"displayName": "Gemini X", "model": "MODEL_PLACEHOLDER_M400"},
                "gemini-y": {"displayName": "Gemini Y", "model": "MODEL_PLACEHOLDER_M401"},
            },
            "agentModelSorts": [
                {"displayName": "Recommended", "groups": [{"modelIds": ["gemini-x", "gemini-y"]}]},
                {"displayName": "More", "groups": [{"modelIds": ["gemini-x"]}]},
            ],
        });
        let ours = vec![model("openvidia", &[])];
        let out = merge_models(&upstream, &ours);
        let ids: Vec<String> = out["agentModelSorts"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|sort| sort["groups"].as_array().into_iter().flatten())
            .flat_map(|group| group["modelIds"].as_array().into_iter().flatten())
            .filter_map(|id| id.as_str().map(str::to_string))
            .collect();
        assert_eq!(
            ids.iter().filter(|id| *id == "openvidia").count(),
            1,
            "openvidia must appear once, got {ids:?}"
        );
        assert_eq!(out["agentModelSorts"][0]["displayName"], "OpenVidia");
        assert_eq!(
            out["agentModelSorts"][0]["groups"][0]["modelIds"],
            json!(["openvidia"])
        );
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
