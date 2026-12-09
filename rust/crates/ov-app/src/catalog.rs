//! Optional NVIDIA Build metadata for models already in the live API catalog.
//! Port of `openvidia/catalog.py`.
//!
//! Build's newest page is richer than `/v1/models`, but a Free Endpoint badge does
//! not prove API access. This module only annotates exact API intersections: it
//! never adds or invents a selectable model ID, and a failure never hides the live
//! list. The cache is the same `build-catalog.json` the Python wrote, schema 2.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use ov_probe::clock;
use serde_json::{Map, Value, json};

pub const SOURCE: &str = "https://build.nvidia.com/models";
pub const TTL_SECONDS: f64 = 3600.0;
pub const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_secs(6);
const ATTEMPT_INTERVAL: f64 = 60.0;
const MAX_RECORDS: usize = 200;
const MAX_VISITS: usize = 50_000;

#[derive(Debug, Default)]
struct CatalogState {
    models: Map<String, Value>,
    refreshed_at: f64,
    attempted_at: f64,
    needs_resolution: bool,
}

pub struct BuildCatalog {
    path: PathBuf,
    /// The listing URL; tests point it at a local server, the product at `SOURCE`.
    fetch_base: String,
    http: reqwest::Client,
    enabled: bool,
    state: tokio::sync::Mutex<CatalogState>,
}

