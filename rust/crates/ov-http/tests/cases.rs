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
