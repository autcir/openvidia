//! Bench results -> a *proposal* routing file. OpenVidia never applies it: a human
//! (or er0s) copies `instradamento.proposto.json` over `instradamento.json`.
//!
//! The bench itself (real tasks run against models) is not in this crate; this is the
//! pure step after it. Quality comes only from the bench rows given here: a catalog
//! date or a passed probe is not a quality score.

use std::collections::BTreeMap;

use serde_json::{Value, json};

/// A model must have at least this many scored tasks of a kind to be ranked for it.
pub const MIN_TASKS: u32 = 3;

#[derive(Clone, Debug, PartialEq)]
pub struct BenchRow {
    pub model: String,
    pub tipo: String,
    pub tasks: u32,
    /// Share of tasks passed, 0.0..=1.0.
    pub pass_rate: f64,
    pub median_s: f64,
}

/// Per kind: models ranked by pass rate, ties broken by median time. Models with
/// too few tasks, or a pass rate below `min_pass`, are left out.
pub fn propose(rows: &[BenchRow], min_pass: f64) -> Value {
    let mut by_kind: BTreeMap<&str, Vec<&BenchRow>> = BTreeMap::new();
    for r in rows
        .iter()
        .filter(|r| r.tasks >= MIN_TASKS && r.pass_rate >= min_pass)
    {
        by_kind.entry(r.tipo.as_str()).or_default().push(r);
    }
    let routes: Vec<Value> = by_kind
        .into_iter()
        .map(|(tipo, mut v)| {
            v.sort_by(|a, b| {
                b.pass_rate
                    .total_cmp(&a.pass_rate)
                    .then(a.median_s.total_cmp(&b.median_s))
            });
            json!({"tipo": tipo, "modelli": v.iter().map(|r| r.model.clone()).collect::<Vec<_>>()})
        })
        .collect();
    json!({"routes": routes, "origine": "banco", "da_applicare_da_un_umano": true})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(model: &str, tipo: &str, tasks: u32, pass: f64, t: f64) -> BenchRow {
        BenchRow {
            model: model.into(),
            tipo: tipo.into(),
            tasks,
            pass_rate: pass,
            median_s: t,
        }
    }

    #[test]
    fn ranks_by_pass_rate_then_speed_and_skips_thin_or_weak_rows() {
        let rows = vec![
            row("a", "codice", 5, 0.8, 9.0),
            row("b", "codice", 5, 0.9, 20.0),
            row("c", "codice", 5, 0.8, 4.0),
            row("thin", "codice", 2, 1.0, 1.0),
            row("weak", "codice", 5, 0.2, 1.0),
            row("f", "veloce", 4, 0.7, 2.0),
        ];
        let p = propose(&rows, 0.5);
        assert_eq!(
            p["routes"][0],
            json!({"tipo": "codice", "modelli": ["b", "c", "a"]})
        );
        assert_eq!(p["routes"][1], json!({"tipo": "veloce", "modelli": ["f"]}));
        assert_eq!(p["da_applicare_da_un_umano"], true);
    }

    #[test]
    fn empty_bench_proposes_nothing() {
        assert_eq!(propose(&[], 0.5)["routes"], json!([]));
    }
}