/// `_ID.fullmatch`: `publisher/name` with the same alphabet and length caps.
pub fn valid_build_id(value: &str) -> bool {
    let Some((publisher, name)) = value.split_once('/') else {
        return false;
    };
    if name.contains('/') {
        return false;
    }
    let ok = |s: &str, max: usize| {
        !s.is_empty()
            && s.len() <= max
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    ok(publisher, 80) && ok(name, 160)
}

fn text(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn labels(resource: &Map<String, Value>) -> Option<HashMap<String, Vec<String>>> {
    let raw = resource.get("labels")?.as_array()?;
    let mut out = HashMap::new();
    for item in raw {
        let Some(item) = item.as_object() else {
            continue;
        };
        let Some(key) = text(item.get("key")) else {
            continue;
        };
        let Some(values) = item.get("values").and_then(Value::as_array) else {
            continue;
        };
        out.insert(
            key.to_string(),
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
        );
    }
    Some(out)
}

/// `_resource_metadata`: one hosted free chat endpoint, or nothing.
fn resource_metadata(resource: &Map<String, Value>) -> Option<(String, Value)> {
    if text(resource.get("resourceType")) != Some("ENDPOINT") {
        return None;
    }
    let labels = labels(resource)?;
    let publishers = labels.get("publisher")?;
    if publishers.len() != 1 {
        return None;
    }
    let name = text(resource.get("name"))?;
    let model_id = format!("{}/{}", publishers[0], name);
    if !valid_build_id(&model_id) {
        return None;
    }

    let mut tags: Vec<String> = Vec::new();
    for group in ["general", "usecase"] {
        for tag in labels.get(group).into_iter().flatten() {
            if !tags.contains(tag) {
                tags.push(tag.clone());
            }
        }
    }
    tags.truncate(24);
    let normalized: HashSet<String> = tags.iter().map(|t| t.to_lowercase()).collect();
    let free = labels
        .get("nimType")
        .is_some_and(|v| v.iter().any(|t| t == "Free Endpoint"));
    let chat = labels
        .get("playgroundType")
        .is_some_and(|v| v.iter().any(|t| t == "chat"))
        || ["chat", "text-to-text", "tool use", "agentic coding"]
            .iter()
            .any(|t| normalized.contains(*t));
    if !free || !chat {
        return None;
    }

    let updated = text(resource.get("dateModified"))?;
    let updated = clock::iso_utc(clock::parse_iso(updated)?);
    let display = text(resource.get("displayName"))
        .map(|d| d.chars().take(200).collect::<String>())
        .unwrap_or_else(|| model_id.clone());
    let use_cases: Vec<Value> = tags
        .iter()
        .take(24)
        .map(|t| json!(t.chars().take(100).collect::<String>()))
        .collect();
    Some((
        model_id,
        json!({
            "updated_at": updated,
            "use_cases": use_cases,
            "endpoint_kind": "free_chat",
            "source": SOURCE,
            "display_name": display,
        }),
    ))
}

/// Decode the JSON values passed to `self.__next_f.push(...)` without evaluating
/// JavaScript. Each `[1, "<flight text>"]` fragment is concatenated and split into
/// the `id:json` lines Next.js emits.
fn flight_records(html: &str) -> Result<Vec<Value>, String> {
    if html.len() > MAX_HTML_BYTES {
        return Err("catalog page exceeds size limit".into());
    }
    let needle = "self.__next_f.push(";
    let mut fragments = String::new();
    let mut rest = html;
    let mut index = 0usize;
    while let Some(at) = rest.find(needle) {
        if index >= MAX_RECORDS {
            return Err("too many catalog records".into());
        }
        index += 1;
        let after = &rest[at + needle.len()..];
        if let Some(Ok(item)) = serde_json::Deserializer::from_str(after)
            .into_iter::<Value>()
            .next()
            && let Some(pair) = item.as_array()
            && pair.len() == 2
            && pair[0].as_i64() == Some(1)
            && let Some(fragment) = pair[1].as_str()
        {
            fragments.push_str(fragment);
        }
        rest = after;
    }

    let mut records = Vec::new();
    for line in fragments.lines() {
        let Some((_key, body)) = line.split_once(':') else {
            continue;
        };
        if !body.starts_with('{') && !body.starts_with('[') {
            continue;
        }
        if let Ok(value) = serde_json::from_str::<Value>(body) {
            records.push(value);
        }
    }
    Ok(records)
}

fn walk<'a>(
    records: &'a [Value],
    mut visit: impl FnMut(&'a Map<String, Value>),
) -> Result<(), String> {
    let mut stack: Vec<&Value> = records.iter().collect();
    let mut visited = 0usize;
    while let Some(item) = stack.pop() {
        visited += 1;
        if visited > MAX_VISITS {
            return Err("catalog metadata exceeds nesting budget".into());
        }
        match item {
            Value::Object(obj) => {
                visit(obj);
                stack.extend(obj.values());
            }
            Value::Array(items) => stack.extend(items),
            _ => {}
        }
    }
    Ok(())
}

/// `parse_build_metadata`: the free chat endpoints on the latest Build page.
pub fn parse_build_metadata(html: &str) -> Result<Map<String, Value>, String> {
    let records = flight_records(html)?;
    let mut metadata = Map::new();
    walk(&records, |obj| {
        if let Some((model_id, fields)) = resource_metadata(obj) {
            metadata.insert(model_id, fields);
        }
    })?;
    if metadata.is_empty() {
        return Err("no hosted chat metadata found in catalog page".into());
    }
    Ok(metadata)
}

fn resolve_ref<'a>(document: &'a Value, path: &str) -> Option<&'a Value> {
    let mut current = document;
    for key in path.split('/') {
        let key = key.replace("~1", "/").replace("~0", "~");
        current = current.get(&key)?;
    }
    Some(current)
}

/// `_schema_ref`: a local `#/...` reference resolved against the OpenAPI document.
fn schema_ref_value<'a>(document: &'a Value, schema: &'a Value) -> Option<&'a Value> {
    let Some(reference) = schema.get("$ref").and_then(Value::as_str) else {
        return Some(schema);
    };
    let path = reference.strip_prefix("#/")?;
    resolve_ref(document, path)
}

