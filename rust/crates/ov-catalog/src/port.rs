//! The Rust port of `openvidia/catalog.py` (the pure parsing half).
//!
//! `BuildCatalog` (the async one-hour cache with a network fetch) stays Python off the request
//! path. This port covers the Next-Flight parser and the official request-schema resolver, which
//! is what `tests/test_catalog.py` exercises. `enrich_models` is test-only and is not ported.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;

const SOURCE: &str = "https://build.nvidia.com/models";
const MAX_HTML_BYTES: usize = 2 * 1024 * 1024;
const FLIGHT_MARKER: &str = "self.__next_f.push(";

fn is_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// `_ID.fullmatch(model_id)` for `^[a-zA-Z0-9_.-]{1,80}/[a-zA-Z0-9_.-]{1,160}$`.
fn is_model_id(s: &str) -> bool {
    let mut parts = s.split('/');
    let (vendor, name, extra) = (parts.next(), parts.next(), parts.next());
    if extra.is_some() {
        return false;
    }
    let (Some(vendor), Some(name)) = (vendor, name) else {
        return false;
    };
    let vendor_ok = (1..=80).contains(&vendor.chars().count()) && vendor.chars().all(is_id_char);
    let name_ok = (1..=160).contains(&name.chars().count()) && name.chars().all(is_id_char);
    vendor_ok && name_ok
}

/// Decode the JSON fragments from Next Flight without evaluating JavaScript.
fn flight_records(html: &str) -> Result<Vec<Value>, String> {
    if html.len() > MAX_HTML_BYTES {
        return Err("ValueError: catalog page exceeds size limit".to_string());
    }
    let mut fragments: Vec<String> = Vec::new();
    for (index, (pos, _)) in html.match_indices(FLIGHT_MARKER).enumerate() {
        if index >= 200 {
            return Err("ValueError: too many catalog records".to_string());
        }
        let start = pos + FLIGHT_MARKER.len();
        let rest = &html[start..];
        let mut de = serde_json::Deserializer::from_str(rest);
        if let Ok(Value::Array(arr)) = Value::deserialize(&mut de) {
            if arr.len() == 2 && arr[0].as_i64() == Some(1) {
                if let Value::String(frag) = &arr[1] {
                    fragments.push(frag.clone());
                }
            }
        }
    }
    let joined = fragments.concat();
    let mut records = Vec::new();
    for line in joined.split('\n') {
        let body = match line.split_once(':') {
            Some((_key, body)) => body,
            None => continue,
        };
        if !(body.starts_with('{') || body.starts_with('[')) {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(body) {
            records.push(v);
        }
    }
    Ok(records)
}

fn labels_map(resource: &Value) -> Option<std::collections::BTreeMap<String, Vec<String>>> {
    let raw = resource.get("labels")?.as_array()?;
    let mut out = std::collections::BTreeMap::new();
    for item in raw {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let Some(key) = obj.get("key").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(values) = obj.get("values").and_then(|v| v.as_array()) else {
            continue;
        };
        let vals: Vec<String> = values
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        out.insert(key.to_string(), vals);
    }
    Some(out)
}

fn parse_iso_to_utc_iso8601(text: &str) -> Option<String> {
    // Accept `datetime.fromisoformat` forms ending with `Z` or an offset; emit UTC isoformat.
    let normalized = text.replace('Z', "+00:00");
    let (date, rest) = normalized
        .split_once('T')
        .or_else(|| normalized.split_once(' '))?;
    let mut dparts = date.split('-');
    let year: i64 = dparts.next()?.parse().ok()?;
    let month: i64 = dparts.next()?.parse().ok()?;
    let day: i64 = dparts.next()?.parse().ok()?;
    let mut offset = 0i64;
    let mut time_part = rest;
    if let Some(idx) = rest.rfind(['+', '-']) {
        if idx > 0 {
            let sign = if rest.as_bytes()[idx] == b'-' { -1 } else { 1 };
            let off = &rest[idx + 1..];
            let mut op = off.split(':');
            let oh: i64 = op.next().unwrap_or("0").parse().ok()?;
            let om: i64 = op.next().unwrap_or("0").parse().unwrap_or(0);
            offset = sign * (oh * 3600 + om * 60);
            time_part = &rest[..idx];
        }
    }
    let mut tparts = time_part.split(':');
    let hh: i64 = tparts.next()?.parse().ok()?;
    let mm: i64 = tparts.next()?.parse().ok()?;
    let ss_field = tparts.next().unwrap_or("0");
    let (ss_str, frac) = match ss_field.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (ss_field, None),
    };
    let ss: i64 = ss_str.parse().ok()?;
    let _ = (year, month, day, hh, mm, ss, frac);
    let total = days_from_civil(year, month as u32, day as u32) * 86_400 + hh * 3600 + mm * 60 + ss
        - offset;
    Some(iso_utc(total))
}

fn iso_utc(total: i64) -> String {
    let days = total.div_euclid(86_400);
    let rem = total.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}+00:00",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

