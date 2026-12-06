//! `KeyCooldown`: an active cooldown for a key with remaining-time helpers.

/// Port of `proxy_state.KeyCooldown`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyCooldown {
    pub until: f64,
    pub reason: String,
    /// The upstream status that caused it. A rate limit and a dead socket both park a key,
    /// but only one of them can be disproved by a cheap probe.
    pub status: i64,
}

impl KeyCooldown {
    pub fn new(until: f64, reason: String, status: i64) -> Self {
        Self {
            until,
            reason,
            status,
        }
    }

    /// Port of the `remaining` property at an explicit time.
    pub fn remaining_at(&self, now: f64) -> f64 {
        let r = self.until - now;
        if r > 0.0 { r } else { 0.0 }
    }

    /// Port of the `remaining` property, using the wall clock.
    pub fn remaining(&self) -> f64 {
        self.remaining_at(crate::real_now())
    }

    /// Port of the `active` property at an explicit time.
    pub fn active_at(&self, now: f64) -> bool {
        self.remaining_at(now) > 0.0
    }

    /// Port of the `active` property, using the wall clock.
    pub fn active(&self) -> bool {
        self.active_at(crate::real_now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_by_default() {
        let cd = KeyCooldown::default();
        assert!(!cd.active_at(100.0));
        assert_eq!(cd.remaining_at(100.0), 0.0);
        assert_eq!(cd.reason, "");
    }

    #[test]
    fn active_when_set_and_expires() {
        let cd = KeyCooldown::new(110.0, "rate-limited".into(), 429);
        assert!(cd.active_at(100.0));
        assert_eq!(cd.remaining_at(100.0), 10.0);
        assert!(!cd.active_at(111.0));
    }
}
