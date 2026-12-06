//! Pure part of `openvidia/compaction.py`: token estimates, tool-call pairing,
//! trimming and budget arithmetic. No network: summarisation is separate.
//!
//! Messages are `serde_json::Value` objects, as on the wire. Sizes use the same
//! rule as Python: characters of `json.dumps(..., ensure_ascii=False)` divided by 4.

use serde_json::Value;

pub const LEARNED_SAFETY: f64 = 0.8;
const OMITTED_NOTICE: &str = "[previous messages omitted to fit context]";

/// Number of characters `json.dumps(v, ensure_ascii=False)` would produce
/// (separators `", "` and `": "`, Python string escapes).
pub fn py_dumps_len(v: &Value) -> usize {
    match v {
        Value::Null => 4,
        Value::Bool(true) => 4,
        Value::Bool(false) => 5,
        Value::Number(n) => n.to_string().chars().count(),
        Value::String(s) => str_len(s),
        Value::Array(a) => {
            2 + a.iter().map(py_dumps_len).sum::<usize>() + 2 * a.len().saturating_sub(1)
        }
        Value::Object(o) => {
            2 + o
                .iter()
                .map(|(k, v)| str_len(k) + 2 + py_dumps_len(v))
                .sum::<usize>()
                + 2 * o.len().saturating_sub(1)
        }
    }
}

fn str_len(s: &str) -> usize {
    2 + s
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
            c if (c as u32) < 0x20 => 6,
            _ => 1,
        })
        .sum::<usize>()
}

/// Rough token estimate: ~4 chars per token of the serialized list.
pub fn estimate_tokens(messages: &[Value]) -> usize {
    let n = messages.len();
    let inner: usize = messages.iter().map(py_dumps_len).sum();
    (2 + inner + 2 * n.saturating_sub(1)) / 4
}

pub fn msg_tokens(m: &Value) -> usize {
    estimate_tokens(std::slice::from_ref(m))
}

fn role(m: &Value) -> Option<&str> {
    m.get("role").and_then(Value::as_str)
}

fn tokens_sum(ms: &[Value]) -> usize {
    ms.iter().map(msg_tokens).sum()
}

/// Leading system messages, then the rest.
pub fn split(messages: &[Value]) -> (&[Value], &[Value]) {
    let i = messages
        .iter()
        .take_while(|m| role(m) == Some("system"))
        .count();
    messages.split_at(i)
}

/// Drop leading tool results whose assistant message is not in `msgs`.
pub fn orphan_free(msgs: &[Value]) -> &[Value] {
    let i = msgs.iter().take_while(|m| role(m) == Some("tool")).count();
    &msgs[i..]
}

/// Move a boundary forward until `rest[idx..]` has no orphan tool result.
pub fn safe_cut(rest: &[Value], idx: usize) -> usize {
    let n = rest.len();
    let mut i = idx.min(n);
    while i < n && role(&rest[i]) == Some("tool") {
        i += 1;
    }
    i
}

fn notice() -> Value {
    serde_json::json!({"role": "system", "content": OMITTED_NOTICE})
}

/// Deterministic fallback: system + first message + as many recent as fit.
/// The result never exceeds `budget` tokens (unless only the notice fits).
pub fn trim(
    system_block: &[Value],
    rest: &[Value],
    budget: usize,
    keep_recent: usize,
) -> Vec<Value> {
    let notice = notice();
    let notice_t = msg_tokens(&notice);
    let sys_t = tokens_sum(system_block);
    let mut head: &[Value] = &rest[..rest.len().min(1)];
    let mut base = sys_t + notice_t + tokens_sum(head);
    if base > budget {
        head = &[];
        base = sys_t + notice_t;
    }
    if base > budget {
        return vec![notice];
    }
    let mut tail_rev: Vec<&Value> = Vec::new();
    let mut total = base;
    for m in rest.iter().skip(1).rev() {
        let t = msg_tokens(m);
        if total + t > budget && tail_rev.len() >= keep_recent {
            break;
        }
        tail_rev.push(m);
        total += t;
    }
    let tail_all: Vec<Value> = tail_rev.into_iter().rev().cloned().collect();
    let mut tail: Vec<Value> = orphan_free(&tail_all).to_vec();
    let build = |tail: &[Value]| -> Vec<Value> {
        let mut r = system_block.to_vec();
        r.extend_from_slice(head);
        r.push(notice.clone());
        r.extend_from_slice(tail);
        r
    };
    let mut result = build(&tail);
    while !tail.is_empty() && estimate_tokens(&result) > budget {
        tail = orphan_free(&tail[1..]).to_vec();
        result = build(&tail);
    }
    result
}

