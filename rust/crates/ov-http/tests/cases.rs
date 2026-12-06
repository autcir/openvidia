//! Replays `cases/*.jsonl` (expected values read from the Python, not recorded).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use ov_http::upstream_utils::{is_queue_timeout, is_resource_exhausted};
use serde_json::Value;

fn lines(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("cases").join(name);
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn upstream_utils_cases() {
    let cases = lines("upstream_utils.jsonl");
    assert!(cases.len() >= 20);
    for case in cases {
        let body = case["args"][0].as_str().map(str::as_bytes);
        let got = match case["fn"].as_str().unwrap() {
            "is_queue_timeout" => is_queue_timeout(body),
            "is_resource_exhausted" => is_resource_exhausted(body),
            other => panic!("unknown fn {other}"),
        };
        assert_eq!(Value::Bool(got), case["ok"], "{case}");
    }
}

#[tokio::test(start_paused = true)]
async fn upstream_router_cases() {
    use ov_http::breaker::{BreakerState, EndpointBreaker};
    let cases = lines("upstream_router.jsonl");
    assert!(cases.len() >= 4);
    for case in cases {
        let eps: Vec<String> = case["endpoints"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e.as_str().unwrap().to_string())
            .collect();
        let r = EndpointBreaker::new(&eps);
        for step in case["steps"].as_array().unwrap() {
            if let Some(u) = step["mark_failure"].as_str() {
                r.mark_failure(u);
            } else if let Some(u) = step["mark_success"].as_str() {
                r.mark_success(u);
            } else if let Some(s) = step["advance_s"].as_u64() {
                tokio::time::advance(std::time::Duration::from_secs(s)).await;
            } else if let Some(h) = step["healthy"].as_array() {
                // `healthy_endpoints()` = everything not open, in configured order.
                let want: Vec<&str> = h.iter().map(|v| v.as_str().unwrap()).collect();
                let got: Vec<String> = r
                    .snapshot()
                    .into_iter()
                    .filter(|s| s.state != BreakerState::Open)
                    .map(|s| s.url)
                    .collect();
                assert_eq!(got, want, "{case}");
            } else if step.get("as_dict").is_some() {
                assert_eq!(r.as_dict(), step["as_dict"], "{case}");
            }
        }
    }
}
