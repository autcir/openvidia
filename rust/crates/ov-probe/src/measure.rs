//! Rolling per (model, key) measurement: TTFT, errors and 429s over a ring of
//! samples, no database. Used to order *equivalent* candidates only; it never
//! overrides a capacity proof or the honesty rule.

use std::collections::{HashMap, VecDeque};

/// Samples kept per series.
pub const WINDOW: usize = 20;
/// Below this many samples a series is "unknown" and never decides an order.
pub const MIN_SAMPLES: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub ttft_s: Option<f64>,
    pub error: bool,
    pub rate_limited: bool,
}

#[derive(Debug, Default)]
pub struct Series {
    ring: VecDeque<Sample>,
}

impl Series {
    pub fn push(&mut self, s: Sample) {
        if self.ring.len() == WINDOW {
            self.ring.pop_front();
        }
        self.ring.push_back(s);
    }

    pub fn len(&self) -> usize {
        self.ring.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ring.is_empty()
    }

    pub fn ttft_p50(&self) -> Option<f64> {
        let mut v: Vec<f64> = self.ring.iter().filter_map(|s| s.ttft_s).collect();
        if v.is_empty() {
            return None;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        Some(v[v.len() / 2])
    }

    pub fn error_rate(&self) -> f64 {
        if self.ring.is_empty() {
            return 0.0;
        }
        self.ring.iter().filter(|s| s.error).count() as f64 / self.ring.len() as f64
    }

    pub fn rate_limited(&self) -> usize {
        self.ring.iter().filter(|s| s.rate_limited).count()
    }
}

#[derive(Debug, Default)]
pub struct Measure {
    by_model: HashMap<String, Series>,
}

impl Measure {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, model: &str, s: Sample) {
        self.by_model.entry(model.to_string()).or_default().push(s);
    }

    pub fn series(&self, model: &str) -> Option<&Series> {
        self.by_model.get(model)
    }

    /// Order models of the same level, fastest TTFT first. A model with fewer than
    /// `MIN_SAMPLES` keeps its given position relative to the others unknowns and goes
    /// after the measured ones; the sort is stable.
    pub fn order_equivalent(&self, models: &[String]) -> Vec<String> {
        let key = |m: &String| -> Option<f64> {
            self.by_model
                .get(m)
                .filter(|s| s.len() >= MIN_SAMPLES)
                .and_then(Series::ttft_p50)
        };
        let mut out = models.to_vec();
        out.sort_by(|a, b| match (key(a), key(b)) {
            (Some(x), Some(y)) => x.total_cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(m: &mut Measure, model: &str, ttft: f64, n: usize) {
        for _ in 0..n {
            m.record(
                model,
                Sample {
                    ttft_s: Some(ttft),
                    error: false,
                    rate_limited: false,
                },
            );
        }
    }

    fn pair() -> Vec<String> {
        vec!["slow/x".to_string(), "fast/y".to_string()]
    }

    #[test]
    fn faster_model_goes_first_and_order_flips_with_the_data() {
        let mut m = Measure::new();
        feed(&mut m, "slow/x", 3.0, 5);
        feed(&mut m, "fast/y", 1.0, 5);
        assert_eq!(m.order_equivalent(&pair()), ["fast/y", "slow/x"]);
        // The window is 20 samples: enough new data inverts the median.
        feed(&mut m, "fast/y", 9.0, 20);
        assert_eq!(m.order_equivalent(&pair()), ["slow/x", "fast/y"]);
    }

    #[test]
    fn no_choice_depends_on_too_few_samples() {
        let mut m = Measure::new();
        feed(&mut m, "slow/x", 3.0, MIN_SAMPLES - 1);
        feed(&mut m, "fast/y", 1.0, MIN_SAMPLES - 1);
        assert_eq!(
            m.order_equivalent(&pair()),
            ["slow/x", "fast/y"],
            "given order kept"
        );
        feed(&mut m, "fast/y", 1.0, 1);
        assert_eq!(m.order_equivalent(&pair()), ["fast/y", "slow/x"]);
    }

    #[test]
    fn ring_is_bounded_and_reports_rates() {
        let mut s = Series::default();
        for i in 0..50 {
            s.push(Sample {
                ttft_s: Some(i as f64),
                error: i % 2 == 0,
                rate_limited: i == 49,
            });
        }
        assert_eq!(s.len(), WINDOW);
        assert_eq!(s.rate_limited(), 1);
        assert!((s.error_rate() - 0.5).abs() < 1e-9);
        assert_eq!(s.ttft_p50(), Some(40.0));
    }
}
