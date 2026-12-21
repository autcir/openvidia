//! Native port of the automatic outcome module (`esiti.mjs`).
//! Pure: the patch text and the file reader come from outside.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{Value, json};

pub const SOGLIA_OK: f64 = 0.9;
pub const SOGLIA_RITOCCATO: f64 = 0.5;

/// Added lines per file of a unified diff, trimmed, blank lines dropped.
pub fn righe_aggiunte(patch: &str) -> BTreeMap<String, Vec<String>> {
    let mut per_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut file: Option<String> = None;
    for riga in patch.split('\n') {
        let trim = riga.trim();
        if let Some(rest) = trim.strip_prefix("+++ ") {
            if rest == "/dev/null" {
                file = None;
                continue;
            }
            let nome = rest.strip_prefix("i/").unwrap_or(rest).to_string();
            per_file.entry(nome.clone()).or_default();
            file = Some(nome);
            continue;
        }
        if let Some(file) = &file
            && riga.starts_with('+')
            && !riga.starts_with("+++")
        {
            let testo = riga[1..].trim();
            if !testo.is_empty()
                && let Some(voci) = per_file.get_mut(file)
            {
                voci.push(testo.to_string());
            }
        }
    }
    per_file
}

pub struct EsitoPatch {
    pub esito: String,
    pub quota: Option<f64>,
    pub righe: usize,
}

/// Share of the added lines that exists in the target branch.
pub fn esito_del_patch(patch: &str, leggi: &dyn Fn(&str) -> Option<String>) -> EsitoPatch {
    let aggiunte = righe_aggiunte(patch);
    let mut totale = 0usize;
    let mut presenti = 0usize;
    let mut file_mancanti = 0usize;
    for (file, righe) in &aggiunte {
        if righe.is_empty() {
            continue;
        }
        match leggi(file) {
            None => {
                file_mancanti += 1;
                totale += righe.len();
            }
            Some(testo) => {
                let insieme: std::collections::HashSet<String> =
                    testo.split('\n').map(|r| r.trim().to_string()).collect();
                totale += righe.len();
                presenti += righe
                    .iter()
                    .filter(|r| insieme.contains(r.as_str()))
                    .count();
            }
        }
    }
    if totale == 0 {
        return EsitoPatch {
            esito: "senza_righe".to_string(),
            quota: None,
            righe: 0,
        };
    }
    let quota = presenti as f64 / totale as f64;
    let esito = if quota >= SOGLIA_OK {
        "fuso"
    } else if quota >= SOGLIA_RITOCCATO {
        "ritoccato"
    } else if file_mancanti == aggiunte.len() {
        "non_fuso"
    } else {
        "rifatto"
    };
    EsitoPatch {
        esito: esito.to_string(),
        quota: Some((quota * 100.0).round() / 100.0),
        righe: totale,
    }
}

/// The folder a row was written from: `<giro>-<epoch ms>`,
/// the newest one not after the row's date.
pub fn cartella_del_lavoro(voce: &Value, cartelle: &[String]) -> Option<String> {
    let giro = voce.get("giro").and_then(Value::as_str)?;
    let prefisso = format!("{giro}-");
    let fine = voce
        .get("data")
        .and_then(Value::as_str)
        .and_then(crate::provider::parse_iso_ms);
    let mut migliore: Option<String> = None;
    let mut epoca_migliore: f64 = -1.0;
    for nome in cartelle {
        if !nome.starts_with(&prefisso) {
            continue;
        }
        let rest = nome.strip_prefix(&prefisso)?;
        let epoca: f64 = rest.parse().unwrap_or(f64::NAN);
        if !epoca.is_finite() || epoca > fine.unwrap_or(i64::MAX) as f64 {
            continue;
        }
        if epoca > epoca_migliore {
            epoca_migliore = epoca;
            migliore = Some(nome.clone());
        }
    }
    migliore
}

