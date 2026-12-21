//! Native port of the public benchmarks module (`pubblici.mjs`): model name
//! keys, percentile scoring and public votes per role.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::provider::parse_iso_ms;

pub const VALIDITA_PUBBLICI_ORE: i64 = 72;
pub const RIDUZIONE_STIMA: f64 = 0.9;
pub const ATTRIBUZIONE: &str = "data via modelgrep.com; Epoch AI (ECI)";
pub const MIN_COLONNA: usize = 60;

pub fn percorso_pubblici() -> PathBuf {
    crate::paths::home_dir()
        .join(".cache")
        .join("teamswarm")
        .join("benchmark-pubblici.json")
}

fn variante_suffisso(token: &str) -> bool {
    matches!(
        token,
        "free" | "tee" | "thinking" | "nitro" | "floor" | "exacto"
    )
}

fn parola_ignorata(token: &str) -> bool {
    matches!(
        token,
        "it" | "instruct" | "chat" | "free" | "latest" | "reasoning"
    )
}

fn token_di_taglia(token: &str) -> bool {
    let t = token.strip_prefix('a').unwrap_or(token);
    let Some(rest) = t.strip_suffix('b') else {
        return false;
    };
    !rest.is_empty()
        && rest.chars().any(|c| c.is_ascii_digit())
        && rest.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// Comparison key for different names of the same model: no vendor, sizes,
/// format suffixes.
pub fn chiave(nome: &str) -> String {
    let base = nome.to_ascii_lowercase();
    let base = base.rsplit('/').next().unwrap_or(&base);
    // Drop `:variant` suffixes.
    let mut senza_varianti = String::new();
    let mut chars = base.chars().peekable();
    while let Some(c) = chars.next() {
        if c == ':' {
            let mut parola = String::new();
            while let Some(&next) = chars.peek() {
                if next.is_ascii_alphanumeric() || next == '_' {
                    parola.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            if variante_suffisso(&parola) {
                continue;
            }
            senza_varianti.push(':');
            senza_varianti.push_str(&parola);
            continue;
        }
        senza_varianti.push(c);
    }
    let mut out = String::new();
    for token in senza_varianti.split(['-', '_', ' ']) {
        if token.is_empty() || parola_ignorata(token) || token_di_taglia(token) {
            continue;
        }
        for c in token.chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c);
            }
        }
    }
    out
}

fn num(v: Option<&Value>) -> Value {
    match v {
        Some(Value::Number(n)) => {
            if let Some(f) = n.as_f64()
                && f.is_finite()
            {
                return json!(f);
            }
            Value::Null
        }
        _ => Value::Null,
    }
}

/// Raw metrics of a model per source, keyed by role and index.
pub fn metriche_modelgrep(m: &Value) -> Value {
    let b = m.get("benchmarks").cloned().unwrap_or(json!({}));
    let aa = b.get("artificial_analysis").cloned().unwrap_or(json!({}));
    json!({
        "generale": {
            "aa_intelligence": num(aa.get("intelligence")),
            "lmarena_text": num(b.pointer("/lmarena/text")),
        },
        "codice": {
            "composito": num(b.pointer("/coding/score")),
            "aa_coding": num(aa.get("coding")),
        },
        "agente": {
            "composito": num(b.pointer("/agents/score")),
            "aa_agentic": num(aa.get("agentic")),
            "bfcl": num(b.pointer("/bfcl/overall")),
        },
        "ragionamento": {
            "istruzioni": num(b.pointer("/instruction_following/score")),
            "scienza": num(b.pointer("/science/score")),
            "matematica": num(b.pointer("/math/score")),
        },
        "tre_d": {
            "arena_3d": num(b.pointer("/design_arena/categories/3d/elo")),
            "arena_gamedev": num(b.pointer("/design_arena/categories/gamedev/elo")),
        }
    })
}

