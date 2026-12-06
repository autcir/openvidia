//! Per (key, model) request ceiling. Port of the per-key adaptive ceiling of
//! `proxy_state.py` (`ADAPTIVE_*`), moved to a key x model scale (wave 3, point 4).
//!
//! A 429 for key A on model X lowers only (A, X). Whether NVIDIA's limit is really
//! per model is unproven (research section 6.4); until a live probe says so, the
//! starting value stays `MAX_RPM` and no capacity gain is promised.

use std::collections::HashMap;

pub const MAX_RPM: i64 = 28;
pub const ADAPTIVE_429_FACTOR: f64 = 0.5;
pub const ADAPTIVE_FLOOR_RPM: i64 = 14;
pub const ADAPTIVE_REHAB_STEP: i64 = 10;

#[derive(Debug, Default)]
pub struct CeilingLadder {
    /// 0 / missing means "inherit the global ceiling".
    max_rpm: HashMap<(String, String), i64>,
}

impl CeilingLadder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn ceiling(&self, key: &str, model: &str) -> i64 {
        match self.max_rpm.get(&(key.to_string(), model.to_string())) {
            Some(&v) if v > 0 => v.min(MAX_RPM),
            _ => MAX_RPM,
        }
    }

    pub fn on_429(&mut self, key: &str, model: &str) {
        let cur = self.ceiling(key, model);
        let next = ((cur as f64 * ADAPTIVE_429_FACTOR) as i64).max(ADAPTIVE_FLOOR_RPM);
        self.max_rpm
            .insert((key.to_string(), model.to_string()), next);
    }

    pub fn on_success(&mut self, key: &str, model: &str) {
        let id = (key.to_string(), model.to_string());
        let Some(cur) = self.max_rpm.get(&id).copied().filter(|v| *v > 0) else {
            return;
        };
        let next = (cur + ADAPTIVE_REHAB_STEP).min(MAX_RPM);
        if next >= MAX_RPM {
            self.max_rpm.remove(&id);
        } else {
            self.max_rpm.insert(id, next);
        }
    }

    pub fn can_send(&self, key: &str, model: &str, sent_in_window: i64) -> bool {
        sent_in_window < self.ceiling(key, model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_429_on_one_model_leaves_the_others_alone() {
        let mut l = CeilingLadder::new();
        l.on_429("A", "X");
        assert_eq!(l.ceiling("A", "X"), 14);
        assert_eq!(l.ceiling("A", "Y"), 28);
        assert_eq!(l.ceiling("B", "X"), 28);
        assert!(l.can_send("A", "Y", 20));
        assert!(!l.can_send("A", "X", 14));
    }

    #[test]
    fn ceiling_drops_to_floor_and_rises_by_ten_per_success() {
        let mut l = CeilingLadder::new();
        l.on_429("A", "X");
        l.on_429("A", "X");
        assert_eq!(l.ceiling("A", "X"), 14, "never below the floor");
        l.on_success("A", "X");
        assert_eq!(l.ceiling("A", "X"), 24);
        l.on_success("A", "X");
        assert_eq!(l.ceiling("A", "X"), 28);
        l.on_success("A", "X");
        assert_eq!(l.ceiling("A", "X"), 28);
    }
}
