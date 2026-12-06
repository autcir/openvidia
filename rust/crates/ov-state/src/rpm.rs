//! `RpmTracker`: the sliding-window requests-per-minute counter for a single key.

use std::collections::VecDeque;

use crate::{RPM_WINDOW, real_now};

/// Sliding-window RPM counter, matching `proxy_state.RpmTracker`.
#[derive(Clone, Debug)]
pub struct RpmTracker {
    pub timestamps: VecDeque<f64>,
    pub window: f64,
    /// 0 = inherit the global `MAX_RPM` (legacy default).
    pub max_rpm: f64,
    /// 0 = no upstream hint received; learned from `Retry-After` on 429.
    pub observed_ceiling: f64,
}

impl Default for RpmTracker {
    fn default() -> Self {
        Self::new(RPM_WINDOW, 0.0)
    }
}

impl RpmTracker {
    pub fn new(window: f64, max_rpm: f64) -> Self {
        Self {
            timestamps: VecDeque::new(),
            window,
            max_rpm,
            observed_ceiling: 0.0,
        }
    }

    /// Port of `learn_from_retry_after`.
    pub fn learn_from_retry_after(&mut self, retry_after_s: f64) {
        let divisor = if retry_after_s > 1.0 {
            retry_after_s
        } else {
            1.0
        };
        let implied = ((60.0 / divisor) as i64).max(1) as f64;
        if self.observed_ceiling == 0.0 || implied < self.observed_ceiling {
            self.observed_ceiling = implied;
        }
    }

    /// Port of `record` at an explicit time.
    pub fn record_at(&mut self, now: f64) {
        self.timestamps.push_back(now);
        self.prune(now);
    }

    /// Port of `record`, using the wall clock.
    pub fn record(&mut self) {
        self.record_at(real_now());
    }

    /// Port of `count` at an explicit time.
    pub fn count_at(&mut self, now: f64) -> i64 {
        self.prune(now);
        self.timestamps.len() as i64
    }

    /// Port of `count`, using the wall clock.
    pub fn count(&mut self) -> i64 {
        self.count_at(real_now())
    }

    /// Port of `can_send` at an explicit time.
    pub fn can_send_at(&mut self, max_rpm: f64, now: f64) -> bool {
        let mut ceiling = if self.max_rpm != 0.0 && self.max_rpm < max_rpm {
            self.max_rpm
        } else {
            max_rpm
        };
        if self.observed_ceiling != 0.0 {
            ceiling = ceiling.min(self.observed_ceiling);
        }
        (self.count_at(now) as f64) < ceiling
    }

    /// Port of `can_send`, using the wall clock.
    pub fn can_send(&mut self, max_rpm: f64) -> bool {
        self.can_send_at(max_rpm, real_now())
    }

    /// Port of `_prune`: drop timestamps older than the window.
    pub fn prune(&mut self, now: f64) {
        let cutoff = now - self.window;
        while let Some(front) = self.timestamps.front() {
            if *front < cutoff {
                self.timestamps.pop_front();
            } else {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_and_count_inside_the_window() {
        let mut t = RpmTracker::new(60.0, 0.0);
        assert_eq!(t.count_at(100.0), 0);
        t.record_at(100.0);
        t.record_at(101.0);
        assert_eq!(t.count_at(102.0), 2);
    }

    #[test]
    fn old_timestamps_are_pruned() {
        let mut t = RpmTracker::new(1.0, 0.0);
        t.record_at(10.0);
        t.record_at(10.5);
        assert_eq!(t.count_at(10.6), 2);
        assert_eq!(t.count_at(11.2), 1);
        assert_eq!(t.count_at(11.6), 0);
    }

    #[test]
    fn can_send_respects_per_key_and_observed_ceilings() {
        let mut t = RpmTracker::new(60.0, 0.0);
        for i in 0..4 {
            t.record_at(100.0 + i as f64);
        }
        assert!(t.can_send_at(10.0, 100.0));
        t.record_at(100.0);
        assert!(!t.can_send_at(5.0, 100.0));
        t.max_rpm = 3.0;
        assert!(!t.can_send_at(10.0, 100.0));
    }

    #[test]
    fn retry_after_learns_a_stricter_ceiling() {
        let mut t = RpmTracker::new(60.0, 0.0);
        t.learn_from_retry_after(30.0);
        assert_eq!(t.observed_ceiling, 2.0);
        // A looser hint (15s → 4 RPM) never raises the learned ceiling.
        t.learn_from_retry_after(15.0);
        assert_eq!(t.observed_ceiling, 2.0);
        t.learn_from_retry_after(60.0);
        assert_eq!(t.observed_ceiling, 1.0);
    }
}
