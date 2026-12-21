// SPDX-License-Identifier: Apache-2.0
// Ported from Harness² (Google Research), https://github.com/google-research/harness2
// commit 6868817518876de8fd170c6a8354daca273b6191, Copyright Google LLC, Apache-2.0.
//! Blind selection over anonymised candidate artifacts and the reflection parser:
//! pick one existing final output, then distil a supported lesson from the record.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct Candidato {
    pub label: String,
    pub run_id: String,
    pub run_dir: String,
    pub ok: bool,
    pub delivered: bool,
    pub rendered: Option<String>,
    pub trajectory: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Pool {
    pub labels: Vec<String>,
    pub artifacts: BTreeMap<String, String>,
    pub dropped: Vec<String>,
    pub evidence: String,
}

#[derive(Clone, Debug)]
pub struct Selection {
    pub task_id: String,
    pub mode: String,
    pub k: usize,
    pub chosen_id: String,
    pub chosen_label: String,
    pub chosen_run_id: String,
    pub chosen_is_base: bool,
    pub why: String,
    pub id_map: BTreeMap<String, String>,
    pub dropped: Vec<String>,
    pub n_candidates: usize,
    pub ok: bool,
    pub fallback: bool,
    pub error: String,
    pub usd: f64,
    pub experience: Value,
    pub trivial: bool,
    pub evidence: String,
}

impl Selection {
    pub fn new(task_id: &str, mode: &str, k: usize) -> Self {
        Selection {
            task_id: task_id.to_string(),
            mode: mode.to_string(),
            k,
            chosen_id: String::new(),
            chosen_label: String::new(),
            chosen_run_id: String::new(),
            chosen_is_base: false,
            why: String::new(),
            id_map: BTreeMap::new(),
            dropped: Vec::new(),
            n_candidates: 0,
            ok: false,
            fallback: false,
            error: String::new(),
            usd: 0.0,
            experience: Value::Null,
            trivial: false,
            evidence: "deliverable".into(),
        }
    }

    pub fn to_value(&self) -> Value {
        json!({
            "task_id": self.task_id,
            "mode": self.mode,
            "k": self.k,
            "chosen_id": self.chosen_id,
            "chosen_label": self.chosen_label,
            "chosen_run_id": self.chosen_run_id,
            "chosen_is_base": self.chosen_is_base,
            "why": self.why,
            "id_map": self.id_map,
            "dropped": self.dropped,
            "n_candidates": self.n_candidates,
            "ok": self.ok,
            "fallback": self.fallback,
            "error": self.error,
            "usd": self.usd,
            "experience": self.experience,
            "trivial": self.trivial,
            "evidence": self.evidence
        })
    }
}

/// A..Z, AA..AZ, BA... -- always accepted by the choice parser.
pub fn anon_id(index: usize) -> String {
    let mut n = index + 1;
    let mut out = Vec::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        out.push((b'A' + rem as u8) as char);
        n = (n - 1) / 26;
    }
    out.iter().rev().collect()
}

/// anon id -> label, by canonical sort then a seeded shuffle: stable across reruns.
pub fn assign_ids(
    labels: &[String],
    task_id: &str,
    k: usize,
    mode: &str,
) -> BTreeMap<String, String> {
    let mut ordered: Vec<String> = labels.to_vec();
    ordered.sort();
    let mut hasher = Sha256::new();
    hasher.update(format!("{task_id}|{k}|{mode}").as_bytes());
    let digest = hasher.finalize();
    let mut seed = u64::from_le_bytes(digest[..8].try_into().unwrap_or([0; 8]));
    if seed == 0 {
        seed = 0x9e3779b97f4a7c15;
    }
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for i in (1..ordered.len()).rev() {
        let j = (next() % (i as u64 + 1)) as usize;
        ordered.swap(i, j);
    }
    ordered
        .into_iter()
        .enumerate()
        .map(|(i, label)| (anon_id(i), label))
        .collect()
}

pub fn is_base(label: &str) -> bool {
    label.starts_with("base")
}