pub fn summary_block(summary: &str) -> Value {
    serde_json::json!({"role": "system", "content": format!("Previous conversation summary:\n{summary}")})
}

/// How many trailing messages to keep verbatim (at least one stays on the summary side).
pub fn split_point(system_block: &[Value], rest: &[Value], target: usize, reserve: usize) -> usize {
    let avail = target
        .saturating_sub(tokens_sum(system_block))
        .saturating_sub(reserve);
    let (mut n, mut total) = (0usize, 0usize);
    for m in rest.iter().rev() {
        let t = msg_tokens(m);
        if n >= 1 && total + t > avail {
            break;
        }
        total += t;
        n += 1;
    }
    n.min(rest.len().saturating_sub(1)).max(1)
}

/// system + summary + verbatim remainder + recent tail, under `budget`.
pub fn assemble(
    system_block: &[Value],
    summary: &str,
    remainder: &[Value],
    tail: &[Value],
    budget: usize,
) -> Vec<Value> {
    let block = summary_block(summary);
    let mut tail: Vec<Value> = orphan_free(tail).to_vec();
    let fixed = tokens_sum(system_block) + msg_tokens(&block) + tokens_sum(&tail);
    let mut rem: Vec<Value> = remainder.to_vec();
    let mut total = fixed + tokens_sum(&rem);
    while !rem.is_empty() && total > budget {
        total = total.saturating_sub(msg_tokens(&rem.remove(0)));
        while !rem.is_empty() && role(&rem[0]) == Some("tool") {
            total = total.saturating_sub(msg_tokens(&rem.remove(0)));
        }
    }
    let rem: Vec<Value> = orphan_free(&rem).to_vec();
    let build = |tail: &[Value]| -> Vec<Value> {
        let mut r = system_block.to_vec();
        r.push(block.clone());
        r.extend_from_slice(&rem);
        r.extend_from_slice(tail);
        r
    };
    let mut result = build(&tail);
    while tail.len() > 1 && estimate_tokens(&result) > budget {
        tail = orphan_free(&tail[1..]).to_vec();
        result = build(&tail);
    }
    result
}

