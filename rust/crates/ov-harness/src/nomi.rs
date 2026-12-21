//! TeamSwarm names and paths in one place. Legacy `squadra` names keep
//! working as fallback so old projects continue without migration.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::order::quando_matches;

pub const NOME: &str = "teamswarm";
pub const NOME_VECCHIO: &str = "squadra";

pub const CONFIG_DEFAULT_DESCRIZIONE: &str = "a software project";
pub const CONFIG_DEFAULT_GIRI: &str = "docs/squadra";
pub const CONFIG_DEFAULT_ROADMAP: &str = "docs/ROADMAP";

/// `~/.cache/teamswarm`, or `~/.cache/squadra` only when the new one is absent and the old exists.
pub fn cartella_cache(casa: &Path) -> PathBuf {
    let nuova = casa.join(".cache").join(NOME);
    let vecchia = casa.join(".cache").join(NOME_VECCHIO);
    if !nuova.exists() && vecchia.exists() {
        vecchia
    } else {
        nuova
    }
}

/// Rule, memory and role folders from the most general to the most specific.
pub fn cartelle_progetto(repo: &Path, casa: &Path) -> Vec<PathBuf> {
    vec![
        casa.join(format!(".{NOME_VECCHIO}")),
        casa.join(format!(".{NOME}")),
        repo.join(format!(".{NOME_VECCHIO}")),
        repo.join(format!(".{NOME}")),
    ]
}

pub fn config_default() -> Value {
    json!({
        "descrizione": CONFIG_DEFAULT_DESCRIZIONE,
        "giri": CONFIG_DEFAULT_GIRI,
        "roadmap": CONFIG_DEFAULT_ROADMAP,
        "cancello": [],
        "pubblica": Value::Null
    })
}

fn comando(valore: Option<&Value>) -> Option<Vec<String>> {
    let arr = valore?.as_array()?;
    if arr.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for p in arr {
        let s = p.as_str()?;
        if s.is_empty() {
            return None;
        }
        out.push(s.to_string());
    }
    Some(out)
}

/// Minimal validity check for the regex forms allowed in `quando`: rejects
/// unbalanced groups/brackets and trailing backslashes.
fn regex_valida(pattern: &str) -> bool {
    let mut chars = pattern.chars().peekable();
    let mut parentesi = 0i32;
    let mut quadre = false;
    let mut i = 0usize;
    let all: Vec<char> = pattern.chars().collect();
    while let Some(c) = chars.next() {
        i += 1;
        if c == '\\' {
            if i >= all.len() {
                return false;
            }
            chars.next();
            i += 1;
            continue;
        }
        match c {
            '(' => parentesi += 1,
            ')' => {
                parentesi -= 1;
                if parentesi < 0 {
                    return false;
                }
            }
            '[' => quadre = true,
            ']' => quadre = false,
            '*' | '+' | '?' if i == 1 => return false,
            _ => {}
        }
    }
    parentesi == 0 && !quadre && !pattern.is_empty()
}

fn passi_cancello(valore: Option<&Value>) -> Vec<Value> {
    let Some(arr) = valore.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut passi = Vec::new();
    for p in arr {
        let cmd = comando(p.get("comando"));
        let quando_str = p.get("quando").and_then(Value::as_str);
        let quando_ok = quando_str.map(regex_valida).unwrap_or(false);
        let nome = p.get("nome").and_then(Value::as_str).unwrap_or("");
        let (Some(cmd), Some(quando), Some(quando_str)) = (cmd, quando_str, quando_str) else {
            continue;
        };
        if !quando_ok || nome.is_empty() {
            continue;
        }
        let secondi = p
            .get("secondi")
            .and_then(Value::as_i64)
            .filter(|n| *n > 0 && *n <= 3600)
            .unwrap_or(300);
        let primo = cmd.first().map(String::as_str).unwrap_or("");
        let fuori = p.get("fuori").and_then(Value::as_bool) == Some(true)
            && (primo.starts_with('/') || primo.starts_with("{repo}/"))
            && !primo.contains("{copia}")
            && !primo.contains("..");
        let mut voce = serde_json::Map::new();
        voce.insert("nome".into(), json!(nome));
        voce.insert("quando".into(), json!(quando_str));
        voce.insert("comando".into(), json!(cmd));
        voce.insert("secondi".into(), json!(secondi));
        if fuori {
            voce.insert("fuori".into(), json!(true));
        }
        let _ = quando;
        passi.push(Value::Object(voce));
    }
    passi
}