/// The one home for selection-pool construction: exactly the k finals of `mode`.
pub fn selection_pool(mode: &str, k: usize, present: &[String]) -> Vec<String> {
    let labels: Vec<String> = if mode == "agg" {
        (1..=k).map(|i| format!("agg{i}")).collect()
    } else {
        (1..=k).map(|t| format!("c{t}")).collect()
    };
    labels
        .into_iter()
        .filter(|l| present.iter().any(|p| p == l))
        .collect()
}

/// Graded items first, in their original relative order; nothing is discarded.
pub fn order_graded_first<T>(items: Vec<T>, graded: impl Fn(&T) -> bool) -> Vec<T> {
    let mut with: Vec<T> = Vec::new();
    let mut without: Vec<T> = Vec::new();
    for item in items {
        if graded(&item) {
            with.push(item);
        } else {
            without.push(item);
        }
    }
    with.extend(without);
    with
}

/// Drop non-answers before anonymising, recording each drop and its cause.
pub fn render_pool(candidates: &[Candidato], state_deliverable: bool) -> Pool {
    let mut pool = Pool::default();
    let mut chosen: Vec<Candidato> = Vec::new();
    for c in candidates {
        if !(c.ok && c.delivered) {
            pool.dropped.push(c.label.clone());
            continue;
        }
        let rendered = c.rendered.clone().unwrap_or_default();
        if rendered.trim().is_empty() {
            pool.dropped.push(c.label.clone());
            continue;
        }
        pool.artifacts.insert(c.label.clone(), rendered);
        chosen.push(c.clone());
    }
    if chosen.is_empty() && !candidates.is_empty() && state_deliverable {
        for c in candidates {
            if !c.ok {
                pool.dropped.push(c.label.clone());
                continue;
            }
            let body = c.trajectory.clone().unwrap_or_default();
            if body.trim().is_empty() || body.starts_with("(no trajectory") {
                pool.dropped.push(c.label.clone());
                continue;
            }
            pool.artifacts.insert(
                c.label.clone(),
                format!(
                    "(this task produced no file deliverable; the candidate is shown as its own session transcript)\n\n{body}"
                ),
            );
            chosen.push(c.clone());
        }
        if !chosen.is_empty() {
            pool.evidence = "trajectory".into();
            let active: Vec<String> = chosen.iter().map(|c| c.label.clone()).collect();
            pool.dropped.retain(|d| !active.contains(d));
        }
    }
    pool.labels = chosen.into_iter().map(|c| c.label).collect();
    if pool.evidence.is_empty() {
        pool.evidence = "deliverable".into();
    }
    pool
}

/// Parse the fenced ```choice block of a selector reply.
pub fn parse_choice(text: &str) -> Option<String> {
    let start = text.find("```choice")?;
    let rest = &text[start + "```choice".len()..];
    let end = rest.find("```")?;
    let inner = rest[..end].trim();
    if !inner.is_empty()
        && inner
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        Some(inner.to_string())
    } else {
        None
    }
}

/// Extract the first closed `<tag>...</tag>` block.
pub fn parse_tag(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let rest = &text[start..];
    let end = rest.find(&close)?;
    Some(rest[..end].trim().to_string())
}

/// Parse `<experience>` key: value lines; valid only with cue, lesson and evidence.
pub fn parse_experience_block(body: &str) -> Value {
    let mut out = Map::new();
    for line in body.lines() {
        if let Some((key, val)) = line.split_once(':') {
            let key = key.trim().to_ascii_lowercase();
            let val = val.trim().to_string();
            if ["cue", "lesson", "evidence", "confidence"].contains(&key.as_str())
                && !val.is_empty()
            {
                out.insert(key, Value::String(val));
            }
        }
    }
    let valid = ["cue", "lesson", "evidence"].iter().all(|k| {
        out.get(*k)
            .and_then(Value::as_str)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    });
    if valid {
        Value::Object(out)
    } else {
        Value::Null
    }
}

/// Extract the experience record from a reflection reply (or Null for NO_ENTRY).
pub fn parse_reflection(text: &str) -> Value {
    let edits = parse_tag(text, "edits");
    let Some(body) = parse_tag(text, "experience") else {
        return Value::Null;
    };
    let mut exp = parse_experience_block(&body);
    if let (Some(e), Some(obj)) = (edits, exp.as_object_mut())
        && !e.trim().is_empty()
    {
        obj.insert("edits".into(), Value::String(e.trim().to_string()));
    }
    exp
}

