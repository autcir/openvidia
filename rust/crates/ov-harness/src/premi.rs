//! Rewards and penalties on AGENTS (roles), not on models. Pure: reads only
//! history rows that carry `agente`; time comes from outside.

use serde_json::{Value, json};

use crate::sha256::sha256_hex;

pub const FINESTRA: usize = 10;
pub const LAVORI_MINIMI: usize = 3;
pub const LAVORI_PER_TITOLARE: usize = 5;
pub const SOGLIA_IN_PROVA: f64 = 5.5;
pub const SOGLIA_TITOLARE: f64 = 8.0;
pub const SOGLIA_TENDENZA: f64 = 0.5;

fn esito_fermo(v: Option<&Value>) -> bool {
    matches!(
        v.and_then(Value::as_str),
        Some("quota_giornaliera" | "limite_frequenza" | "errore_modello")
    )
}

fn arrotonda(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn clamp(v: f64) -> f64 {
    v.clamp(0.0, 10.0)
}

fn numero(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn numero_finito(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok().filter(|x| x.is_finite()),
        _ => None,
    }
}

fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

fn regola(id: &str) -> Option<(f64, &'static str)> {
    let out = match id {
        "primo-colpo" => (8.0, "applicato al primo colpo, senza correzioni"),
        "dopo-correzioni" => (
            8.0,
            "applicato dopo le correzioni del cancello (1,5 punti in meno per ogni correzione)",
        ),
        "non-applicato" => (3.0, "il lavoro non è entrato nel repo"),
        "fuori-mandato" => (
            -0.5,
            "ha toccato file fuori dal mandato (0,5 punti per file, al massimo 2)",
        ),
        "cancellazione-respinta" => (
            -1.0,
            "ha cancellato file, e le cancellazioni non si accettano (1 punto per file, al massimo 3)",
        ),
        "lento" => (-1.0, "ha impiegato più dei minuti concessi"),
        "verdetto-ok" => (1.5, "il coordinatore l’ha giudicato «ok»"),
        "verdetto-ritoccato" => (-1.5, "il coordinatore ha dovuto ritoccarlo"),
        "verdetto-rifatto" => (-3.0, "il coordinatore l’ha rifatto da capo"),
        "fuso" => (
            1.0,
            "le sue righe sono arrivate intatte nel ramo di destinazione",
        ),
        "fuso-ritoccato" => (
            -0.5,
            "le sue righe sono arrivate nel ramo ma ritoccate da altri",
        ),
        "fuso-rifatto" => (
            -2.0,
            "le sue righe sono state in gran parte riscritte prima di arrivare nel ramo",
        ),
        "non-fuso" => (
            -2.5,
            "il suo lavoro non è mai arrivato nel ramo (PR annullata o persa)",
        ),
        _ => return None,
    };
    Some(out)
}

fn voce(id: &str, punti: f64, dettaglio: &str) -> Value {
    let (_, testo) = regola(id).unwrap_or((punti, ""));
    let arrotondato = arrotonda(punti);
    json!({
        "id": id,
        "punti": arrotondato,
        "tipo": if punti >= 0.0 { "premio" } else { "penalita" },
        "motivo": format!("{testo}{dettaglio}")
    })
}

/// One history row -> 0-10 vote with rewards and penalties. `conta: false`
/// when the fault is the model/provider, not the agent's text.
pub fn vota_lavoro(lavoro: &Value) -> Value {
    if esito_fermo(lavoro.get("esito")) {
        return json!({
            "conta": false,
            "voto": null,
            "voci": [],
            "nota": "non conta: il modello o il provider era fermo (quota, limite o errore), non il testo dell’agente"
        });
    }
    let mut voci: Vec<Value> = Vec::new();
    let correzioni = numero(lavoro.get("correzioni")).max(0.0);
    if lavoro.get("applicato").and_then(Value::as_bool) == Some(true) {
        if correzioni == 0.0 {
            voci.push(voce("primo-colpo", 8.0, ""));
        } else {
            let punti = (8.0 - 1.5 * correzioni).max(0.0);
            let parola = if correzioni == 1.0 {
                "correzione"
            } else {
                "correzioni"
            };
            voci.push(voce(
                "dopo-correzioni",
                punti,
                &format!(" ({correzioni} {parola})"),
            ));
        }
    } else {
        let dettaglio = if lavoro.get("cancelloRosso").and_then(Value::as_bool) == Some(true) {
            ": il cancello è rimasto rosso"
        } else {
            ""
        };
        voci.push(voce("non-applicato", 3.0, dettaglio));
    }
    let fuori = numero(lavoro.get("fuori")).max(0.0);
    if fuori != 0.0 {
        voci.push(voce(
            "fuori-mandato",
            (fuori * -0.5).max(-2.0),
            &format!(" ({})", fmt_num(fuori)),
        ));
    }
    let cancellati = numero(lavoro.get("cancellati")).max(0.0);
    if cancellati != 0.0 {
        voci.push(voce(
            "cancellazione-respinta",
            (-cancellati).max(-3.0),
            &format!(" ({})", fmt_num(cancellati)),
        ));
    }
    let minuti = numero_finito(lavoro.get("minuti"));
    let massimi = numero_finito(lavoro.get("minutiMax"));
    if let (Some(minuti), Some(massimi)) = (minuti, massimi)
        && massimi > 0.0
        && (minuti > massimi || lavoro.get("esito").and_then(Value::as_str) == Some("scaduto"))
    {
        voci.push(voce(
            "lento",
            -1.0,
            &format!(" ({} min su {})", fmt_num(minuti), fmt_num(massimi)),
        ));
    }
    match lavoro.get("verdetto").and_then(Value::as_str) {
        Some("ok") => voci.push(voce("verdetto-ok", 1.5, "")),
        Some("ritoccato") => voci.push(voce("verdetto-ritoccato", -1.5, "")),
        Some("rifatto") => voci.push(voce("verdetto-rifatto", -3.0, "")),
        _ => match lavoro.get("esitoAuto").and_then(Value::as_str) {
            Some("fuso") => voci.push(voce("fuso", 1.0, "")),
            Some("ritoccato") => voci.push(voce("fuso-ritoccato", -0.5, "")),
            Some("rifatto") => voci.push(voce("fuso-rifatto", -2.0, "")),
            Some("non_fuso") => voci.push(voce("non-fuso", -2.5, "")),
            _ => {}
        },
    }
    let somma: f64 = voci
        .iter()
        .map(|v| v.get("punti").and_then(Value::as_f64).unwrap_or(0.0))
        .sum();
    let voto = arrotonda(clamp(somma));
    json!({"conta": true, "voto": voto, "voci": voci, "nota": null})
}

pub fn agente_di(lavoro: &Value) -> Option<String> {
    lavoro
        .get("agente")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn media(numeri: &[f64]) -> Option<f64> {
    if numeri.is_empty() {
        None
    } else {
        Some(numeri.iter().sum::<f64>() / numeri.len() as f64)
    }
}

/// `sale`, `scende`, `stabile`, or `incerta` when fewer than 4 works.
pub fn tendenza(voti: &[f64]) -> Value {
    if voti.len() < 4 {
        return json!({
            "segno": "incerta",
            "differenza": null,
            "testo": "troppo pochi lavori per dirlo"
        });
    }
    let n = voti.len();
    let ultimi = &voti[n - 3..];
    let inizio_prima = n.saturating_sub(6);
    let fine_prima = n.saturating_sub(3);
    let prima = &voti[inizio_prima..fine_prima];
    let differenza = arrotonda(media(ultimi).unwrap_or(0.0) - media(prima).unwrap_or(0.0));
    if differenza >= SOGLIA_TENDENZA {
        return json!({
            "segno": "sale",
            "differenza": differenza,
            "testo": format!("sale: +{:.1} rispetto ai lavori prima", differenza)
        });
    }
    if differenza <= -SOGLIA_TENDENZA {
        return json!({
            "segno": "scende",
            "differenza": differenza,
            "testo": format!("scende: {:.1} rispetto ai lavori prima", differenza)
        });
    }
    json!({"segno": "stabile", "differenza": differenza, "testo": "stabile"})
}

/// Agent state from average and number of counted works.
pub fn stato_agente(voto: f64, lavori: usize) -> Value {
    if lavori < LAVORI_MINIMI {
        return json!({
            "codice": "nuovo",
            "testo": format!("nuovo: servono almeno {LAVORI_MINIMI} lavori per un voto affidabile (ne ha {lavori})")
        });
    }
    if voto < SOGLIA_IN_PROVA {
        return json!({
            "codice": "in-prova",
            "testo": format!("in prova: media {voto:.1} sotto {SOGLIA_IN_PROVA} negli ultimi {lavori} lavori")
        });
    }
    if lavori >= LAVORI_PER_TITOLARE && voto >= SOGLIA_TITOLARE {
        return json!({
            "codice": "titolare",
            "testo": format!("titolare: media {voto:.1} da {SOGLIA_TITOLARE} in su negli ultimi {lavori} lavori")
        });
    }
    json!({
        "codice": "normale",
        "testo": format!("normale: media {voto:.1}")
    })
}

pub fn versione_di_testo(testo: &str) -> String {
    let normalizzato = testo.replace("\r\n", "\n").trim().to_string();
    sha256_hex(normalizzato.as_bytes())
        .chars()
        .take(8)
        .collect()
}

fn confronta_stringhe(a: &str, b: &str) -> std::cmp::Ordering {
    a.cmp(b)
}

/// Ranking of agents: vote, trend, state, last penalties with reason, and vote per role text version.
pub fn classifica_agenti(lavori: &[Value], finestra: usize) -> Vec<Value> {
    let mut per_agente: Vec<(String, Vec<Value>)> = Vec::new();
    for l in lavori {
        let Some(nome) = agente_di(l) else {
            continue;
        };
        if let Some((_, lista)) = per_agente.iter_mut().find(|(n, _)| *n == nome) {
            lista.push(l.clone());
        } else {
            per_agente.push((nome, vec![l.clone()]));
        }
    }
    let mut righe: Vec<Value> = Vec::new();
    for (nome, tutti) in per_agente {
        let mut ordinati = tutti;
        ordinati.sort_by(|a, b| {
            let da = a.get("data").and_then(Value::as_str).unwrap_or("");
            let db = b.get("data").and_then(Value::as_str).unwrap_or("");
            confronta_stringhe(da, db)
        });
        let votati: Vec<(Value, Value)> = ordinati
            .iter()
            .map(|l| (l.clone(), vota_lavoro(l)))
            .collect();
        let contano: Vec<(Value, Value)> = votati
            .iter()
            .filter(|(_, v)| v.get("conta").and_then(Value::as_bool) == Some(true))
            .cloned()
            .collect();
        let inizio = contano.len().saturating_sub(finestra);
        let recenti: Vec<(Value, Value)> = contano[inizio..].to_vec();
        let voti: Vec<f64> = recenti
            .iter()
            .filter_map(|(_, v)| v.get("voto").and_then(Value::as_f64))
            .collect();
        let voto = media(&voti);
        let stato = match voto {
            Some(v) => stato_agente(v, recenti.len()),
            None => json!({"codice": "nuovo", "testo": "nessun lavoro valutabile"}),
        };
        let mut penalita: Vec<Value> = Vec::new();
        for (lavoro, v) in &recenti {
            if let Some(voci) = v.get("voci").and_then(Value::as_array) {
                for x in voci {
                    if x.get("tipo").and_then(Value::as_str) == Some("penalita") {
                        let mut m = x.as_object().cloned().unwrap_or_default();
                        m.insert(
                            "data".into(),
                            lavoro.get("data").cloned().unwrap_or(Value::Null),
                        );
                        m.insert(
                            "ordine".into(),
                            lavoro.get("lavoro").cloned().unwrap_or(Value::Null),
                        );
                        m.insert(
                            "giro".into(),
                            lavoro.get("giro").cloned().unwrap_or(Value::Null),
                        );
                        penalita.push(Value::Object(m));
                    }
                }
            }
        }
        let taglia = penalita.len().saturating_sub(5);
        let mut ultime_penalita: Vec<Value> = penalita[taglia..].to_vec();
        ultime_penalita.reverse();
        let mut per_versione: Vec<(String, Vec<f64>)> = Vec::new();
        for (lavoro, v) in &recenti {
            let h = lavoro
                .get("versioneRuolo")
                .and_then(Value::as_str)
                .unwrap_or("sconosciuta")
                .to_string();
            let vv = v.get("voto").and_then(Value::as_f64).unwrap_or(0.0);
            if let Some((_, lista)) = per_versione.iter_mut().find(|(k, _)| *k == h) {
                lista.push(vv);
            } else {
                per_versione.push((h, vec![vv]));
            }
        }
        let ultima_versione = recenti
            .iter()
            .rev()
            .find_map(|(l, _)| l.get("versioneRuolo").and_then(Value::as_str))
            .map(str::to_string);
        let versioni: Vec<Value> = per_versione
            .iter()
            .map(|(hash, v)| {
                json!({
                    "hash": hash,
                    "lavori": v.len(),
                    "voto": arrotonda(media(v).unwrap_or(0.0))
                })
            })
            .collect();
        let ultimo_lavoro = ordinati
            .last()
            .and_then(|l| l.get("data"))
            .cloned()
            .unwrap_or(Value::Null);
        let codice = stato.get("codice").and_then(Value::as_str).unwrap_or("");
        righe.push(json!({
            "agente": nome,
            "lavori": contano.len(),
            "lavoriInFinestra": recenti.len(),
            "esclusi": votati.len().saturating_sub(contano.len()),
            "voto": voto.map(arrotonda),
            "tendenza": tendenza(&voti),
            "stato": stato,
            "segnalato": codice == "in-prova",
            "ultimePenalita": ultime_penalita,
            "versione": ultima_versione,
            "versioni": versioni,
            "ultimoLavoro": ultimo_lavoro
        }));
    }
    let peso = |codice: &str| -> i64 {
        match codice {
            "titolare" => 0,
            "normale" => 1,
            "nuovo" => 2,
            "in-prova" => 3,
            _ => 9,
        }
    };
    righe.sort_by(|a, b| {
        let va = a.get("voto").and_then(Value::as_f64).unwrap_or(-1.0);
        let vb = b.get("voto").and_then(Value::as_f64).unwrap_or(-1.0);
        let pa = peso(
            a.pointer("/stato/codice")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let pb = peso(
            b.pointer("/stato/codice")
                .and_then(Value::as_str)
                .unwrap_or(""),
        );
        let aa = a.get("agente").and_then(Value::as_str).unwrap_or("");
        let ab = b.get("agente").and_then(Value::as_str).unwrap_or("");
        vb.partial_cmp(&va)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| pa.cmp(&pb))
            .then_with(|| aa.cmp(ab))
    });
    righe
}

/// One line per agent for the terminal and `teamswarm --agenti`.
pub fn formatta_classifica(righe: &[Value]) -> Vec<String> {
    if righe.is_empty() {
        return vec![
            "Ancora nessun lavoro registrato con il nome dell’agente: i voti compaiono dopo il prossimo giro."
                .to_string(),
        ];
    }
    righe
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let voto = match r.get("voto").and_then(Value::as_f64) {
                Some(v) => format!("{:>4}", format!("{v:.1}")),
                None => " n/d".to_string(),
            };
            let pen = r
                .get("ultimePenalita")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|p| p.get("motivo"))
                .and_then(Value::as_str)
                .map(|m| format!("  ultima penalità: {m}"))
                .unwrap_or_default();
            let agente = r.get("agente").and_then(Value::as_str).unwrap_or("");
            let codice = r
                .pointer("/stato/codice")
                .and_then(Value::as_str)
                .unwrap_or("");
            let segno = r
                .pointer("/tendenza/segno")
                .and_then(Value::as_str)
                .unwrap_or("");
            let finestra = r
                .get("lavoriInFinestra")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let versione = r
                .get("versione")
                .and_then(Value::as_str)
                .map(|v| format!(", testo {v}"))
                .unwrap_or_default();
            format!(
                "{:>2}. {}  {}  [{}]  {}  ({} lavori{}){}",
                i + 1,
                voto,
                agente,
                codice,
                segno,
                finestra,
                versione,
                pen
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn primo_colpo_vale_8_ogni_correzione_toglie_1_5() {
        assert_eq!(
            vota_lavoro(&json!({"applicato": true, "correzioni": 0}))["voto"],
            json!(8.0)
        );
        assert_eq!(
            vota_lavoro(&json!({"applicato": true, "correzioni": 2}))["voto"],
            json!(5.0)
        );
    }

    #[test]
    fn fuori_mandato_e_cancellazioni_hanno_un_tetto() {
        assert_eq!(
            vota_lavoro(&json!({"applicato": true, "fuori": 10}))["voto"],
            json!(6.0)
        );
        assert_eq!(
            vota_lavoro(&json!({"applicato": true, "cancellati": 10}))["voto"],
            json!(5.0)
        );
    }

    #[test]
    fn lento_quando_supera_i_minuti_concessi() {
        assert_eq!(
            vota_lavoro(&json!({"applicato": true, "minuti": 31, "minutiMax": 30}))["voto"],
            json!(7.0)
        );
    }

    #[test]
    fn fermo_del_provider_non_conta() {
        assert_eq!(
            vota_lavoro(&json!({"esito": "quota_giornaliera"}))["conta"],
            json!(false)
        );
    }

    #[test]
    fn soglie_in_prova_e_titolare() {
        assert_eq!(stato_agente(5.0, 3)["codice"], json!("in-prova"));
        assert_eq!(stato_agente(9.0, 5)["codice"], json!("titolare"));
    }

    #[test]
    fn classifica_ignora_righe_senza_agente() {
        let r = classifica_agenti(
            &[
                json!({"applicato": true}),
                json!({"agente": "x", "applicato": false, "data": "1"}),
            ],
            FINESTRA,
        );
        let agenti: Vec<&str> = r.iter().filter_map(|x| x["agente"].as_str()).collect();
        assert_eq!(agenti, vec!["x"]);
        assert_eq!(r[0]["voto"], json!(3.0));
    }

    #[test]
    fn versione_testo_stabile_e_tende_giu() {
        let a = versione_di_testo("ciao\n");
        let b = versione_di_testo("ciao");
        assert_eq!(a, b);
        assert_eq!(a.len(), 8);
        let t = tendenza(&[5.0, 5.0, 5.0, 9.0, 9.0, 9.0]);
        assert_eq!(t["segno"], json!("sale"));
    }
}