/// `parse_detail_api_ids`: only `model.default` in the official hosted chat
/// request schema counts, and only when the spec targets NVIDIA's API.
pub fn parse_detail_api_ids(html: &str) -> Result<BTreeSet<String>, String> {
    let records = flight_records(html)?;
    let mut found = BTreeSet::new();
    walk(&records, |obj| {
        if !(obj.contains_key("openapi") && obj.contains_key("paths")) {
            return;
        }
        let Some(servers) = obj.get("servers").and_then(Value::as_array) else {
            return;
        };
        let official = servers.iter().any(|server| {
            server
                .get("url")
                .and_then(Value::as_str)
                .map(|url| url.trim_end_matches('/') == "https://integrate.api.nvidia.com/v1")
                .unwrap_or(false)
        });
        if !official {
            return;
        }
        let document = Value::Object(obj.clone());
        let request = obj
            .get("paths")
            .and_then(|p| p.get("/chat/completions"))
            .and_then(|p| p.get("post"))
            .and_then(|p| p.get("requestBody"))
            .and_then(|p| p.get("content"))
            .and_then(|p| p.get("application/json"))
            .and_then(|p| p.get("schema"));
        let Some(request) = request else {
            return;
        };
        let Some(request) = schema_ref_value(&document, request) else {
            return;
        };
        let Some(model) = request.get("properties").and_then(|p| p.get("model")) else {
            return;
        };
        let Some(model) = schema_ref_value(&document, model) else {
            return;
        };
        if let Some(default) = model.get("default").and_then(Value::as_str)
            && valid_build_id(default)
        {
            found.insert(default.to_string());
        }
    })?;
    Ok(found)
}

impl BuildCatalog {
    pub fn new(dir: &Path) -> Self {
        Self::with_source(dir, SOURCE.to_string(), true)
    }

    /// Tests and app assemblies that must not touch build.nvidia.com.
    pub fn offline(dir: &Path) -> Self {
        Self::with_source(dir, SOURCE.to_string(), false)
    }

    /// A local listing URL for tests: `/models` and `/<resource-id>` share one origin.
    /// The cache identity stays `SOURCE`, exactly as on the real host.
    pub fn with_source(dir: &Path, listing_url: String, enabled: bool) -> Self {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        let path = dir.join("build-catalog.json");
        let mut state = CatalogState {
            needs_resolution: true,
            ..CatalogState::default()
        };
        if enabled && let Some(loaded) = load_cache(&path, SOURCE) {
            state = loaded;
        }
        Self {
            path,
            fetch_base: listing_url,
            http,
            enabled,
            state: tokio::sync::Mutex::new(state),
        }
    }

    fn detail_url(&self, resource_id: &str) -> String {
        let base = self
            .fetch_base
            .strip_suffix("/models")
            .unwrap_or(&self.fetch_base);
        format!("{}/{resource_id}", base.trim_end_matches('/'))
    }