fn resource_metadata(resource: &Value) -> Option<(String, Value)> {
    if resource.get("resourceType").and_then(|v| v.as_str()) != Some("ENDPOINT") {
        return None;
    }
    let labels = labels_map(resource)?;
    let publishers = labels.get("publisher").cloned().unwrap_or_default();
    let name = resource.get("name")?.as_str()?;
    if publishers.len() != 1 {
        return None;
    }
    let model_id = format!("{}/{}", publishers[0], name);
    if !is_model_id(&model_id) {
        return None;
    }
    let mut tags: Vec<String> = Vec::new();
    let mut seen = BTreeSet::new();
    for key in ["general", "usecase"] {
        if let Some(vals) = labels.get(key) {
            for v in vals {
                if seen.insert(v.clone()) {
                    tags.push(v.clone());
                }
            }
        }
    }
    tags.truncate(24);
    let normalized: BTreeSet<String> = tags.iter().map(|t| t.to_lowercase()).collect();
    let free = labels
        .get("nimType")
        .is_some_and(|v| v.iter().any(|x| x == "Free Endpoint"));
    let playground = labels.get("playgroundType").cloned().unwrap_or_default();
    let chat = playground.iter().any(|x| x == "chat")
        || normalized.iter().any(|n| {
            matches!(
                n.as_str(),
                "chat" | "text-to-text" | "tool use" | "agentic coding"
            )
        });
    if !free || !chat {
        return None;
    }
    let updated = resource.get("dateModified")?.as_str()?;
    let updated = parse_iso_to_utc_iso8601(updated)?;
    let display = resource.get("displayName");
    let display_name = match display.and_then(|v| v.as_str()) {
        Some(d) => truncate_chars(d, 200),
        None => model_id.clone(),
    };
    let use_cases: Vec<String> = tags.iter().map(|t| truncate_chars(t, 100)).collect();
    let fields = serde_json::json!({
        "updated_at": updated,
        "use_cases": use_cases,
        "endpoint_kind": "free_chat",
        "source": SOURCE,
        "display_name": display_name,
    });
    Some((model_id, fields))
}

fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Port of `parse_build_metadata` (`openvidia/catalog.py:105`).
pub fn parse_build_metadata(html: String) -> Result<Value, String> {
    let mut records = flight_records(&html)?;
    let mut metadata = serde_json::Map::new();
    let mut visited = 0usize;
    while let Some(item) = records.pop() {
        visited += 1;
        if visited > 50_000 {
            return Err("ValueError: catalog metadata exceeds nesting budget".to_string());
        }
        if let Value::Object(obj) = &item {
            if let Some((model_id, fields)) = resource_metadata(&item) {
                metadata.insert(model_id, fields);
            }
            records.extend(obj.values().cloned());
        } else if let Value::Array(arr) = &item {
            records.extend(arr.iter().cloned());
        }
    }
    if metadata.is_empty() {
        return Err("ValueError: no hosted chat metadata found in catalog page".to_string());
    }
    Ok(Value::Object(metadata))
}

fn schema_ref(spec: &Value, schema: &Value) -> Value {
    let reference = match schema.get("$ref").and_then(|v| v.as_str()) {
        Some(r) => r,
        None => return schema.clone(),
    };
    if !reference.starts_with("#/") {
        return Value::Object(serde_json::Map::new());
    }
    let mut resolved = spec.clone();
    for key in reference[2..].split('/') {
        let key = key.replace("~1", "/").replace("~0", "~");
        match resolved.get(&key) {
            Some(next) => resolved = next.clone(),
            None => return Value::Object(serde_json::Map::new()),
        }
    }
    if resolved.is_object() {
        resolved
    } else {
        Value::Object(serde_json::Map::new())
    }
}

/// Port of `parse_detail_api_ids` (`openvidia/catalog.py:142`).
pub fn parse_detail_api_ids(html: String) -> Result<Value, String> {
    let mut records = flight_records(&html)?;
    let mut found: BTreeSet<String> = BTreeSet::new();
    let mut visited = 0usize;
    while let Some(item) = records.pop() {
        visited += 1;
        if visited > 50_000 {
            return Err("ValueError: detail metadata exceeds nesting budget".to_string());
        }
        if let Value::Object(obj) = &item {
            if obj.contains_key("openapi") && obj.contains_key("paths") {
                if let Some(default) = detail_default(&item) {
                    found.insert(default);
                }
            }
            records.extend(obj.values().cloned());
        } else if let Value::Array(arr) = &item {
            records.extend(arr.iter().cloned());
        }
    }
    Ok(found.into_iter().map(Value::String).collect())
}

fn detail_default(item: &Value) -> Option<String> {
    let servers = item.get("servers")?.as_array()?;
    let matches = servers.iter().any(|server| {
        server
            .get("url")
            .and_then(|v| v.as_str())
            .map(|u| u.trim_end_matches('/'))
            == Some("https://integrate.api.nvidia.com/v1")
    });
    if !matches {
        return None;
    }
    let request = item
        .get("paths")?
        .get("/chat/completions")?
        .get("post")?
        .get("requestBody")?
        .get("content")?
        .get("application/json")?
        .get("schema")?;
    let request = schema_ref(item, request);
    let model_schema = request.get("properties")?.get("model")?.clone();
    let model = schema_ref(item, &model_schema);
    let default = model.get("default")?.as_str()?;
    if is_model_id(default) {
        Some(default.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_or_unknown_pages_fail_not_succeed() {
        for html in [
            "",
            "<html>not flight</html>",
            "<script>self.__next_f.push([1,\"1:{}\\n\"])</script>",
        ] {
            assert!(
                parse_build_metadata(html.to_string()).is_err(),
                "html={html:?}"
            );
        }
    }

    #[test]
    fn model_id_validation() {
        assert!(is_model_id("z-ai/glm-5.2"));
        assert!(is_model_id("meta/llama-3.1-8b-instruct"));
        assert!(!is_model_id("a/b/c"));
        assert!(!is_model_id("/leading"));
        assert!(!is_model_id("no-slash"));
        assert!(!is_model_id("a b/c"));
    }

    #[test]
    fn flight_records_only_accepts_pair_of_int_and_string() {
        let html = r#"x self.__next_f.push([1,"0:{\"a\":1}\n"]) tail"#;
        // A record that decodes yields one object; an empty result still errors in parse.
        let records = flight_records(html).unwrap();
        assert_eq!(records.len(), 1);
    }
}