/// Fills `esitoAuto` on applied rows without a person verdict and older than
/// `minimoMs`.
pub fn collega_esiti(storico: &Value, contesto: &ContestoEsiti) -> (Value, usize) {
    let mut cambiati = 0usize;
    let lavori: Vec<Value> = storico
        .get("lavori")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|voce| {
            if !voce.is_object() {
                return voce.clone();
            }
            let applicato = voce.get("applicato").and_then(Value::as_bool).unwrap_or(false);
            let ha_verdetto = voce.get("verdetto").map(|v| !v.is_null()).unwrap_or(false);
            let ha_auto = voce.get("esitoAuto").map(|v| !v.is_null()).unwrap_or(false);
            if !applicato || ha_verdetto || ha_auto {
                return voce.clone();
            }
            if let (Some(adesso), Some(data)) = (contesto.adesso, {
                voce.get("data").and_then(Value::as_str).and_then(crate::provider::parse_iso_ms)
            })
                && adesso - data < contesto.minimo_ms {
                    return voce.clone();
                }
            let nome = voce
                .get("cartella")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| cartella_del_lavoro(voce, &contesto.cartelle));
            let Some(nome) = nome else {
                return voce.clone();
            };
            let lavoro = voce
                .get("lavoro")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let percorso = contesto.cartella_cache.join(format!("{nome}/{lavoro}.patch"));
            if !percorso.exists() {
                return voce.clone();
            }
            let Ok(patch) = std::fs::read_to_string(&percorso) else {
                return voce.clone();
            };
            let risultato = esito_del_patch(&patch, &|file| (contesto.leggi_file)(file));
            cambiati += 1;
            let mut nuovo = voce.clone();
            if let Some(obj) = nuovo.as_object_mut() {
                obj.insert("cartella".to_string(), Value::String(nome));
                obj.insert(
                    "esitoAuto".to_string(),
                    json!({"esito": risultato.esito, "quota": risultato.quota, "righe": risultato.righe}),
                );
            }
            nuovo
        })
        .collect();
    (json!({"versione": 1, "lavori": lavori}), cambiati)
}

pub struct ContestoEsiti {
    pub cartella_cache: PathBuf,
    pub cartelle: Vec<String>,
    pub leggi_file: fn(&str) -> Option<String>,
    pub adesso: Option<i64>,
    pub minimo_ms: i64,
}

/// Counts the automatic outcomes of the rows.
pub fn riepilogo_esiti(storico: &Value) -> Value {
    let mut conta: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(lavori) = storico.get("lavori").and_then(Value::as_array) {
        for voce in lavori {
            if let Some(esito) = voce.get("esitoAuto").and_then(Value::as_str) {
                *conta.entry(esito.to_string()).or_default() += 1;
            }
        }
    }
    let mut obj = serde_json::Map::new();
    for (k, v) in conta {
        obj.insert(k, json!(v));
    }
    Value::Object(obj)
}