/// `.teamswarm/config.json` (or `.squadra/config.json`) with defaults; a
/// broken file or invalid gate step never stops a round.
pub fn leggi_config(repo: &Path) -> Value {
    let mut letto = serde_json::Map::new();
    for cartella in [format!(".{NOME_VECCHIO}"), format!(".{NOME}")] {
        let percorso = repo.join(cartella).join("config.json");
        if !percorso.exists() {
            continue;
        }
        if let Ok(testo) = std::fs::read_to_string(&percorso)
            && let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&testo)
        {
            for (k, v) in map {
                letto.insert(k, v);
            }
        }
    }
    let testo = |k: &str, base: &str| -> String {
        match letto.get(k).and_then(Value::as_str) {
            Some(s) if !s.trim().is_empty() => s.trim().to_string(),
            _ => base.to_string(),
        }
    };
    let giri = testo("giri", CONFIG_DEFAULT_GIRI)
        .trim_end_matches('/')
        .to_string();
    let roadmap = testo("roadmap", CONFIG_DEFAULT_ROADMAP)
        .trim_end_matches('/')
        .to_string();
    json!({
        "descrizione": testo("descrizione", CONFIG_DEFAULT_DESCRIZIONE),
        "giri": giri,
        "roadmap": roadmap,
        "cancello": passi_cancello(letto.get("cancello")),
        "pubblica": comando(letto.get("pubblica")).map(Value::from).unwrap_or(Value::Null)
    })
}

