//! Resume state: which orders of a round were already applied, so an
//! interrupted round resumes without repeating them.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::sha256::sha256_hex;

pub fn impronta_ordine(testo: &str) -> String {
    sha256_hex(testo.as_bytes())
}

pub fn percorso_ripresa(cartella_cache: &Path, repo: &str, giro: &str) -> PathBuf {
    let chiave: String = sha256_hex(format!("{repo}\n{giro}").as_bytes())
        .chars()
        .take(16)
        .collect();
    cartella_cache
        .join("ripresa")
        .join(format!("{chiave}.json"))
}

pub fn leggi_ripresa(percorso: &Path) -> Value {
    let Ok(testo) = std::fs::read_to_string(percorso) else {
        return json!({});
    };
    match serde_json::from_str::<Value>(&testo) {
        Ok(v) if v.is_object() => v,
        _ => json!({}),
    }
}

pub fn segna_fatto(percorso: &Path, ruolo: &str, impronta: &str) -> Result<Value, String> {
    let stato = leggi_ripresa(percorso);
    let mut map = stato.as_object().cloned().unwrap_or_else(Map::new);
    map.insert(ruolo.to_string(), json!(impronta));
    let nuovo = Value::Object(map);
    if let Some(parent) = percorso.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let testo = serde_json::to_string_pretty(&nuovo).map_err(|e| e.to_string())?;
    std::fs::write(percorso, format!("{testo}\n")).map_err(|e| e.to_string())?;
    Ok(nuovo)
}

pub fn gia_fatto(stato: &Value, ruolo: &str, impronta: &str) -> bool {
    stato.get(ruolo).and_then(Value::as_str) == Some(impronta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_mancante_o_rotto_danno_stato_vuoto() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(leggi_ripresa(&base.path().join("manca.json")), json!({}));
        let rotto = base.path().join("rotto.json");
        std::fs::write(&rotto, "{non json").unwrap();
        assert_eq!(leggi_ripresa(&rotto), json!({}));
        std::fs::write(&rotto, "[]").unwrap();
        assert_eq!(leggi_ripresa(&rotto), json!({}));
    }

    #[test]
    fn segna_fatto_tiene_tutti_i_ruoli_e_crea_la_cartella() {
        let base = tempfile::tempdir().unwrap();
        let percorso = percorso_ripresa(&base.path().join("cache"), "repo-prova", "giro-1");
        assert!(percorso.starts_with(base.path().join("cache").join("ripresa")));
        let primo = impronta_ordine("ordine uno");
        let secondo = impronta_ordine("ordine due");
        let dopo_uno = segna_fatto(&percorso, "regia", &primo).unwrap();
        assert_eq!(dopo_uno, json!({"regia": primo}));
        let dopo_due = segna_fatto(&percorso, "scena", &secondo).unwrap();
        assert_eq!(dopo_due, json!({"regia": primo, "scena": secondo}));
        assert_eq!(
            leggi_ripresa(&percorso),
            json!({"regia": primo, "scena": secondo})
        );
    }

    #[test]
    fn gia_fatto_falso_quando_impronta_cambia() {
        let prima = impronta_ordine("ordine");
        let dopo = impronta_ordine("ordine corretto");
        assert_ne!(prima, dopo);
        let stato = json!({"regia": prima});
        assert!(gia_fatto(&stato, "regia", &prima));
        assert!(!gia_fatto(&stato, "regia", &dopo));
        assert!(!gia_fatto(&stato, "scena", &prima));
        assert!(!gia_fatto(&json!({}), "regia", &prima));
    }
}