    async fn fetch(&self, url: &str) -> Result<String, String> {
        let response = self
            .http
            .get(url)
            .header("Host", "build.nvidia.com")
            .header("Accept", "text/html")
            .header("User-Agent", "openvidia-catalog")
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("catalog fetch status {}", response.status()));
        }
        let mut stream = response.bytes_stream();
        let mut out = Vec::new();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| e.to_string())?;
            if out.len() + chunk.len() > MAX_HTML_BYTES {
                return Err("catalog page exceeds size limit".into());
            }
            out.extend_from_slice(&chunk);
        }
        String::from_utf8(out).map_err(|e| e.to_string())
    }

    async fn refresh(&self, api_ids: &HashSet<String>) {
        if !self.enabled {
            return;
        }
        let now = clock::now();
        {
            let state = self.state.lock().await;
            if (!state.needs_resolution && now - state.refreshed_at < TTL_SECONDS)
                || now - state.attempted_at < ATTEMPT_INTERVAL
            {
                return;
            }
        }
        let mut state = self.state.lock().await;
        let now = clock::now();
        if (!state.needs_resolution && now - state.refreshed_at < TTL_SECONDS)
            || now - state.attempted_at < ATTEMPT_INTERVAL
        {
            return;
        }
        state.attempted_at = now;

        let mut parsed: Option<Map<String, Value>> = None;
        let work = async {
            let html = self.fetch(&self.fetch_base).await?;
            let mut models = parse_build_metadata(&html)?;
            let mut unmatched: Vec<String> = models
                .keys()
                .filter(|id| !api_ids.contains(*id))
                .cloned()
                .collect();
            unmatched.sort_by(|a, b| {
                let date = |m: &Map<String, Value>, id: &String| {
                    m.get(id)
                        .and_then(|v| v.get("updated_at"))
                        .and_then(Value::as_str)
                        .and_then(clock::parse_iso)
                        .unwrap_or(0.0)
                };
                date(&models, b).total_cmp(&date(&models, a))
            });
            unmatched.truncate(4);

            let jobs: Vec<_> = unmatched
                .into_iter()
                .map(|resource_id| {
                    let url = self.detail_url(&resource_id);
                    let publisher = resource_id
                        .split_once('/')
                        .map(|(p, _)| p.to_string())
                        .unwrap_or_default();
                    async move {
                        let html = self.fetch(&url).await?;
                        let candidates = parse_detail_api_ids(&html)?;
                        let mut allowed: Vec<String> = candidates
                            .into_iter()
                            .filter(|candidate| {
                                api_ids.contains(candidate)
                                    && candidate
                                        .split_once('/')
                                        .is_some_and(|(p, _)| p == publisher)
                            })
                            .collect();
                        if allowed.len() == 1 {
                            Ok::<_, String>(Some((resource_id, allowed.remove(0), url)))
                        } else {
                            Ok(None)
                        }
                    }
                })
                .collect();
            for result in futures_util::future::join_all(jobs).await {
                let Ok(Some((resource_id, canonical, url))) = result else {
                    continue;
                };
                let Some(fields) = models.get(&resource_id).cloned() else {
                    continue;
                };
                let mut fields = fields;
                fields["api_model_source"] = json!(url);
                models.insert(canonical, fields);
            }
            parsed = Some(models);
            Ok::<(), String>(())
        };
        let _ = tokio::time::timeout(DEADLINE, work).await;
        let Some(models) = parsed else {
            return;
        };
        let body = json!({
            "schema_version": 2,
            "source": SOURCE,
            "refreshed_at": now,
            "models": models,
        });
        let Ok(text) = serde_json::to_string(&body) else {
            return;
        };
        if ov_config_core::atomic_write::atomic_write(&self.path, &text, 0o600).is_err() {
            return;
        }
        state.models = models;
        state.refreshed_at = now;
        state.needs_resolution = false;
    }

    /// Annotate `models` in place and return the `catalog` summary object.
    pub async fn enrich(&self, models: &mut [Value]) -> Value {
        let api_ids: HashSet<String> = models
            .iter()
            .filter_map(|m| m.get("id").and_then(Value::as_str))
            .map(str::to_string)
            .collect();
        self.refresh(&api_ids).await;
        let state = self.state.lock().await;
        let mut matched = 0u64;
        for model in models.iter_mut() {
            let Some(id) = model.get("id").and_then(Value::as_str) else {
                continue;
            };
            let Some(fields) = state.models.get(id) else {
                continue;
            };
            if let Some(object) = model.as_object_mut() {
                object.insert("catalog".into(), fields.clone());
                matched += 1;
            }
        }
        let refreshed_at = if state.refreshed_at > 0.0 {
            json!(clock::iso_utc(state.refreshed_at))
        } else {
            Value::Null
        };
        let stale = clock::now() - state.refreshed_at >= TTL_SECONDS;
        json!({
            "source": SOURCE,
            "scope": "latest_page",
            "refreshed_at": refreshed_at,
            "stale": stale,
            "matched_models": matched,
        })
    }
}