/// Post and legacy step together.
pub fn cancelli_toccati(config: &Value, files: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    if let Some(passi) = config.get("cancello").and_then(Value::as_array) {
        for passo in passi {
            let quando = passo.get("quando").and_then(Value::as_str).unwrap_or("");
            if files.iter().any(|f| quando_matches(quando, f)) {
                out.push(passo.clone());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn nuova() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn usa_teamswarm_se_non_ce_niente() {
        let casa = nuova();
        assert!(cartella_cache(casa.path()).ends_with(".cache/teamswarm"));
    }

    #[test]
    fn ripiega_su_squadra_se_e_lunica() {
        let casa = nuova();
        std::fs::create_dir_all(casa.path().join(".cache/squadra")).unwrap();
        assert!(cartella_cache(casa.path()).ends_with(".cache/squadra"));
    }

    #[test]
    fn preferisce_teamswarm_quando_esistono_tutte_e_due() {
        let casa = nuova();
        std::fs::create_dir_all(casa.path().join(".cache/squadra")).unwrap();
        std::fs::create_dir_all(casa.path().join(".cache/teamswarm")).unwrap();
        assert!(cartella_cache(casa.path()).ends_with(".cache/teamswarm"));
    }

    #[test]
    fn cartelle_progetto_dalla_piu_generale_alla_piu_specifica() {
        let l = cartelle_progetto(Path::new("/r"), Path::new("/h"));
        let strings: Vec<String> = l.iter().map(|p| p.to_string_lossy().to_string()).collect();
        assert_eq!(
            strings,
            vec![
                "/h/.squadra",
                "/h/.teamswarm",
                "/r/.squadra",
                "/r/.teamswarm"
            ]
        );
    }

    #[test]
    fn senza_file_vale_il_valore_di_base() {
        let repo = nuova();
        assert_eq!(leggi_config(repo.path()), config_default());
        assert_eq!(
            leggi_config(repo.path()),
            json!({
                "descrizione": "a software project",
                "giri": "docs/squadra",
                "roadmap": "docs/ROADMAP",
                "cancello": [],
                "pubblica": null
            })
        );
    }

    #[test]
    fn legge_descrizione_giri_e_roadmap() {
        let repo = nuova();
        std::fs::create_dir_all(repo.path().join(".teamswarm")).unwrap();
        std::fs::write(
            repo.path().join(".teamswarm/config.json"),
            r#"{"descrizione":"il sito Foo (Next.js)","giri":"work/giri/","roadmap":"piano"}"#,
        )
        .unwrap();
        let c = leggi_config(repo.path());
        assert_eq!(c["descrizione"], json!("il sito Foo (Next.js)"));
        assert_eq!(c["giri"], json!("work/giri"));
        assert_eq!(c["roadmap"], json!("piano"));
    }

    #[test]
    fn legge_anche_il_vecchio_squadra() {
        let repo = nuova();
        std::fs::create_dir_all(repo.path().join(".squadra")).unwrap();
        std::fs::write(
            repo.path().join(".squadra/config.json"),
            r#"{"descrizione":"il gioco"}"#,
        )
        .unwrap();
        assert_eq!(leggi_config(repo.path())["descrizione"], json!("il gioco"));
    }

    #[test]
    fn file_rotto_o_valori_vuoti_non_ferma_niente() {
        let repo = nuova();
        std::fs::create_dir_all(repo.path().join(".teamswarm")).unwrap();
        std::fs::write(repo.path().join(".teamswarm/config.json"), "{ non json").unwrap();
        assert_eq!(leggi_config(repo.path()), config_default());
        std::fs::write(
            repo.path().join(".teamswarm/config.json"),
            r#"{"descrizione":"  ","giri":5}"#,
        )
        .unwrap();
        assert_eq!(leggi_config(repo.path()), config_default());
    }

    fn scrivi(repo: &Path, oggetto: Value) {
        std::fs::create_dir_all(repo.join(".teamswarm")).unwrap();
        std::fs::write(repo.join(".teamswarm/config.json"), oggetto.to_string()).unwrap();
    }

    #[test]
    fn legge_i_passi_validi_e_scarta_quelli_scritti_male() {
        let repo = nuova();
        scrivi(
            repo.path(),
            json!({
                "cancello": [
                    {"nome":"rustfmt","quando":"\\.rs$","comando":["rustfmt","--check","{files}"],"secondi":90},
                    {"nome":"senza comando","quando":"\\.rs$"},
                    {"nome":"espressione rotta","quando":"(","comando":["true"]},
                    {"quando":"\\.ts$","comando":["true"]},
                    {"nome":"tempo assurdo","quando":"\\.ts$","comando":["tsc"],"secondi":99999}
                ],
                "pubblica": ["er0s-stato","docs/ROADMAP.md"]
            }),
        );
        let c = leggi_config(repo.path());
        let passi = c["cancello"].as_array().unwrap();
        let coppie: Vec<(String, i64)> = passi
            .iter()
            .map(|p| {
                (
                    p["nome"].as_str().unwrap().to_string(),
                    p["secondi"].as_i64().unwrap(),
                )
            })
            .collect();
        assert_eq!(
            coppie,
            vec![("rustfmt".into(), 90), ("tempo assurdo".into(), 300)]
        );
        let quando = passi[0]["quando"].as_str().unwrap();
        assert!(quando_matches(quando, "src/a.rs"));
        assert_eq!(c["pubblica"], json!(["er0s-stato", "docs/ROADMAP.md"]));
    }

    #[test]
    fn senza_configurazione_niente_passi_ne_pubblicazione() {
        let repo = nuova();
        let c = leggi_config(repo.path());
        assert_eq!(c["cancello"], json!([]));
        assert_eq!(c["pubblica"], Value::Null);
    }
}
