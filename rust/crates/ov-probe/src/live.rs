//! The live catalog: a model enters after a passed probe and leaves after
//! `REMOVE_AFTER` consecutive removal-class probes. Temporary faults never remove it.
//! Every change is recorded with its reason; no user file is rewritten.

use std::collections::BTreeMap;

use crate::proof::ProbeClass;

/// Consecutive "not served"/"rejected" probes before a model leaves (proposed: 2).
pub const REMOVE_AFTER: u32 = 2;
/// Events kept in memory; the complete history is the `live-catalog.jsonl` log.
pub const MAX_EVENTS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Entered,
    Left,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub model: String,
    pub change: Change,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct LiveCatalog {
    /// model -> consecutive removal-class probes (0 while healthy)
    members: BTreeMap<String, u32>,
    /// Models seen in the API but not (or no longer) admitted, with their removal streak.
    pending: BTreeMap<String, u32>,
    pub events: Vec<Event>,
    /// Events dropped from the front of `events` by [`MAX_EVENTS`]: keeps a cursor taken
    /// before a cycle valid after the cap has trimmed older events.
    dropped: usize,
}

impl LiveCatalog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn models(&self) -> Vec<String> {
        self.members.keys().cloned().collect()
    }

    pub fn contains(&self, model: &str) -> bool {
        self.members.contains_key(model)
    }

    /// A marker for the events recorded so far: pass it to [`Self::events_since`] after a
    /// cycle, even when the cap dropped older events in between.
    pub fn events_cursor(&self) -> usize {
        self.dropped + self.events.len()
    }

    /// The events recorded after `cursor` (see [`Self::events_cursor`]).
    pub fn events_since(&self, cursor: usize) -> &[Event] {
        let start = cursor.saturating_sub(self.dropped).min(self.events.len());
        &self.events[start..]
    }

    fn trim_events(&mut self) {
        if self.events.len() > MAX_EVENTS {
            let excess = self.events.len() - MAX_EVENTS;
            self.events.drain(..excess);
            self.dropped += excess;
        }
    }

    /// One cycle over the API ids. `probe` returns the class for a model.
    /// Models absent from the API leave at once (they are not candidates any more).
    pub fn apply_cycle(&mut self, api_ids: &[String], probe: &mut dyn FnMut(&str) -> ProbeClass) {
        let gone: Vec<String> = self
            .members
            .keys()
            .filter(|m| !api_ids.contains(m))
            .cloned()
            .collect();
        for m in gone {
            self.members.remove(&m);
            self.events.push(Event {
                model: m,
                change: Change::Left,
                reason: "absent from the API".into(),
            });
        }
        for id in api_ids {
            let class = probe(id);
            let member = self.members.contains_key(id);
            match class {
                ProbeClass::Passed => {
                    self.pending.remove(id);
                    if member {
                        self.members.insert(id.clone(), 0);
                    } else {
                        self.members.insert(id.clone(), 0);
                        self.events.push(Event {
                            model: id.clone(),
                            change: Change::Entered,
                            reason: "probe passed".into(),
                        });
                    }
                }
                c if c.is_removal_signal() => {
                    let streak = if member {
                        let s = self.members.entry(id.clone()).or_insert(0);
                        *s += 1;
                        *s
                    } else {
                        let s = self.pending.entry(id.clone()).or_insert(0);
                        *s += 1;
                        *s
                    };
                    if member && streak >= REMOVE_AFTER {
                        self.members.remove(id);
                        self.pending.insert(id.clone(), streak);
                        self.events.push(Event {
                            model: id.clone(),
                            change: Change::Left,
                            reason: format!("{c:?} x{streak}"),
                        });
                    }
                }
                // Provider faults and inconclusive probes change nothing here:
                // a member stays (the circuit handles it), a candidate stays out.
                _ => {}
            }
        }
        self.trim_events();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proof::class_of_status;
    use crate::proof::tests::BENCH;
    use std::collections::HashMap;
    use std::time::Duration;

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn bench_burst_admits_ten_and_keeps_the_broken_out() {
        let mut cat = LiveCatalog::new();
        let api: Vec<String> = BENCH.iter().map(|(m, _)| m.to_string()).collect();
        let status: HashMap<_, _> = BENCH.iter().cloned().collect();
        cat.apply_cycle(&api, &mut |m| class_of_status(status[m], None));
        assert_eq!(cat.models().len(), 10);
        assert!(!cat.contains("google/gemma-3-12b-it"));
        assert!(
            !cat.contains("moonshotai/kimi-k3.1-pro"),
            "503 never admits a new model"
        );
    }

    #[test]
    fn new_model_enters_in_one_cycle_and_404_leaves_after_two() {
        let mut cat = LiveCatalog::new();
        let mut state = 200u16;
        let api = ids(&["a/x"]);
        cat.apply_cycle(&api, &mut |_| class_of_status(state, None));
        assert!(cat.contains("a/x"));
        state = 404;
        cat.apply_cycle(&api, &mut |_| class_of_status(state, None));
        assert!(cat.contains("a/x"), "one 404 is not enough");
        cat.apply_cycle(&api, &mut |_| class_of_status(state, None));
        assert!(!cat.contains("a/x"));
        state = 200;
        cat.apply_cycle(&api, &mut |_| class_of_status(state, None));
        assert!(cat.contains("a/x"), "comes back on a 200");
        assert_eq!(
            cat.events
                .iter()
                .filter(|e| e.change == Change::Left)
                .count(),
            1
        );
        assert!(cat.events.iter().all(|e| !e.reason.is_empty()));
    }

    #[test]
    fn one_good_probe_resets_the_streak() {
        let mut cat = LiveCatalog::new();
        let api = ids(&["a/x"]);
        for s in [200u16, 404, 200, 404] {
            cat.apply_cycle(&api, &mut |_| class_of_status(s, None));
        }
        assert!(cat.contains("a/x"));
    }

    #[test]
    fn a_503_member_stays() {
        let mut cat = LiveCatalog::new();
        let api = ids(&["a/x"]);
        for s in [200u16, 503, 503, 503] {
            cat.apply_cycle(&api, &mut |_| class_of_status(s, None));
        }
        assert!(cat.contains("a/x"));
    }

    #[test]
    fn model_absent_from_the_api_leaves() {
        let mut cat = LiveCatalog::new();
        cat.apply_cycle(&ids(&["a/x", "b/y"]), &mut |_| ProbeClass::Passed);
        cat.apply_cycle(&ids(&["b/y"]), &mut |_| ProbeClass::Passed);
        assert_eq!(cat.models(), ["b/y"]);
    }

    // R4-sonde D8: the in-memory list never grows past the cap, and a cursor taken before
    // the cycle still names exactly what the cycle recorded.
    #[test]
    fn events_are_capped_and_the_cursor_survives() {
        let mut cat = LiveCatalog::new();
        let api = ids(&["a/x"]);
        let empty: Vec<String> = Vec::new();
        for i in 0..(MAX_EVENTS + 3) {
            let list = if i % 2 == 0 { &api } else { &empty };
            cat.apply_cycle(list, &mut |_| ProbeClass::Passed);
        }
        assert_eq!(cat.events.len(), MAX_EVENTS, "old events are dropped");
        let cursor = cat.events_cursor();
        assert!(cat.events_since(cursor).is_empty());
        cat.apply_cycle(&ids(&["a/x", "b/y"]), &mut |_| ProbeClass::Passed);
        let new = cat.events_since(cursor);
        assert_eq!(new.len(), 1, "one event for the new model: {new:?}");
        assert_eq!(new[0].model, "b/y");
        assert_eq!(cat.events.last(), Some(&new[0]));
    }

    /// Driven by a timer on paused time: one cycle per interval.
    #[tokio::test(start_paused = true)]
    async fn cycles_follow_the_interval() {
        let mut cat = LiveCatalog::new();
        let mut tick = tokio::time::interval(Duration::from_secs(24 * 3600));
        let api = ids(&["a/x"]);
        tick.tick().await;
        cat.apply_cycle(&api, &mut |_| ProbeClass::Passed);
        assert!(cat.contains("a/x"));
        tokio::time::advance(Duration::from_secs(24 * 3600)).await;
        tick.tick().await;
        cat.apply_cycle(&api, &mut |_| ProbeClass::NotServed);
        tokio::time::advance(Duration::from_secs(24 * 3600)).await;
        tick.tick().await;
        cat.apply_cycle(&api, &mut |_| ProbeClass::NotServed);
        assert!(!cat.contains("a/x"));
    }
}