/// `note_context_limit`'s parser: the window an upstream rejection states,
/// from `maximum context length is <N>`.
pub fn parse_context_limit(body: &str) -> Option<u64> {
    const NEEDLE: &str = "maximum context length is ";
    let mut from = 0;
    while let Some(pos) = body[from..].find(NEEDLE) {
        let start = from + pos + NEEDLE.len();
        let digits: String = body[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if !digits.is_empty() {
            return digits.parse().ok();
        }
        from = start;
    }
    None
}

/// User override, then learned window (80 %), then the conservative default.
pub fn resolve_budget(override_tokens: Option<i64>, learned: Option<i64>, default: i64) -> i64 {
    if let Some(o) = override_tokens.filter(|o| *o != 0) {
        return o;
    }
    if let Some(l) = learned.filter(|l| *l != 0) {
        return (l as f64 * LEARNED_SAFETY) as i64;
    }
    default
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(role: &str, text: &str) -> Value {
        json!({"role": role, "content": text})
    }

    #[test]
    fn dumps_length_matches_python() {
        // json.dumps([{"role": "user", "content": "hi"}], ensure_ascii=False)
        let v = json!([{"role": "user", "content": "hi"}]);
        assert_eq!(py_dumps_len(&v), 35);
        assert_eq!(py_dumps_len(&json!("a\"b\né")), 9);
        assert_eq!(py_dumps_len(&json!("\u{1}")), 8);
        assert_eq!(py_dumps_len(&json!([])), 2);
        assert_eq!(py_dumps_len(&json!({})), 2);
        assert_eq!(py_dumps_len(&json!({"a": null, "b": [1, 2]})), 24);
    }

    #[test]
    fn estimate_is_a_quarter_of_the_serialization() {
        let msgs = vec![m("user", "hi")];
        assert_eq!(estimate_tokens(&msgs), 35 / 4);
        assert_eq!(estimate_tokens(&[]), 0);
    }

    #[test]
    fn summed_message_estimates_never_undercount() {
        let msgs: Vec<Value> = (0..30).map(|i| m("user", &"x".repeat(i * 7))).collect();
        assert!(tokens_sum(&msgs) + 30 >= estimate_tokens(&msgs));
    }

    #[test]
    fn orphan_tool_results_are_dropped_from_the_front_only() {
        let msgs = vec![
            m("tool", "r"),
            m("tool", "r2"),
            m("user", "q"),
            m("tool", "kept"),
        ];
        assert_eq!(orphan_free(&msgs).len(), 2);
        assert_eq!(safe_cut(&msgs, 0), 2);
        assert_eq!(safe_cut(&msgs, 2), 2);
        assert_eq!(safe_cut(&msgs, 3), 4);
        assert_eq!(safe_cut(&msgs, 99), 4);
    }

    #[test]
    fn trim_respects_the_budget_and_keeps_a_real_suffix() {
        let sys = vec![m("system", "rules")];
        let mut rest = vec![m("user", "first")];
        for i in 0..40 {
            rest.push(m(
                if i % 2 == 0 { "assistant" } else { "user" },
                &"w".repeat(200),
            ));
        }
        let out = trim(&sys, &rest, 400, 2);
        assert!(estimate_tokens(&out) <= 400);
        assert_eq!(out[0], sys[0]);
        assert_eq!(out[1], rest[0]);
        assert_eq!(out[2]["content"], OMITTED_NOTICE);
        assert!(out.len() >= 5);
    }

    #[test]
    fn trim_returns_only_the_notice_when_system_overflows() {
        let sys = vec![m("system", &"s".repeat(4000))];
        let out = trim(&sys, &[m("user", "q")], 50, 1);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn trim_never_starts_the_tail_with_a_tool_result() {
        let sys: Vec<Value> = vec![];
        let rest = vec![
            m("user", "q"),
            m("assistant", "calls"),
            m("tool", &"r".repeat(300)),
            m("user", "next"),
        ];
        let out = trim(&sys, &rest, 130, 1);
        let after_notice = out
            .iter()
            .skip_while(|x| x["content"] != OMITTED_NOTICE)
            .nth(1);
        assert_ne!(after_notice.and_then(role), Some("tool"));
    }

    #[test]
    fn split_point_keeps_one_on_each_side() {
        let rest: Vec<Value> = (0..10).map(|_| m("user", &"x".repeat(100))).collect();
        assert_eq!(split_point(&[], &rest, 10_000, 0), 9);
        assert_eq!(split_point(&[], &rest, 10, 0), 1);
        assert_eq!(split_point(&[], &rest[..1], 10, 0), 1);
    }

    #[test]
    fn assemble_drops_oldest_remainder_with_its_tool_results() {
        let remainder = vec![
            m("assistant", &"a".repeat(400)),
            m("tool", &"t".repeat(400)),
            m("user", "keep"),
        ];
        let tail = vec![m("user", "recent")];
        let out = assemble(&[], "sum", &remainder, &tail, 120);
        assert!(out.iter().all(|x| role(x) != Some("tool")));
        assert_eq!(out.last(), tail.last());
        assert_eq!(out[0]["content"], "Previous conversation summary:\nsum");
    }

    #[test]
    fn context_limit_is_read_from_the_rejection() {
        assert_eq!(
            parse_context_limit("This model's maximum context length is 131072 tokens"),
            Some(131072)
        );
        assert_eq!(
            parse_context_limit("maximum context length is x, maximum context length is 8192"),
            Some(8192)
        );
        assert_eq!(parse_context_limit("nothing"), None);
    }

    #[test]
    fn budget_order_is_override_learned_default() {
        assert_eq!(resolve_budget(Some(5000), Some(100_000), 20_000), 5000);
        assert_eq!(resolve_budget(None, Some(100_000), 20_000), 80_000);
        assert_eq!(resolve_budget(Some(0), None, 20_000), 20_000);
    }
}