fn fallback(sel: &mut Selection, pool: &[Candidato], pool_kind: &str) -> bool {
    let mut base: Vec<&Candidato> = pool.iter().filter(|c| is_base(&c.label)).collect();
    base.sort_by(|a, b| a.label.cmp(&b.label));
    let label = if let Some(b) = base.first() {
        b.label.clone()
    } else if pool_kind == "finals" {
        let mut sorted: Vec<String> = pool.iter().map(|c| c.label.clone()).collect();
        sorted.sort();
        sorted.into_iter().next().unwrap_or_default()
    } else {
        sel.error = format!(
            "{}; no delivered base artifact was available for a neutral fallback",
            if sel.error.len() > 350 {
                &sel.error[..350]
            } else {
                &sel.error
            }
        );
        return false;
    };
    sel.chosen_label = label.clone();
    sel.chosen_id = sel
        .id_map
        .iter()
        .find(|(_, l)| **l == label)
        .map(|(a, _)| a.clone())
        .unwrap_or_default();
    sel.fallback = true;
    if sel.error.chars().count() > 400 {
        sel.error = sel.error.chars().take(400).collect();
    }
    true
}

/// Decide one selection from an optional selector reply. Failures fall back to a delivered
/// base (or first final when `pool_kind == "finals"`), never panic.
pub fn seleziona(
    task_id: &str,
    k: usize,
    mode: &str,
    candidates: &[Candidato],
    state_deliverable: bool,
    pool_kind: &str,
    reply: Option<&str>,
) -> Selection {
    let mut sel = Selection::new(task_id, mode, k);
    let pool = render_pool(candidates, state_deliverable);
    sel.dropped = pool.dropped.clone();
    sel.evidence = pool.evidence.clone();
    sel.n_candidates = pool.labels.len();
    if pool.labels.is_empty() {
        sel.error = "no candidate produced an artifact".into();
        return sel;
    }
    sel.id_map = assign_ids(&pool.labels, task_id, k, mode);
    let labels_by_name: BTreeMap<String, String> = sel.id_map.clone();
    match reply {
        Some(text) => match parse_choice(text) {
            None => {
                sel.error = "no ```choice block in the reply".into();
                let _ = fallback(&mut sel, candidates, pool_kind);
            }
            Some(anon) => {
                if let Some(label) = labels_by_name.get(&anon) {
                    sel.chosen_id = anon;
                    sel.chosen_label = label.clone();
                    sel.why = parse_tag(text, "why")
                        .map(|w| w.chars().take(2000).collect())
                        .unwrap_or_default();
                    sel.ok = true;
                } else {
                    sel.error = format!(
                        "chose {anon:?}, which is not one of: {}",
                        labels_by_name
                            .keys()
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    let _ = fallback(&mut sel, candidates, pool_kind);
                }
            }
        },
        None => {
            sel.error = "selector unavailable".into();
            let _ = fallback(&mut sel, candidates, pool_kind);
        }
    }
    if let Some(chosen) = candidates.iter().find(|c| c.label == sel.chosen_label) {
        sel.chosen_run_id = chosen.run_id.clone();
    }
    sel.chosen_is_base = is_base(&sel.chosen_label);
    sel
}

/// Deliver the single k=1 final without a selector session.
pub fn trivial_selection(
    task_id: &str,
    k: usize,
    mode: &str,
    candidates: &[Candidato],
    state_deliverable: bool,
) -> Result<Selection, String> {
    if candidates.len() > 1 {
        return Err(format!(
            "trivial_selection expects at most one candidate, got {}",
            candidates.len()
        ));
    }
    let mut sel = Selection::new(task_id, mode, k);
    sel.trivial = true;
    let pool = render_pool(candidates, state_deliverable);
    sel.dropped = pool.dropped.clone();
    sel.evidence = pool.evidence.clone();
    sel.n_candidates = pool.labels.len();
    if pool.labels.is_empty() {
        sel.error =
            "no candidate produced an artifact (finals-only pool has no base fallback)".into();
        return Ok(sel);
    }
    let label = pool.labels[0].clone();
    sel.ok = true;
    sel.chosen_id = "A".into();
    sel.chosen_label = label.clone();
    sel.id_map.insert("A".into(), label.clone());
    if let Some(c) = candidates.iter().find(|c| c.label == label) {
        sel.chosen_run_id = c.run_id.clone();
    }
    sel.chosen_is_base = is_base(&label);
    sel.why = "trivial pool: single final at k=1; delivered without a selector session".into();
    Ok(sel)
}

/// Write selection.json carrying a disk failure on the record rather than raising.
pub fn salva_selezione(
    sel: &mut Selection,
    root: &Path,
    chosen_run_dir: &str,
) -> Result<(), String> {
    if let Some(parent) = root.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    let mut rec = sel.to_value();
    if let Some(obj) = rec.as_object_mut() {
        obj.insert(
            "chosen_run_dir".into(),
            Value::String(chosen_run_dir.to_string()),
        );
    }
    let text = serde_json::to_string_pretty(&rec).map_err(|e| e.to_string())?;
    std::fs::write(root.join("selection.json"), format!("{text}\n")).map_err(|e| {
        sel.ok = false;
        sel.error = format!("{} | could not persist selection: {e}", sel.error)
            .chars()
            .take(400)
            .collect();
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(label: &str, ok: bool, delivered: bool, text: Option<&str>) -> Candidato {
        Candidato {
            label: label.into(),
            run_id: format!("run-{label}"),
            run_dir: format!("/runs/{label}"),
            ok,
            delivered,
            rendered: text.map(str::to_string),
            trajectory: None,
        }
    }

    #[test]
    fn anon_ids_sequence() {
        assert_eq!(anon_id(0), "A");
        assert_eq!(anon_id(25), "Z");
        assert_eq!(anon_id(26), "AA");
        assert_eq!(anon_id(27), "AB");
        assert_eq!(anon_id(51), "AZ");
        assert_eq!(anon_id(52), "BA");
    }

    #[test]
    fn assign_ids_is_stable_and_covers_every_label() {
        let labels = vec![
            "c1".to_string(),
            "agg2".to_string(),
            "agg1".to_string(),
            "base-1".to_string(),
        ];
        let a = assign_ids(&labels, "task-1", 1, "agg");
        let b = assign_ids(&labels, "task-1", 1, "agg");
        assert_eq!(a, b);
        let mut values: Vec<&String> = a.values().collect();
        values.sort();
        let mut expected = labels.clone();
        expected.sort();
        assert_eq!(values, expected.iter().collect::<Vec<_>>());
        assert_eq!(a.keys().next().map(String::as_str), Some("A"));
        let c = assign_ids(&labels, "task-2", 1, "agg");
        assert_ne!(a, c);
    }

    #[test]
    fn selection_pool_is_exactly_the_finals() {
        let present: Vec<String> = ["base-1", "inv1", "dom1", "agg1", "agg2"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(selection_pool("agg", 2, &present), vec!["agg1", "agg2"]);
        assert_eq!(selection_pool("seq", 2, &present), Vec::<String>::new());
        assert_eq!(
            order_graded_first(vec![3, 1, 2], |x| *x == 2),
            vec![2, 3, 1]
        );
    }

    #[test]
    fn pool_drops_non_answers_and_falls_back_to_base() {
        let cands = vec![
            cand("base-1", true, true, Some("Total: 10")),
            cand("agg1", true, false, None),
            cand("agg2", true, true, Some("   ")),
        ];
        let pool = render_pool(&cands, false);
        assert_eq!(pool.labels, vec!["base-1"]);
        assert_eq!(pool.dropped, vec!["agg1", "agg2"]);
        let sel = seleziona(
            "t",
            1,
            "agg",
            &cands,
            false,
            "mixed",
            Some("```choice\nagg2\n```"),
        );
        assert!(!sel.ok);
        assert!(sel.fallback);
        assert_eq!(sel.chosen_label, "base-1");
        assert_eq!(sel.id_map[&sel.chosen_id], "base-1");
    }

    #[test]
    fn choice_parsing_and_valid_selection() {
        let cands = vec![
            cand("base-1", true, true, Some("Total: 100")),
            cand("agg1", true, true, Some("Total: 80.15")),
        ];
        let sel = seleziona(
            "ledger-1",
            1,
            "agg",
            &cands,
            false,
            "finals",
            Some("<why>Matches the source ledger.</why>\n```choice\nA\n```"),
        );
        assert!(sel.ok);
        assert!(!sel.fallback);
        assert_eq!(sel.chosen_id, "A");
        assert_eq!(sel.id_map["A"], "agg1");
        assert_eq!(sel.chosen_label, "agg1");
        assert_eq!(sel.why, "Matches the source ledger.");
        assert_eq!(sel.chosen_run_id, "run-agg1");
        assert!(!sel.chosen_is_base);
        assert!(parse_choice("no block").is_none());
        assert!(parse_choice("```choice\nbad id!\n```").is_none());
    }

    #[test]
    fn invalid_choice_falls_back_first_final_in_finals_pool() {
        let cands = vec![
            cand("agg2", true, true, Some("b")),
            cand("agg1", true, true, Some("a")),
        ];
        let sel = seleziona(
            "t",
            2,
            "agg",
            &cands,
            false,
            "finals",
            Some("```choice\nZZ\n```"),
        );
        assert!(sel.fallback);
        assert_eq!(sel.chosen_label, "agg1");
        assert!(sel.error.contains("ZZ"));
    }

    #[test]
    fn trajectory_evidence_when_no_deliverable() {
        let mut c = cand("agg1", true, false, None);
        c.trajectory = Some("[ACTION] did it".into());
        let pool = render_pool(&[c], true);
        assert_eq!(pool.labels, vec!["agg1"]);
        assert_eq!(pool.evidence, "trajectory");
        assert!(pool.artifacts["agg1"].contains("session transcript"));
    }

    #[test]
    fn trivial_selection_single_final() {
        let cands = vec![cand("agg1", true, true, Some("ok"))];
        let sel = trivial_selection("t", 1, "agg", &cands, false).unwrap();
        assert!(sel.ok);
        assert!(sel.trivial);
        assert_eq!(sel.chosen_label, "agg1");
        assert_eq!(sel.id_map["A"], "agg1");
        assert!(
            trivial_selection(
                "t",
                1,
                "agg",
                &[cands[0].clone(), cand("agg2", true, true, Some("x"))],
                false
            )
            .is_err()
        );
    }

    #[test]
    fn reflection_parsing_extracts_edits_and_experience() {
        let reply = "<edits>\ncomponent: scripts/summarize.py\nverdict: helped\n</edits>\n\n<experience>\ncue: When a ledger includes credits\nlesson: Include both signs in scripts/summarize.py.\nevidence: The row changed the total.\nconfidence: high\n</experience>";
        let exp = parse_reflection(reply);
        assert_eq!(exp["cue"], json!("When a ledger includes credits"));
        assert_eq!(
            exp["lesson"],
            json!("Include both signs in scripts/summarize.py.")
        );
        assert_eq!(exp["confidence"], json!("high"));
        assert!(exp["edits"].as_str().unwrap().contains("verdict: helped"));
        assert_eq!(
            parse_reflection("<experience>cue: only</experience>"),
            Value::Null
        );
        assert_eq!(parse_reflection("NO_ENTRY"), Value::Null);
    }

    #[test]
    fn persist_selection_record() {
        let dir = tempfile::tempdir().unwrap();
        let cands = vec![cand("agg1", true, true, Some("ok"))];
        let mut sel = seleziona(
            "t",
            1,
            "agg",
            &cands,
            false,
            "finals",
            Some("```choice\nA\n```"),
        );
        let root = dir.path().join("selection/agg1");
        salva_selezione(&mut sel, &root, "/runs/agg1").unwrap();
        let text = std::fs::read_to_string(root.join("selection.json")).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["chosen_label"], json!("agg1"));
        assert_eq!(v["chosen_run_dir"], json!("/runs/agg1"));
        assert_eq!(v["id_map"]["A"], json!("agg1"));
    }
}
