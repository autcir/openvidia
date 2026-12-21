//! Native port of the limits module (`limiti.mjs`): file of measured limits
//! and the table. The measurement loop needs an injectable executor and
//! arrives with the process slice.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::paths::cache_dir;

pub fn percorso_limiti() -> PathBuf {
    cache_dir().join("limiti.json")
}

/// Reads the limits file, or an empty one when missing or broken.
pub fn leggi_limiti(percorso: &Path) -> Value {
    if let Ok(text) = std::fs::read_to_string(percorso)
        && let Ok(dati) = serde_json::from_str::<Value>(&text)
        && dati.is_object()
        && dati.get("modelli").map(Value::is_object).unwrap_or(false)
    {
        return dati;
    }
    json!({"versione": 1, "modelli": {}})
}

/// Atomic write of the limits file.
pub fn scrivi_limiti(percorso: &Path, limiti: &Value) -> Result<(), String> {
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let text = serde_json::to_string_pretty(limiti).map_err(|e| e.to_string())?;
    let tmp = percorso.with_extension(format!(
        "tmp-{}-{}",
        std::process::id(),
        crate::paths::now_unix()
    ));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, percorso).map_err(|e| e.to_string())
}

/// One line per model: `LIMITE dopo N chiamate[, riparte HH:MM UTC]`,
/// `rotto: <errore>` or `nessun limite in N chiamate`.
pub fn tabula_limiti(limiti: &Value) -> String {
    let Some(modelli) = limiti.get("modelli").and_then(Value::as_object) else {
        return "Nessun limite misurato. Lancia: teamswarm --limiti".to_string();
    };
    if modelli.is_empty() {
        return "Nessun limite misurato. Lancia: teamswarm --limiti".to_string();
    }
    let mut righe: Vec<String> = Vec::new();
    for (nome, v) in modelli {
        let stato = if v.get("colpito").and_then(Value::as_bool) == Some(true) {
            let mut riga = format!(
                "LIMITE dopo {} chiamate",
                v.get("chiamateOk").and_then(Value::as_u64).unwrap_or(0)
            );
            if let Some(riparte) = v.get("riprovaDopo").and_then(Value::as_str) {
                riga.push_str(&format!(
                    ", riparte {} UTC",
                    riparte
                        .chars()
                        .take(16)
                        .collect::<String>()
                        .replace('T', " ")
                ));
            }
            riga
        } else if v.get("rotto").and_then(Value::as_bool) == Some(true) {
            format!(
                "rotto: {}",
                v.get("errore").and_then(Value::as_str).unwrap_or("")
            )
        } else {
            format!(
                "nessun limite in {} chiamate",
                v.get("chiamateOk").and_then(Value::as_u64).unwrap_or(0)
            )
        };
        righe.push(format!(
            "{:<46} {:>5}s  {}",
            nome,
            v.get("secondiMedi").and_then(Value::as_f64).unwrap_or(0.0) as i64,
            stato
        ));
    }
    righe.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leggi_limiti_tolerates_missing_and_broken_files() {
        let dir = tempfile::tempdir().unwrap();
        let vuoto = json!({"versione": 1, "modelli": {}});
        assert_eq!(leggi_limiti(&dir.path().join("manca.json")), vuoto);
        let rotto = dir.path().join("rotto.json");
        std::fs::write(&rotto, "{non json").unwrap();
        assert_eq!(leggi_limiti(&rotto), vuoto);
    }

    #[test]
    fn tabula_limiti_describes_limit_with_restart() {
        let limiti = json!({"versione": 1, "modelli": {
            "a": {"colpito": true, "chiamateOk": 4, "secondiMedi": 2.5, "errore": "", "riprovaDopo": "2026-12-13T00:01:00.000Z"},
            "b": {"colpito": false, "rotto": true, "chiamateOk": 0, "secondiMedi": 0.0, "errore": "Model is unavailable."},
            "c": {"colpito": false, "rotto": false, "chiamateOk": 6, "secondiMedi": 1.0, "errore": ""}
        }});
        let testo = tabula_limiti(&limiti);
        assert!(testo.contains("LIMITE dopo 4 chiamate, riparte 2026-12-13 00:01 UTC"));
        assert!(testo.contains("rotto: Model is unavailable."));
        assert!(testo.contains("nessun limite in 6 chiamate"));
    }

    #[test]
    fn tabula_limiti_without_data() {
        assert_eq!(
            tabula_limiti(&json!({"versione": 1, "modelli": {}})),
            "Nessun limite misurato. Lancia: teamswarm --limiti"
        );
    }
}
