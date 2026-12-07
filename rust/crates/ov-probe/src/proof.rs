//! What one probe of one model proved, and how a failure is classed.

use ov_rotation::taxonomy::{FailureClass, classify};
use serde::{Deserialize, Serialize};

/// Proofs expire after six hours (`model_validation.py:14`).
pub const PROOF_TTL_SECS: u64 = 6 * 3600;

/// Class of a probe failure, as written in the registry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeClass {
    Passed,
    /// 404: leaves the live catalog after N consecutive probes.
    NotServed,
    /// 400/422/...: leaves the live catalog after N consecutive probes.
    Rejected,
    /// 5xx, timeout, network: the model stays and the circuit opens.
    ProviderFault,
    /// Anything the prober cannot tell apart from a key problem: no verdict.
    Inconclusive,
}

impl ProbeClass {
    /// Classes that can remove a model from the live catalog.
    pub fn is_removal_signal(self) -> bool {
        matches!(self, Self::NotServed | Self::Rejected)
    }
}

pub fn class_of_status(status: u16, body: Option<&[u8]>) -> ProbeClass {
    if status == 200 {
        return ProbeClass::Passed;
    }
    // 410 Gone: the provider retired the model (the "end of life" answer of 2026-12-07).
    if status == 410 {
        return ProbeClass::NotServed;
    }
    match classify(status, body) {
        FailureClass::NotServed => ProbeClass::NotServed,
        FailureClass::RequestRejected => ProbeClass::Rejected,
        FailureClass::ProviderFault | FailureClass::QueueTimeout | FailureClass::Overloaded => {
            ProbeClass::ProviderFault
        }
        _ => ProbeClass::Inconclusive,
    }
}

/// What the seven probes established. Each field is `None` when not probed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Proof {
    pub reply: Option<bool>,
    pub streaming: Option<bool>,
    pub tools: Option<bool>,
    /// Largest prompt (tokens) accepted, from the stepped climb.
    pub context_tokens: Option<u64>,
    /// Largest output (tokens) the provider's error declared or accepted.
    pub max_output_tokens: Option<u64>,
    pub vision: Option<bool>,
    pub ttft_ms: Option<f64>,
    pub tokens_per_s: Option<f64>,
    pub checked_at: u64,
}

impl Proof {
    pub fn expired(&self, now: u64) -> bool {
        now.saturating_sub(self.checked_at) >= PROOF_TTL_SECS
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The 6 Dec bench burst, as a fixture: 14 models.
    pub const BENCH: [(&str, u16); 14] = [
        ("google/gemma-3-12b-it", 404),
        ("nvidia/cosmos-reason2-8b", 404),
        ("mistralai/mistral-large-4-1t-a52b", 400),
        ("moonshotai/kimi-k3.1-pro", 503),
        ("nvidia/nemotron-3-ultra-550b-a55b", 200),
        ("nvidia/nemotron-3.5-super-vl-120b-a12b", 200),
        ("thinkingmachines/inkling-2-small", 200),
        ("z-ai/glm-5.3-flash", 200),
        ("stepfun-ai/step-5-preview", 200),
        ("minimaxai/minimax-m3.1-flash", 200),
        ("nvidia/nemotron-3-nano-omni-30b-a3b-reasoning", 200),
        ("nvidia/nemotron-3.5-bolt-e4b", 200),
        ("nvidia/nemotron-3.5-lightning-30b-a3b", 200),
        ("poolside/laguna-xs-2.1", 200),
    ];

    #[test]
    fn bench_burst_is_classified_without_opening_circuits() {
        let class = |m: &str| {
            let s = BENCH
                .iter()
                .find(|(id, _)| *id == m)
                .map(|(_, s)| *s)
                .unwrap_or(0);
            class_of_status(s, None)
        };
        assert_eq!(class("google/gemma-3-12b-it"), ProbeClass::NotServed);
        assert_eq!(class("nvidia/cosmos-reason2-8b"), ProbeClass::NotServed);
        assert_eq!(
            class("mistralai/mistral-large-4-1t-a52b"),
            ProbeClass::Rejected
        );
        assert_eq!(class("moonshotai/kimi-k3.1-pro"), ProbeClass::ProviderFault);
        assert_eq!(class("poolside/laguna-xs-2.1"), ProbeClass::Passed);
        let removal = BENCH
            .iter()
            .filter(|(_, s)| class_of_status(*s, None).is_removal_signal())
            .count();
        assert_eq!(removal, 3);
    }

    #[test]
    fn a_retired_model_is_not_served() {
        assert_eq!(class_of_status(410, None), ProbeClass::NotServed);
    }

    #[test]
    fn proof_expires_after_six_hours() {
        let p = Proof {
            checked_at: 1000,
            ..Proof::default()
        };
        assert!(!p.expired(1000 + PROOF_TTL_SECS - 1));
        assert!(p.expired(1000 + PROOF_TTL_SECS));
    }
}