fn load_cache(path: &Path, source: &str) -> Option<CatalogState> {
    let text = std::fs::read_to_string(path).ok()?;
    let Value::Object(raw) = serde_json::from_str::<Value>(&text).ok()? else {
        return None;
    };
    if raw.get("source").and_then(Value::as_str) != Some(source) {
        return None;
    }
    let Value::Object(models) = raw.get("models")? else {
        return None;
    };
    let refreshed_at = raw.get("refreshed_at")?.as_f64()?;
    if !refreshed_at.is_finite() || !(0.0..=clock::now() + 60.0).contains(&refreshed_at) {
        return None;
    }
    let models: Map<String, Value> = models
        .iter()
        .filter(|(id, fields)| {
            valid_build_id(id)
                && fields.as_object().is_some_and(|f| {
                    f.get("source").and_then(Value::as_str) == Some(source)
                        && f.get("endpoint_kind").and_then(Value::as_str) == Some("free_chat")
                })
        })
        .map(|(id, fields)| (id.clone(), fields.clone()))
        .collect();
    Some(CatalogState {
        models,
        refreshed_at,
        attempted_at: 0.0,
        needs_resolution: raw.get("schema_version").and_then(Value::as_i64) != Some(2),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const LATEST: &str = include_str!("../../../../tests/fixtures/nvidia-build-latest.html");

    #[test]
    fn parses_the_real_next_flight_schema() {
        let metadata = parse_build_metadata(LATEST).unwrap();
        let mistral = &metadata["mistralai/mistral-large-4-1t-a52b"];
        assert_eq!(mistral["display_name"], json!("Mistral Large 4"));
        assert!(
            mistral["updated_at"]
                .as_str()
                .unwrap()
                .starts_with("2026-10-29")
        );
        assert!(
            mistral["use_cases"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t == "Tool Use")
        );
        assert_eq!(mistral["endpoint_kind"], json!("free_chat"));
        assert_eq!(mistral["source"], json!(SOURCE));
        assert!(!metadata.contains_key("black-forest-labs/flux-3-image-klein"));
        assert!(!metadata.contains_key("nvidia/nemotron-3_5-embed-1b"));
    }

    #[test]
    fn unknown_pages_are_failures_not_empty_success() {
        for html in [
            "",
            "<html>not flight</html>",
            r#"<script>self.__next_f.push([1,"1:{}\n"])</script>"#,
        ] {
            assert!(parse_build_metadata(html).is_err(), "{html}");
        }
    }

    #[test]
    fn detail_schema_only_accepts_the_official_host() {
        let html = include_str!("../../../../tests/fixtures/nvidia-build-glm-detail.html");
        assert_eq!(
            parse_detail_api_ids(html).unwrap(),
            BTreeSet::from(["z-ai/glm-5.3-flash".to_string()])
        );
        let other = html.replace("integrate.api.nvidia.com", "other.example");
        assert!(parse_detail_api_ids(&other).unwrap().is_empty());
    }

    #[test]
    fn cache_rejects_corrupt_or_nonfinite_payloads() {
        let d = tempfile::tempdir().unwrap();
        for payload in [
            json!([]),
            json!(null),
            json!({"source": SOURCE, "refreshed_at": "NaN", "models": {}}),
            json!({"source": SOURCE, "refreshed_at": 10f64.powi(100), "models": {}}),
        ] {
            let path = d.path().join("cache.json");
            let mut f = std::fs::File::create(&path).unwrap();
            f.write_all(payload.to_string().as_bytes()).unwrap();
            assert!(load_cache(&path, SOURCE).is_none());
        }
    }

    #[test]
    fn valid_ids_match_the_python_regex_shape() {
        assert!(valid_build_id("z-ai/glm-5.3-flash"));
        assert!(valid_build_id("nvidia/nemotron-3_5-bolt-e4b"));
        assert!(!valid_build_id("nvidia"));
        assert!(!valid_build_id("a/b/c"));
        assert!(!valid_build_id("/name"));
        assert!(!valid_build_id("vendor/"));
        assert!(!valid_build_id("vendor/name with space"));
    }

    #[test]
    fn cache_load_keeps_only_scoped_free_chat_rows() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("build-catalog.json");
        let models = parse_build_metadata(LATEST).unwrap();
        let body = json!({
            "schema_version": 2,
            "source": SOURCE,
            "refreshed_at": clock::now(),
            "models": models,
        });
        std::fs::write(&path, body.to_string()).unwrap();
        let state = load_cache(&path, SOURCE).unwrap();
        assert!(state.refreshed_at > 0.0);
        assert!(!state.needs_resolution);
        assert!(
            state
                .models
                .contains_key("mistralai/mistral-large-4-1t-a52b")
        );
        assert!(
            !state
                .models
                .contains_key("black-forest-labs/flux-3-image-klein")
        );
    }
}
