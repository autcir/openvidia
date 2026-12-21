// SPDX-License-Identifier: Apache-2.0
// Ported from Harness² (Google Research), https://github.com/google-research/harness2
// commit 6868817518876de8fd170c6a8354daca273b6191, Copyright Google LLC, Apache-2.0.
//! Budget accounting: R = 4k rollouts and P = 3k improvement stages.
//! Base executions count toward each mode; duplicates are checked before counts.

use std::collections::BTreeSet;

use serde_json::{Value, json};

pub fn expected_rollouts(k: usize) -> usize {
    4 * k
}

pub fn expected_sessions(k: usize) -> usize {
    3 * k
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: String,
    pub label: String,
    pub usd: f64,
    pub cached: bool,
    pub attempts: usize,
}

#[derive(Clone, Debug)]
pub struct Ledger {
    pub mode: String,
    pub task_id: String,
    pub k: usize,
    pub entries: Vec<Entry>,
}

impl Ledger {
    pub fn new(mode: &str, task_id: &str, k: usize) -> Self {
        Ledger {
            mode: mode.to_string(),
            task_id: task_id.to_string(),
            k,
            entries: Vec::new(),
        }
    }

    pub fn rollout(&mut self, label: &str, usd: f64, cached: bool) {
        self.entries.push(Entry {
            kind: "rollout".into(),
            label: label.to_string(),
            usd,
            cached,
            attempts: 1,
        });
    }

    pub fn session(&mut self, label: &str, usd: f64, cached: bool, attempts: usize) {
        self.entries.push(Entry {
            kind: "session".into(),
            label: label.to_string(),
            usd,
            cached,
            attempts,
        });
    }

    pub fn r(&self) -> usize {
        self.entries.iter().filter(|e| e.kind == "rollout").count()
    }

    pub fn p(&self) -> usize {
        self.entries.iter().filter(|e| e.kind == "session").count()
    }

    pub fn usd(&self) -> f64 {
        ((self.entries.iter().map(|e| e.usd).sum::<f64>()) * 1_000_000.0).round() / 1_000_000.0
    }

    pub fn rollout_usd(&self) -> f64 {
        ((self
            .entries
            .iter()
            .filter(|e| e.kind == "rollout")
            .map(|e| e.usd)
            .sum::<f64>())
            * 1_000_000.0)
            .round()
            / 1_000_000.0
    }

    pub fn session_usd(&self) -> f64 {
        ((self
            .entries
            .iter()
            .filter(|e| e.kind == "session")
            .map(|e| e.usd)
            .sum::<f64>())
            * 1_000_000.0)
            .round()
            / 1_000_000.0
    }

    pub fn labels(&self, kind: &str) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| e.label.clone())
            .collect()
    }

    /// Ok when recorded entries show exactly R=4k and P=3k with no duplicate label.
    pub fn assert_identity(&self) -> Result<(), String> {
        let want_r = expected_rollouts(self.k);
        let want_p = expected_sessions(self.k);
        let rl = self.labels("rollout");
        let sl = self.labels("session");
        let mut dupes: BTreeSet<String> = BTreeSet::new();
        for list in [&rl, &sl] {
            let mut visti = BTreeSet::new();
            for label in list.iter() {
                if !visti.insert(label.clone()) {
                    dupes.insert(label.clone());
                }
            }
        }
        if dupes.is_empty() && rl.len() == want_r && sl.len() == want_p {
            return Ok(());
        }
        let mut detail = vec![
            format!(
                "{}-{} {}: R={} (want {want_r}), P={} (want {want_p})",
                self.mode,
                self.k,
                self.task_id,
                self.r(),
                self.p()
            ),
            format!(
                "  rollouts: {}",
                if rl.is_empty() {
                    "(none)".into()
                } else {
                    rl.join(", ")
                }
            ),
            format!(
                "  sessions: {}",
                if sl.is_empty() {
                    "(none)".into()
                } else {
                    sl.join(", ")
                }
            ),
        ];
        if !dupes.is_empty() {
            detail.push(format!(
                "  DUPLICATE labels: {:?} -- a repeated label means two stages wrote the same run id and one silently overwrote the other",
                dupes
            ));
        }
        Err(detail.join("\n"))
    }

    pub fn to_value(&self) -> Value {
        let session_attempts: usize = self
            .entries
            .iter()
            .filter(|e| e.kind == "session")
            .map(|e| e.attempts)
            .sum();
        json!({
            "mode": self.mode,
            "task_id": self.task_id,
            "k": self.k,
            "R": self.r(),
            "expected_R": expected_rollouts(self.k),
            "P": self.p(),
            "session_attempts": session_attempts,
            "expected_P": expected_sessions(self.k),
            "usd": self.usd(),
            "rollout_usd": self.rollout_usd(),
            "session_usd": self.session_usd(),
            "rollouts": self.labels("rollout"),
            "sessions": self.labels("session")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(k: usize) -> Ledger {
        let mut l = Ledger::new("agg", "task-1", k);
        for i in 1..=k {
            l.rollout(&format!("base-{i}"), 0.0, false);
        }
        for i in 1..=k {
            for d in ["inv", "dom"] {
                l.session(&format!("{d}{i}"), 0.0, false, 1);
            }
        }
        for i in 1..=k {
            l.rollout(&format!("inv{i}"), 0.0, false);
            l.rollout(&format!("dom{i}"), 0.0, false);
        }
        for i in 1..=k {
            l.session(&format!("agg{i}"), 0.0, false, 1);
        }
        for i in 1..=k {
            l.rollout(&format!("agg{i}"), 0.0, false);
        }
        l
    }

    #[test]
    fn budget_identity_holds_for_any_k() {
        for k in 1..=4 {
            let l = fill(k);
            assert_eq!(l.r(), 4 * k);
            assert_eq!(l.p(), 3 * k);
            assert_eq!(l.assert_identity(), Ok(()));
            let v = l.to_value();
            assert_eq!(v["R"], expected_rollouts(k));
            assert_eq!(v["P"], expected_sessions(k));
            assert_eq!(v["expected_R"], v["R"]);
            assert_eq!(v["expected_P"], v["P"]);
        }
    }

    #[test]
    fn duplicate_label_is_reported_before_counts() {
        let mut l = fill(1);
        l.rollout("base-1", 0.0, false);
        let err = l.assert_identity().unwrap_err();
        assert!(err.contains("DUPLICATE labels"), "{err}");
        assert!(err.contains("base-1"));
    }

    #[test]
    fn missing_entries_fail_with_detail() {
        let mut l = Ledger::new("seq", "task-2", 2);
        l.rollout("base-1", 1.5, false);
        let err = l.assert_identity().unwrap_err();
        assert!(err.contains("R=1 (want 8), P=0 (want 6)"), "{err}");
        assert_eq!(l.rollout_usd(), 1.5);
    }
}
