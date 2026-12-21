//! Pure model selection for native TeamSwarm workers. Only free, healthy
//! models are chosen; the bench score decides first, then latency and id.
//! Automatic model choice ported from `scegliAuto` in `teamswarm.mjs`:
//! public benchmarks, our bench, history, probe state, provider availability and load balancing.

use crate::provider::{Scelta, disponibilita, e_gratuito, fornitore_di, parse_iso_ms};
use crate::pubblici::{pubblicati_freschi, voto_pubblico};
use crate::scoperta::sospeso;
use crate::sonda::{modello_di_chat, stato_sonda};
use crate::storico::migliori_per;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelCandidate {
    pub id: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub free: bool,
    #[serde(default)]
    pub healthy: bool,
    #[serde(default)]
    pub circuit_open: bool,
    #[serde(default)]
    pub quality: Option<f64>,
    #[serde(default)]
    pub latency_s: Option<f64>,
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub success: u64,
}

/// Role used by the TeamSwarm bench for an order.
pub fn role_for_order(order: &crate::order::Order) -> &'static str {
    if order.kind == "revisione" || order.role.contains("review") {
        return "revisione";
    }
    if order.kind == "testo" {
        return "testo";
    }
    if order.kind == "agente" || order.files.len() > 1 {
        return "agente";
    }
    "file"
}

/// Small deterministic complexity hint from the teamswarm complexity rules:
/// multiple files, long steps and gate/architecture words raise the level.
pub fn complexity_for_order(order: &crate::order::Order) -> &'static str {
    let text = format!("{} {}", order.goal, order.steps.join(" ")).to_lowercase();
    let hard_words = [
        "architecture",
        "architettura",
        "refactor",
        "race",
        "deadlock",
        "cancello",
        "sandbox",
        "campo",
        "transaction",
        "migration",
        "sicurezza",
        "security",
    ];
    if order.files.len() > 3
        || order.steps.len() > 12
        || hard_words.iter().any(|w| text.contains(w))
    {
        return "difficile";
    }
    if order.files.len() > 1 || order.steps.len() > 5 {
        return "media";
    }
    "semplice"
}

/// Pick the best free healthy model for a role. Returns `None` when no free
/// model can serve; a paid model is never selected silently.
pub fn pick_model(
    candidates: &[ModelCandidate],
    _role: &str,
    _complexity: &str,
) -> Option<ModelCandidate> {
    let mut eligible: Vec<&ModelCandidate> = candidates
        .iter()
        .filter(|candidate| {
            candidate.free
                && candidate.healthy
                && !candidate.circuit_open
                && !candidate.id.is_empty()
        })
        .collect();
    eligible.sort_by(|a, b| {
        let aq = a.quality.unwrap_or(-1.0);
        let bq = b.quality.unwrap_or(-1.0);
        bq.total_cmp(&aq)
            .then_with(|| {
                let al = a.latency_s.unwrap_or(f64::MAX);
                let bl = b.latency_s.unwrap_or(f64::MAX);
                al.total_cmp(&bl)
            })
            .then_with(|| a.id.cmp(&b.id))
    });
    eligible.first().map(|candidate| (*candidate).clone())
}