#[cfg(test)]
fn leggi_esiti(_file: &str) -> Option<String> {
    Some("const one = 1;\nconst two = 2;\nconst three = 3;".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,1 +1,4 @@\n keep\n+const one = 1;\n+const two = 2;\n+\n+const three = 3;";

    fn leggi(_file: &str) -> Option<String> {
        Some("x\nconst one = 1;\nconst two = 2;\nconst three = 3;".to_string())
    }

    #[test]
    fn righe_aggiunte_trims_and_drops_blanks() {
        let per_file = righe_aggiunte(PATCH);
        let mut iter = per_file.into_iter();
        let (_, righe) = iter.next().unwrap();
        assert_eq!(
            righe,
            vec![
                "const one = 1;".to_string(),
                "const two = 2;".to_string(),
                "const three = 3;".to_string()
            ]
        );
    }

    #[test]
    fn righe_aggiunte_reads_i_prefix_and_skips_dev_null() {
        let patch = "--- c/x.md\n+++ i/x.md\n+line\n--- c/y.md\n+++ /dev/null\n+ghost";
        let per_file = righe_aggiunte(patch);
        let righe = per_file.get("x.md").unwrap();
        assert_eq!(righe, &["line".to_string()]);
    }

    #[test]
    fn esito_del_patch_quota() {
        assert_eq!(esito_del_patch(PATCH, &leggi).esito, "fuso");
        assert_eq!(esito_del_patch(PATCH, &leggi).righe, 3);
        assert_eq!(esito_del_patch("", &leggi).esito, "senza_righe");
        let parziale = esito_del_patch(PATCH, &|_| {
            Some("const one = 1;\nconst two = 2;\nnothing\n".to_string())
        });
        assert_eq!(parziale.esito, "ritoccato");
        let svuoto = esito_del_patch(PATCH, &|_| Some("something else".to_string()));
        assert_eq!(svuoto.esito, "rifatto");
        let mancante = esito_del_patch(PATCH, &|_| None);
        assert_eq!(mancante.esito, "non_fuso");
    }

    #[test]
    fn cartella_del_lavoro_picks_newest_not_after_date() {
        let voce = json!({"giro": "giro-aud2", "data": "1970-01-01T00:00:02.000Z"});
        let cartelle = vec![
            "giro-aud2-1000".to_string(),
            "giro-aud2-1500".to_string(),
            "giro-aud2-3000".to_string(),
            "giro-aud22-1900".to_string(),
        ];
        assert_eq!(
            cartella_del_lavoro(&voce, &cartelle),
            Some("giro-aud2-1500".to_string())
        );
        assert_eq!(
            cartella_del_lavoro(
                &json!({"giro": "x", "data": "2000-01-01T00:00:00Z"}),
                &["giro-y-1".to_string()]
            ),
            None
        );
    }

    #[test]
    fn collega_esiti_fills_esito_auto_without_verdict() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("giro-g-1000")).unwrap();
        std::fs::write(dir.path().join("giro-g-1000/ruolo.patch"), PATCH).unwrap();
        let base = json!({
            "giro": "giro-g",
            "lavoro": "ruolo",
            "applicato": true,
            "verdetto": null,
            "data": "2026-12-18T00:00:00.000Z"
        });
        let storico = json!({"versione": 1, "lavori": [base]});
        let (nuovo, cambiati) = collega_esiti(
            &storico,
            &ContestoEsiti {
                cartella_cache: dir.path().to_path_buf(),
                cartelle: vec!["giro-g-1000".to_string()],
                leggi_file: leggi_esiti,
                adesso: Some(crate::provider::parse_iso_ms("2026-12-20T12:00:00Z").unwrap()),
                minimo_ms: 24 * 3600 * 1000,
            },
        );
        assert_eq!(cambiati, 1);
        let voce = &nuovo["lavori"][0];
        assert_eq!(voce["esitoAuto"]["esito"], "fuso");
        assert!(voce["verdetto"].is_null());

        let recente = json!({
            "giro": "giro-g",
            "lavoro": "ruolo",
            "applicato": true,
            "verdetto": null,
            "data": "2026-12-20T11:00:00.000Z",
            "cartella": "giro-g-1000"
        });
        let (_nuovo, cambiati) = collega_esiti(
            &json!({"versione": 1, "lavori": [recente]}),
            &ContestoEsiti {
                cartella_cache: dir.path().to_path_buf(),
                cartelle: vec![],
                leggi_file: leggi_esiti,
                adesso: Some(crate::provider::parse_iso_ms("2026-12-20T12:00:00Z").unwrap()),
                minimo_ms: 24 * 3600 * 1000,
            },
        );
        assert_eq!(cambiati, 0);
    }

    #[test]
    fn riepilogo_esiti_counts() {
        let storico = json!({"versione": 1, "lavori": [
            {"esitoAuto": "fuso"},
            {"esitoAuto": "fuso"},
            {"esitoAuto": "ritoccato"},
            {"verdetto": "rifatto"}
        ]});
        let conto = riepilogo_esiti(&storico);
        assert_eq!(conto, json!({"fuso": 2, "ritoccato": 1}));
    }
}