/// Simple CSV reader with quoted commas.
pub fn leggi_csv_semplice(testo: &str) -> Vec<Value> {
    let senza_cr = testo.replace('\r', "");
    let righe: Vec<&str> = senza_cr.split('\n').filter(|r| !r.is_empty()).collect();
    if righe.is_empty() {
        return Vec::new();
    }
    let dividi = |riga: &str| -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut tra = false;
        for ch in riga.chars() {
            if ch == '"' {
                tra = !tra;
            } else if ch == ',' && !tra {
                out.push(cur.clone());
                cur.clear();
            } else {
                cur.push(ch);
            }
        }
        out.push(cur);
        out
    };
    let testa = dividi(righe[0]);
    righe[1..]
        .iter()
        .map(|r| {
            let campi = dividi(r);
            let mut obj = serde_json::Map::new();
            for (i, v) in campi.into_iter().enumerate() {
                if let Some(nome) = testa.get(i) {
                    obj.insert(nome.clone(), Value::String(v));
                }
            }
            Value::Object(obj)
        })
        .collect()
}

fn metti(v: &mut Value, fonte: &str, metriche: &Value) {
    if let Some(obj) = v.as_object_mut() {
        if let Some(fonti) = obj.get_mut("fonti").and_then(Value::as_array_mut) {
            fonti.push(Value::String(fonte.to_string()));
        }
        let grezzi = obj.entry("grezzi").or_insert_with(|| json!({}));
        if let Some(ruoli) = metriche.as_object() {
            for (ruolo, indici) in ruoli {
                if let Some(indici) = indici.as_object() {
                    for (indice, x) in indici {
                        if !x.is_null()
                            && let Some(g) = grezzi.as_object_mut()
                        {
                            let entry = g.entry(ruolo.clone()).or_insert_with(|| json!({}));
                            if let Some(e) = entry.as_object_mut() {
                                e.insert(format!("{fonte}:{indice}"), x.clone());
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Merges the sources into `{ chiave: { nome, fonti, grezzi } }`.
pub fn unisci(modelgrep: &[Value], epoch: &[Value]) -> Value {
    let mut modelli = serde_json::Map::new();
    let voce = |nome: &str, modelli: &mut serde_json::Map<String, Value>| -> Value {
        let k = chiave(nome);
        modelli
            .entry(k)
            .or_insert_with(|| json!({"nome": nome, "fonti": [], "grezzi": {}}))
            .clone()
    };
    for m in modelgrep {
        let nome = m
            .get("id")
            .and_then(Value::as_str)
            .or_else(|| m.get("name").and_then(Value::as_str))
            .unwrap_or("");
        let mut v = voce(nome, &mut modelli);
        metti(&mut v, "modelgrep", &metriche_modelgrep(m));
        let k = chiave(nome);
        modelli.insert(k, v);
    }
    for r in epoch {
        let Some(display) = r.get("Display name").and_then(Value::as_str) else {
            continue;
        };
        let eci = match r.get("eci") {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
            _ => None,
        };
        let Some(eci) = eci.filter(|v| v.is_finite()) else {
            continue;
        };
        let mut v = voce(display, &mut modelli);
        metti(&mut v, "epoch", &json!({"generale": {"eci": eci}}));
        let k = chiave(display);
        modelli.insert(k, v);
    }
    Value::Object(modelli)
}

/// Percentile 0..1 of each value inside its column, then role averages.
pub fn percentili(modelli: &Value) -> Value {
    let mut colonne: std::collections::BTreeMap<String, Vec<f64>> =
        std::collections::BTreeMap::new();
    if let Some(mappa) = modelli.as_object() {
        for v in mappa.values() {
            if let Some(grezzi) = v.get("grezzi").and_then(Value::as_object) {
                for (ruolo, indici) in grezzi {
                    if let Some(indici) = indici.as_object() {
                        for (indice, x) in indici {
                            if let Some(x) = x.as_f64() {
                                colonne
                                    .entry(format!("{ruolo}|{indice}"))
                                    .or_default()
                                    .push(x);
                            }
                        }
                    }
                }
            }
        }
    }
    for lista in colonne.values_mut() {
        lista.sort_by(|a, b| a.total_cmp(b));
    }
    let pc = |k: &str, x: f64| -> Option<f64> {
        let l = colonne.get(k)?;
        if l.len() < MIN_COLONNA {
            return None;
        }
        let sotto = l.iter().filter(|&&y| y < x).count() as f64;
        let pari = l.iter().filter(|&&y| y == x).count() as f64;
        Some((sotto + (pari - 1.0) / 2.0) / (l.len() as f64 - 1.0))
    };
    let mut out = serde_json::Map::new();
    if let Some(mappa) = modelli.as_object() {
        for (k, v) in mappa {
            let mut nuovo = v.clone();
            let mut voti = serde_json::Map::new();
            if let Some(grezzi) = v.get("grezzi").and_then(Value::as_object) {
                for (ruolo, indici) in grezzi {
                    let mut ps: Vec<f64> = Vec::new();
                    if let Some(indici) = indici.as_object() {
                        for (indice, x) in indici {
                            if let Some(x) = x.as_f64()
                                && let Some(p) = pc(&format!("{ruolo}|{indice}"), x)
                            {
                                ps.push(p);
                            }
                        }
                    }
                    if !ps.is_empty() {
                        let media = ps.iter().sum::<f64>() / ps.len() as f64;
                        let arrotondato = (media * 1000.0).round() / 1000.0;
                        voti.insert(ruolo.clone(), json!(arrotondato));
                    }
                }
            }
            nuovo["voti"] = Value::Object(voti);
            out.insert(k.clone(), nuovo);
        }
    }
    Value::Object(out)
}

/// True when the public data is younger than 72 hours.
pub fn pubblicati_freschi(pubblici: Option<&Value>, adesso_ms: i64) -> bool {
    let Some(pubblici) = pubblici else {
        return false;
    };
    let Some(t) = pubblici
        .get("aggiornato")
        .and_then(Value::as_str)
        .and_then(parse_iso_ms)
    else {
        return false;
    };
    adesso_ms - t < VALIDITA_PUBBLICI_ORE * 3_600_000
}

fn metrica_del_ruolo(ruolo: &str) -> &'static str {
    match ruolo {
        "file" => "codice",
        "difficile" => "ragionamento",
        "agente" => "agente",
        "revisione" => "ragionamento",
        "testo" => "generale",
        "3d" => "tre_d",
        "scena" => "codice",
        _ => "codice",
    }
}

/// Public vote 0..1 of a model for a role, or `None`. Falls back to the
/// general metric (reduced) and to `RIDUZIONE_STIMA`.
pub fn voto_pubblico(
    modello: &str,
    pubblici: Option<&Value>,
    ruolo: &str,
    adesso_ms: i64,
) -> Option<f64> {
    let pubblici = pubblici?;
    if !pubblicati_freschi(Some(pubblici), adesso_ms) {
        return None;
    }
    let v = pubblici.get("modelli")?.get(chiave(modello))?;
    let voti = v.get("voti")?.as_object()?;
    let proprio = voti.get(metrica_del_ruolo(ruolo)).and_then(Value::as_f64);
    let base = match proprio {
        Some(p) => p,
        None => voti.get("generale").and_then(Value::as_f64)? * 0.9,
    };
    Some((base * RIDUZIONE_STIMA * 1000.0).round() / 1000.0)
}

/// Cached public data, or `None` when missing or broken.
pub fn leggi_pubblici(percorso: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(percorso).ok()?;
    serde_json::from_str(&text).ok()
}

/// Atomic save of the public data.
pub fn salva_pubblici(dati: &Value, percorso: &Path) -> Result<(), String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string(dati).map_err(|e| e.to_string())?;
    let tmp = percorso.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, percorso).map_err(|e| e.to_string())
}

/// Table of models with public votes per role.
pub fn tabella_pubblici(modelli: &[String], pubblici: Option<&Value>, adesso_ms: i64) -> String {
    let f = |v: Option<f64>| match v {
        None => " n/d".to_string(),
        Some(v) => format!("{v:>5.2}"),
    };
    let mut righe: Vec<(f64, String)> = modelli
        .iter()
        .map(|m| {
            let vf = voto_pubblico(m, pubblici, "file", adesso_ms);
            let va = voto_pubblico(m, pubblici, "agente", adesso_ms);
            let vr = voto_pubblico(m, pubblici, "revisione", adesso_ms);
            let vd = voto_pubblico(m, pubblici, "3d", adesso_ms);
            let fonti: Vec<String> = pubblici
                .and_then(|p| p.get("modelli"))
                .and_then(|mm| mm.get(chiave(m)))
                .and_then(|v| v.get("fonti"))
                .and_then(Value::as_array)
                .map(|a| {
                    let mut v: Vec<String> = a
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect();
                    v.sort();
                    v.dedup();
                    v
                })
                .unwrap_or_default();
            let fonti_txt = if fonti.is_empty() {
                "nessuna fonte".to_string()
            } else {
                fonti.join(",")
            };
            let riga = format!(
                "{}  A {}  R {}  3D {}  {}  [{}]",
                f(vf),
                f(va),
                f(vr),
                f(vd),
                m,
                fonti_txt
            );
            (vf.unwrap_or(-1.0), riga)
        })
        .collect();
    righe.sort_by(|a, b| b.0.total_cmp(&a.0));
    righe
        .into_iter()
        .map(|(_, r)| r)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adesso() -> i64 {
        parse_iso_ms("2026-12-12T10:00:00Z").unwrap()
    }

    fn modelgrep() -> Vec<Value> {
        (0..80)
            .map(|i| {
                json!({
                    "id": format!("casa/m{i}"),
                    "benchmarks": {
                        "artificial_analysis": {"intelligence": i},
                        "design_arena": if i < 70 { json!({"categories": {"3d": {"elo": 1000 + i}}}) } else { Value::Null },
                        "agents": if i < 10 { json!({"score": i}) } else { Value::Null }
                    }
                })
            })
            .collect()
    }

    #[test]
    fn chiave_merges_names_and_sizes() {
        assert_eq!(
            chiave("nvidia/nemotron-3-ultra-550b-a55b"),
            chiave("Nemotron 3 Ultra")
        );
        assert_eq!(
            chiave("openvidia/moonshotai/kimi-k3.1-pro"),
            chiave("Kimi K3.1 Pro")
        );
        assert_eq!(
            chiave("openrouter-free/google/gemma-4-31b-it:free"),
            chiave("Gemma 4 31B IT")
        );
        assert_eq!(
            chiave("minimaxai/minimax-m3.1-flash"),
            chiave("minimax/minimax-m3.1-flash")
        );
        assert_eq!(
            chiave("stepfun-ai/step-5-preview"),
            chiave("Step 5 Preview")
        );
        assert_ne!(chiave("z-ai/glm-5.3-flash"), chiave("z-ai/glm-5.3"));
    }

    #[test]
    fn percentili_and_voto_pubblico() {
        let grezzi = unisci(&modelgrep(), &[]);
        let modelli = percentili(&grezzi);
        let m79 = &modelli[chiave("m79")];
        assert_eq!(m79["voti"]["generale"], 1.0);
        assert_eq!(modelli[chiave("m0")]["voti"]["generale"], 0.0);
        let m40 = modelli[chiave("m40")]["voti"]["generale"].as_f64().unwrap();
        assert!((m40 - 40.0 / 79.0).abs() < 0.01);
        assert!(modelli[chiave("m5")]["voti"].get("agente").is_none());
        let m60 = modelli[chiave("m60")]["voti"]["tre_d"].as_f64().unwrap();
        assert!(m60 > 0.8);

        let pubblici = json!({"aggiornato": "2026-12-12T10:00:00Z", "modelli": modelli});
        let generale = pubblici["modelli"][chiave("m79")]["voti"]["generale"]
            .as_f64()
            .unwrap();
        let v = voto_pubblico("casa/m79", Some(&pubblici), "file", adesso()).unwrap();
        assert!((v - generale * 0.9 * RIDUZIONE_STIMA).abs() < 0.01);
        let tre = voto_pubblico("casa/m60", Some(&pubblici), "3d", adesso()).unwrap();
        let atteso = pubblici["modelli"][chiave("m60")]["voti"]["tre_d"]
            .as_f64()
            .unwrap()
            * RIDUZIONE_STIMA;
        assert!((tre - atteso).abs() < 0.01);
        assert!(voto_pubblico("sconosciuto/x", Some(&pubblici), "file", adesso()).is_none());
    }

    #[test]
    fn dati_vecchi_non_si_usano() {
        let modelli = percentili(&unisci(&modelgrep(), &[]));
        let vecchi = json!({"aggiornato": "2026-12-08T00:00:00Z", "modelli": modelli});
        assert!(!pubblicati_freschi(Some(&vecchi), adesso()));
        assert!(voto_pubblico("casa/m79", Some(&vecchi), "file", adesso()).is_none());
        assert!(voto_pubblico("casa/m79", None, "file", adesso()).is_none());
    }

    #[test]
    fn csv_with_quoted_commas() {
        assert_eq!(
            leggi_csv_semplice("Model,eci,Org\n\"Foo, Bar\",12.5,X\n"),
            vec![json!({"Model": "Foo, Bar", "eci": "12.5", "Org": "X"})]
        );
    }
}