/// Convert one row from OpenVidia's `/v1/models` response into a candidate.
pub fn candidate_from_catalog_row(row: &serde_json::Value) -> Option<ModelCandidate> {
    let id = row.get("id")?.as_str()?.to_string();
    if id == "openvidia" {
        return None;
    }
    let provider = row
        .get("provider")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("nim")
        .to_string();
    let free =
        provider == "nim" || row.get("free").and_then(serde_json::Value::as_bool) == Some(true);
    let health = row.get("health");
    let circuit_open = health
        .and_then(|h| h.get("circuit_open"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let consecutive = health
        .and_then(|h| h.get("consecutive_failures"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let healthy = !circuit_open && consecutive == 0;
    let latency_s = health
        .and_then(|h| h.get("median_ttft"))
        .and_then(serde_json::Value::as_f64);
    let requests = health
        .and_then(|h| h.get("requests"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let success = health
        .and_then(|h| h.get("success"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    Some(ModelCandidate {
        id,
        provider,
        free,
        healthy,
        circuit_open,
        quality: None,
        latency_s,
        requests,
        success,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cand(
        id: &str,
        free: bool,
        healthy: bool,
        quality: Option<f64>,
        latency: Option<f64>,
    ) -> ModelCandidate {
        ModelCandidate {
            id: id.into(),
            provider: if id.starts_with("on-") {
                "openrouter".into()
            } else {
                "nim".into()
            },
            free,
            healthy,
            circuit_open: false,
            quality,
            latency_s: latency,
            requests: 10,
            success: 10,
        }
    }

    #[test]
    fn picks_best_free_healthy_model_and_never_paid() {
        let candidates = vec![
            cand("paid/best", false, true, Some(1.0), Some(0.1)),
            cand("down/free", true, false, Some(1.0), Some(0.1)),
            cand("free/b", true, true, Some(0.8), Some(0.4)),
            cand("free/a", true, true, Some(0.8), Some(0.2)),
        ];
        let picked = pick_model(&candidates, "file", "semplice").unwrap();
        assert_eq!(picked.id, "free/a");
        assert!(
            pick_model(
                &[cand("paid/only", false, true, Some(1.0), None)],
                "file",
                "semplice"
            )
            .is_none()
        );
    }

    #[test]
    fn role_and_complexity_follow_the_order_shape() {
        let order = crate::order::Order {
            role: "provider-keys".into(),
            model: "auto".into(),
            kind: "file".into(),
            files: vec!["a".into(), "b".into()],
            reads: vec![],
            base: None,
            goal: "do it".into(),
            steps: vec!["one".into()],
            checks: vec!["ok".into()],
            source_path: "x.md".into(),
            ..Default::default()
        };
        assert_eq!(role_for_order(&order), "agente");
        assert_eq!(complexity_for_order(&order), "media");
    }

    #[test]
    fn catalog_row_becomes_candidate_with_health() {
        let row = json!({
            "id": "on-opr/nvidia/nemotron:free",
            "provider": "openrouter",
            "free": true,
            "health": {"circuit_open": false, "consecutive_failures": 0, "median_ttft": 0.7, "requests": 3, "success": 3}
        });
        let candidate = candidate_from_catalog_row(&row).unwrap();
        assert!(candidate.free && candidate.healthy);
        assert_eq!(candidate.latency_s, Some(0.7));
        assert!(candidate_from_catalog_row(&json!({"id": "openvidia"})).is_none());
        let nim =
            candidate_from_catalog_row(&json!({"id": "vendor/nim", "provider": "nim"})).unwrap();
        assert!(nim.free);
    }
}

pub const SOGLIA_QUALITA: f64 = 0.75;
pub const SOGLIA_STORICO: f64 = 0.5;
pub const SOGLIA_PUBBLICA: f64 = 0.3;
pub const VALIDITA_BANCO_ORE: i64 = 24;
pub const MASSIMO_PER_MODELLO: usize = 3;
pub const ORE_SCADUTI: i64 = 6;

pub fn soglia_pubblica(ruolo: &str) -> f64 {
    match ruolo {
        "agente" | "difficile" => 0.5,
        _ => SOGLIA_PUBBLICA,
    }
}

pub fn limite_fornitore(fornitore: &str) -> usize {
    match fornitore {
        "openvidia" => 10,
        "opencode" => 2,
        "tokenrouter" => 2,
        "experiential" | "experiential2" => 1,
        _ => 2,
    }
}

/// True when `modello` ran out of time at least twice in the last six hours.
pub fn scaduto_di_recente(storico: &Value, modello: &str, adesso_ms: i64) -> bool {
    let da = adesso_ms - ORE_SCADUTI * 3_600_000;
    let lavori = match storico {
        Value::Array(arr) => arr.clone(),
        Value::Object(obj) => obj
            .get("lavori")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let mut conta = 0usize;
    for voce in &lavori {
        if voce.get("modello").and_then(Value::as_str) != Some(modello) {
            continue;
        }
        if voce.get("esito").and_then(Value::as_str) != Some("scaduto") {
            continue;
        }
        if let Some(data) = voce
            .get("data")
            .and_then(Value::as_str)
            .and_then(parse_iso_ms)
            && data >= da
        {
            conta += 1;
        }
    }
    conta >= 2
}

/// Among candidates of almost equal quality (within 0.05) pick the one from
/// the least loaded provider.
pub fn bilanciato<F>(lista: &[String], qualita: F, in_uso: &[String]) -> Option<String>
where
    F: Fn(&str) -> Option<f64>,
{
    if lista.is_empty() {
        return None;
    }
    let carico = |m: &str| -> f64 {
        let f = fornitore_di(m);
        let count = in_uso.iter().filter(|x| fornitore_di(x) == f).count();
        count as f64 / limite_fornitore(&f) as f64
    };
    let voti: Vec<f64> = lista.iter().map(|m| qualita(m).unwrap_or(-1.0)).collect();
    let top = voti.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let mut migliori: Vec<&String> = lista
        .iter()
        .zip(voti.iter())
        .filter(|(_, v)| **v >= top - 0.05)
        .map(|(m, _)| m)
        .collect();
    migliori.sort_by(|a, b| {
        carico(a).total_cmp(&carico(b)).then_with(|| {
            lista
                .iter()
                .position(|x| x == *a)
                .cmp(&lista.iter().position(|x| x == *b))
        })
    });
    migliori.first().map(|m| (*m).clone())
}

pub fn banco_fresco(voce: Option<&Value>, adesso_ms: i64) -> bool {
    let Some(voce) = voce else {
        return false;
    };
    let Some(quando) = voce
        .get("quando")
        .and_then(Value::as_str)
        .and_then(parse_iso_ms)
    else {
        return false;
    };
    adesso_ms - quando < VALIDITA_BANCO_ORE * 3_600_000 && adesso_ms >= quando - 60_000
}

fn riduzione_ruolo(ruolo: &str) -> f64 {
    match ruolo {
        "agente" | "3d" | "scena" | "difficile" => 0.6,
        "revisione" | "testo" => 0.85,
        _ => 1.0,
    }
}

/// Quality of a model for a role: fresh bench first, daily ranking, then
/// public benchmarks.
pub fn qualita(
    modello: &str,
    banco: &Value,
    classifica: Option<&Value>,
    pubblici: Option<&Value>,
    adesso_ms: i64,
    ruolo: &str,
) -> Option<f64> {
    let riduzione = riduzione_ruolo(ruolo);
    let b = banco.get("modelli").and_then(|m| m.get(modello));
    if banco_fresco(b, adesso_ms) {
        let b = b?;
        if ruolo == "file" {
            if let Some(p) = b.get("punteggio").and_then(Value::as_f64) {
                return Some(p);
            }
        } else {
            if let Some(p) = b
                .pointer(&format!("/ruoli/{ruolo}/punteggio"))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
            {
                return Some(p);
            }
            if let Some(p) = b.get("punteggio").and_then(Value::as_f64) {
                return Some((p * riduzione * 1000.0).round() / 1000.0);
            }
        }
    }
    if let Some(ranking) = classifica
        .and_then(|c| c.get("ranking"))
        .and_then(Value::as_array)
    {
        for voce in ranking {
            if voce.get("opencode").and_then(Value::as_str) == Some(modello)
                && let Some(score) = voce.get("score").and_then(Value::as_f64)
                && score.is_finite()
            {
                return Some((score * riduzione * 1000.0).round() / 1000.0);
            }
        }
    }
    voto_pubblico(modello, pubblici, ruolo, adesso_ms)
}

pub struct AutoInput<'a> {
    pub files: &'a [String],
    pub storico: &'a Value,
    pub classifica: Option<&'a Value>,
    pub stato: &'a crate::provider::Stato,
    pub adesso_ms: i64,
    pub in_uso: &'a [String],
    pub sonda: &'a Value,
    pub banco: &'a Value,
    pub ruolo: &'a str,
    pub salute: &'a Value,
    pub pubblici: Option<&'a Value>,
    pub ruolo_minimo: Option<&'a str>,
}

pub struct SceltaAuto {
    pub modello: Option<String>,
    pub motivo: String,
}

fn secondi_di(sonda: &Value, banco: &Value, modello: &str, adesso_ms: i64) -> f64 {
    let b = banco.get("modelli").and_then(|m| m.get(modello));
    if banco_fresco(b, adesso_ms)
        && let Some(s) = b.and_then(|x| x.get("secondi")).and_then(Value::as_f64)
    {
        return s;
    }
    sonda
        .get("modelli")
        .and_then(|m| m.get(modello))
        .and_then(|v| v.get("secondi"))
        .and_then(Value::as_f64)
        .unwrap_or(9999.0)
}

fn stringhe_univoche(iter: impl Iterator<Item = String>) -> Vec<String> {
    let mut visti = BTreeSet::new();
    let mut out = Vec::new();
    for s in iter {
        if visti.insert(s.clone()) {
            out.push(s);
        }
    }
    out
}

/// For `modello: auto`: the best model for the mandate team among free and
/// available models, preferring an unused provider.
pub fn scegli_auto(input: &AutoInput) -> SceltaAuto {
    let ruolo = input.ruolo;
    let ruolo_minimo = input.ruolo_minimo.unwrap_or(ruolo);
    let squadra = crate::storico::squadra_di(input.files);
    let adesso = input.adesso_ms;
    let pubblici = input.pubblici;

    let sotto_soglia = |m: &str| -> bool {
        match voto_pubblico(m, pubblici, ruolo_minimo, adesso) {
            None => {
                soglia_pubblica(ruolo_minimo) > SOGLIA_PUBBLICA
                    && pubblicati_freschi(pubblici, adesso)
            }
            Some(voto) => voto < soglia_pubblica(ruolo_minimo),
        }
    };
    let troppo_debole = |m: &str| -> bool {
        let voto = input.banco.get("modelli").and_then(|mm| mm.get(m));
        banco_fresco(voto, adesso)
            && qualita(m, input.banco, input.classifica, pubblici, adesso, ruolo)
                .map(|q| q < SOGLIA_QUALITA)
                .unwrap_or(false)
    };
    let pieno = |m: &str| -> bool {
        let f = fornitore_di(m);
        input.in_uso.iter().filter(|x| fornitore_di(x) == f).count() >= limite_fornitore(&f)
            || input.in_uso.iter().filter(|x| x.as_str() == m).count() >= MASSIMO_PER_MODELLO
    };
    let libero = |m: &str| -> bool {
        e_gratuito(m)
            && !troppo_debole(m)
            && !sotto_soglia(m)
            && !scaduto_di_recente(input.storico, m, adesso)
            && !sospeso(m, input.salute)
            && !pieno(m)
            && disponibilita(Some(input.stato), m, adesso).libero
            && !matches!(stato_sonda(input.sonda, m, adesso), "rotto" | "occupato")
    };
    let q_di = |m: &str| -> Option<f64> {
        qualita(m, input.banco, input.classifica, pubblici, adesso, ruolo)
    };

    if pubblicati_freschi(pubblici, adesso) {
        let pub_di = |m: &str| -> Option<f64> { voto_pubblico(m, pubblici, ruolo, adesso) };
        let mut in_lista: Vec<String> = stringhe_univoche(
            input
                .classifica
                .and_then(|c| c.get("ranking"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|v| {
                    matches!(
                        v.get("probe"),
                        None | Some(Value::Null) | Some(Value::String(_))
                    ) && match v.get("probe") {
                        Some(Value::String(s)) => s == "ok",
                        _ => true,
                    }
                })
                .filter_map(|v| {
                    v.get("opencode")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .chain(
                    input
                        .sonda
                        .get("modelli")
                        .and_then(Value::as_object)
                        .into_iter()
                        .flatten()
                        .filter(|(m, _)| stato_sonda(input.sonda, m, adesso) == "buono")
                        .map(|(m, _)| m.clone()),
                )
                .chain(
                    input
                        .banco
                        .get("modelli")
                        .and_then(Value::as_object)
                        .into_iter()
                        .flatten()
                        .filter(|(_, b)| banco_fresco(Some(b), adesso))
                        .map(|(m, _)| m.clone()),
                ),
        );
        in_lista.retain(|m| {
            modello_di_chat(m) && libero(m) && pub_di(m).unwrap_or(-1.0) >= soglia_pubblica(ruolo)
        });
        in_lista.sort_by(|a, b| {
            let pa = pub_di(a).unwrap_or(-1.0);
            let pb = pub_di(b).unwrap_or(-1.0);
            pb.total_cmp(&pa).then(
                secondi_di(input.sonda, input.banco, a, adesso).total_cmp(&secondi_di(
                    input.sonda,
                    input.banco,
                    b,
                    adesso,
                )),
            )
        });
        if let Some(primo) = bilanciato(&in_lista, |m| pub_di(m), input.in_uso) {
            let voto_pub = pub_di(&primo).unwrap_or(0.0);
            return SceltaAuto {
                motivo: format!(
                    "auto: «{primo}» è in testa ai benchmark pubblici fra i liberi ({voto_pub:.2}, ruolo {ruolo})."
                ),
                modello: Some(primo),
            };
        }
    }

    let migliori = migliori_per(input.storico, &squadra, |m| libero(m), 8)
        .into_iter()
        .filter(|r| r.get("punteggio").and_then(Value::as_f64).unwrap_or(0.0) >= SOGLIA_STORICO)
        .collect::<Vec<_>>();
    let dalla_storia = bilanciato(
        &migliori
            .iter()
            .filter_map(|r| r.get("modello").and_then(Value::as_str).map(str::to_string))
            .collect::<Vec<_>>(),
        |m| {
            migliori
                .iter()
                .find(|r| r.get("modello").and_then(Value::as_str) == Some(m))
                .and_then(|r| r.get("punteggio"))
                .and_then(Value::as_f64)
        },
        input.in_uso,
    );
    if let Some(m) = dalla_storia {
        let riga = migliori
            .iter()
            .find(|r| r.get("modello").and_then(Value::as_str) == Some(m.as_str()));
        let punteggio = riga
            .and_then(|r| r.get("punteggio"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let lavori = riga
            .and_then(|r| r.get("lavori"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        return SceltaAuto {
            motivo: format!(
                "auto: «{m}» è il migliore per «{squadra}» (punteggio {punteggio:.2} su {lavori} lavori)."
            ),
            modello: Some(m),
        };
    }

    let mut nomi: Vec<String> = stringhe_univoche(
        input
            .classifica
            .and_then(|c| c.get("ranking"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|v| match v.get("probe") {
                None | Some(Value::Null) => true,
                Some(Value::String(s)) => s == "ok",
                _ => false,
            })
            .filter_map(|v| {
                v.get("opencode")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .chain(
                input
                    .sonda
                    .get("modelli")
                    .and_then(Value::as_object)
                    .into_iter()
                    .flatten()
                    .filter(|(m, _)| stato_sonda(input.sonda, m, adesso) == "buono")
                    .map(|(m, _)| m.clone()),
            ),
    );
    nomi.retain(|m| modello_di_chat(m) && libero(m));
    nomi.sort_by(|a, b| {
        q_di(b)
            .unwrap_or(-1.0)
            .total_cmp(&q_di(a).unwrap_or(-1.0))
            .then(
                secondi_di(input.sonda, input.banco, a, adesso).total_cmp(&secondi_di(
                    input.sonda,
                    input.banco,
                    b,
                    adesso,
                )),
            )
    });
    if let Some(scelto) = bilanciato(&nomi, |m| q_di(m), input.in_uso) {
        let q = q_di(&scelto);
        let q_txt = match q {
            None => "non misurata".to_string(),
            Some(v) => format!("{v:.2}"),
        };
        let secondi = secondi_di(input.sonda, input.banco, &scelto, adesso);
        return SceltaAuto {
            motivo: format!(
                "auto: dati ancora pochi per «{squadra}», uso «{scelto}» (qualità {q_txt}, {secondi} s)."
            ),
            modello: Some(scelto),
        };
    }
    if ruolo != "file" {
        let ripiego = scegli_auto(&AutoInput {
            ruolo: "file",
            ruolo_minimo: Some(ruolo_minimo),
            ..AutoInput {
                files: input.files,
                storico: input.storico,
                classifica: input.classifica,
                stato: input.stato,
                adesso_ms: input.adesso_ms,
                in_uso: input.in_uso,
                sonda: input.sonda,
                banco: input.banco,
                ruolo,
                salute: input.salute,
                pubblici: input.pubblici,
                ruolo_minimo: input.ruolo_minimo,
            }
        });
        return SceltaAuto {
            motivo: format!(
                "{} (nessun modello misurato come «{ruolo}»)",
                ripiego.motivo
            ),
            modello: ripiego.modello,
        };
    }
    SceltaAuto {
        modello: None,
        motivo: format!("auto: nessun modello gratuito libero per «{squadra}»."),
    }
}

/// Helper used by existing callers: choose among candidates with substitution
/// when the requested model is stopped.
pub fn scegli_con_sostituzione(
    richiesto: &str,
    classifica: &Value,
    stato: Option<&crate::provider::Stato>,
    adesso_ms: i64,
    in_uso: &[String],
) -> Scelta {
    let _ = disponibilita(stato, richiesto, adesso_ms);
    crate::provider::scegli_modello(richiesto, classifica, stato, adesso_ms, in_uso)
}

#[cfg(test)]
mod selection_tests {
    use super::*;
    use crate::provider::Stato;
    use serde_json::json;

    fn ms(s: &str) -> i64 {
        parse_iso_ms(s).unwrap()
    }

    #[test]
    fn soglia_pubblica_per_ruolo() {
        assert_eq!(soglia_pubblica("agente"), 0.5);
        assert_eq!(soglia_pubblica("difficile"), 0.5);
        assert_eq!(soglia_pubblica("file"), 0.3);
    }

    #[test]
    fn scaduto_di_recente_cases() {
        let adesso = ms("2026-12-20T15:00:00Z");
        let l = |ore: i64| json!({"modello": "m", "esito": "scaduto", "data": crate::provider::fmt_iso_ms(adesso - ore * 3_600_000)});
        let lista = |v: Vec<Value>| Value::Array(v);
        assert!(scaduto_di_recente(&lista(vec![l(1), l(2)]), "m", adesso));
        assert!(!scaduto_di_recente(&lista(vec![l(1)]), "m", adesso));
        assert!(!scaduto_di_recente(&lista(vec![l(1), l(7)]), "m", adesso));
        let mut altra = l(2);
        altra["modello"] = json!("x");
        assert!(!scaduto_di_recente(&lista(vec![l(1), altra]), "m", adesso));
        assert_eq!(MASSIMO_PER_MODELLO, 3);
    }

    #[test]
    fn bilanciato_prefers_less_loaded_provider() {
        let lista = vec!["openvidia/x".to_string(), "opencode/y-free".to_string()];
        let scelto = bilanciato(&lista, |_| Some(0.9), &["openvidia/a".to_string()]);
        assert_eq!(scelto.as_deref(), Some("opencode/y-free"));
    }

    fn pubblici(forte: bool) -> Value {
        let mut modelli = serde_json::Map::new();
        modelli.insert(
            "debole".to_string(),
            json!({"voti": {"agente": 0.4, "codice": 0.4}}),
        );
        if forte {
            modelli.insert(
                "forte".to_string(),
                json!({"voti": {"agente": 0.66, "codice": 0.66}}),
            );
        }
        json!({"aggiornato": "2026-12-20T16:00:00Z", "modelli": Value::Object(modelli)})
    }

    fn scegli(ruolo: &str, forte: bool) -> SceltaAuto {
        let base = ms("2026-12-20T16:00:00Z");
        let sonda = json!({"versione": 1, "modelli": {
            "openvidia/a/debole": {"ok": true, "secondi": 5, "quando": crate::provider::fmt_iso_ms(base)},
            "openvidia/b/forte": {"ok": true, "secondi": 5, "quando": crate::provider::fmt_iso_ms(base)}
        }});
        let pubd = pubblici(forte);
        let storico = json!({"versione": 1, "lavori": []});
        let banco = json!({"versione": 1, "modelli": {}});
        let stato = Stato::default();
        let salute = json!({});
        let in_uso: Vec<String> = vec![];
        let input = AutoInput {
            files: &["src/a.ts".to_string()],
            storico: &storico,
            classifica: None,
            stato: &stato,
            adesso_ms: base,
            in_uso: &in_uso,
            sonda: &sonda,
            banco: &banco,
            ruolo,
            salute: &salute,
            pubblici: Some(&pubd),
            ruolo_minimo: None,
        };
        scegli_auto(&input)
    }

    #[test]
    fn agent_work_goes_to_strong_model_or_waits() {
        assert_eq!(
            scegli("agente", true).modello.as_deref(),
            Some("openvidia/b/forte")
        );
        assert_eq!(scegli("agente", false).modello, None);
        assert_eq!(
            scegli("file", false).modello.as_deref(),
            Some("openvidia/a/debole")
        );
    }

    #[test]
    fn prefixed_required_model_uses_provider_rules() {
        let stato = Stato::default();
        assert!(disponibilita(Some(&stato), "opencode/x-free", 0).libero);
    }
}
