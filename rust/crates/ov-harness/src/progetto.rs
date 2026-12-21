//! Project level: the same plugin serves several projects, each with rules,
//! memory and vertical roles. The project folder wins over the shared one.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::nomi::cartelle_progetto;

pub const RIGHE_REGOLE: usize = 120;
pub const RIGHE_MEMORIA: usize = 60;

fn leggi_testo(percorso: &Path) -> String {
    match std::fs::read_to_string(percorso) {
        Ok(t) => t.trim().to_string(),
        Err(_) => String::new(),
    }
}

fn ultime(testo: &str, n: usize) -> String {
    let righe: Vec<&str> = testo.split('\n').filter(|r| !r.trim().is_empty()).collect();
    let inizio = righe.len().saturating_sub(n);
    righe[inizio..].join("\n")
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ruolo {
    pub nome: String,
    pub modello: Option<String>,
    pub tipo: Option<String>,
    pub claude: Option<String>,
    pub leggi: Vec<String>,
    pub file: Vec<String>,
    pub skills: Vec<String>,
    pub persona: String,
}

fn valore(testa: &str, k: &str) -> Option<String> {
    for riga in testa.split('\n') {
        if let Some(rest) = riga.strip_prefix(&format!("{k}:")) {
            let v = rest.trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn lista(testa: &str, k: &str) -> Vec<String> {
    valore(testa, k)
        .unwrap_or_default()
        .split(',')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect()
}

/// One role: optional header (`modello`, `tipo`, `leggi`, `file`) and persona.
pub fn leggi_ruolo(nome: &str, testo: &str) -> Ruolo {
    let mut testa = "";
    let mut persona = testo;
    if let Some(rest) = testo.strip_prefix("---\n")
        && let Some(pos) = rest.find("\n---\n")
    {
        testa = &rest[..pos];
        persona = &rest[pos + 5..];
    }
    Ruolo {
        nome: nome.to_string(),
        modello: valore(testa, "modello"),
        tipo: valore(testa, "tipo"),
        claude: valore(testa, "claude"),
        leggi: lista(testa, "leggi"),
        file: lista(testa, "file"),
        skills: lista(testa, "skills"),
        persona: persona.trim().to_string(),
    }
}

fn ruoli_in(cartella: &Path, nome: &str) -> Vec<Ruolo> {
    let dir = cartella.join(nome);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md"))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|p| {
            let stem = p.file_stem()?.to_str()?;
            let testo = leggi_testo(p);
            Some(leggi_ruolo(stem, &testo))
        })
        .collect()
}

fn brains_da_cartelle(cartelle: &[PathBuf]) -> (String, BTreeMap<String, String>) {
    let mut squadra = String::new();
    let mut ruoli = BTreeMap::new();
    for cartella in cartelle {
        let condiviso = leggi_testo(&cartella.join("brain").join("squadra.md"));
        if !condiviso.is_empty() {
            squadra = condiviso;
        }
        let dir = cartella.join("brain").join("agenti");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md"))
            .collect();
        files.sort();
        for p in files {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                let testo = leggi_testo(&p);
                if !testo.is_empty() {
                    ruoli.insert(stem.to_string(), testo);
                }
            }
        }
    }
    (squadra, ruoli)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progetto {
    pub regole: String,
    pub memoria: String,
    pub ruoli: BTreeMap<String, Ruolo>,
    pub brain_squadra: Option<String>,
    pub brain_ruoli: BTreeMap<String, String>,
    pub catalogo: BTreeMap<String, Ruolo>,
}

impl Progetto {
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("regole".into(), json!(self.regole));
        m.insert("memoria".into(), json!(self.memoria));
        let ruoli: Map<String, Value> = self
            .ruoli
            .iter()
            .map(|(k, r)| (k.clone(), ruolo_json(r)))
            .collect();
        m.insert("ruoli".into(), Value::Object(ruoli));
        if let Some(b) = &self.brain_squadra {
            m.insert("brainSquadra".into(), json!(b));
        }
        if !self.brain_ruoli.is_empty() {
            m.insert("brainRuoli".into(), json!(self.brain_ruoli));
        }
        if !self.catalogo.is_empty() {
            let cat: Map<String, Value> = self
                .catalogo
                .iter()
                .map(|(k, r)| (k.clone(), ruolo_json(r)))
                .collect();
            m.insert("catalogo".into(), Value::Object(cat));
        }
        Value::Object(m)
    }
}

fn ruolo_json(r: &Ruolo) -> Value {
    json!({
        "nome": r.nome,
        "modello": r.modello,
        "tipo": r.tipo,
        "claude": r.claude,
        "leggi": r.leggi,
        "file": r.file,
        "skills": r.skills,
        "persona": r.persona
    })
}

/// Rules, memory and roles of the project, on top of the shared ones.
pub fn leggi_progetto(repo: &Path, casa: &Path) -> Progetto {
    let cartelle = cartelle_progetto(repo, casa);
    let regole = cartelle
        .iter()
        .map(|c| leggi_testo(&c.join("progetto.md")))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    let memoria = cartelle
        .iter()
        .map(|c| ultime(&leggi_testo(&c.join("memoria.md")), RIGHE_MEMORIA))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let mut ruoli = BTreeMap::new();
    for c in &cartelle {
        for r in ruoli_in(c, "ruoli") {
            ruoli.insert(r.nome.clone(), r);
        }
    }
    let mut catalogo = BTreeMap::new();
    for r in ruoli_in(&casa.join(".teamswarm"), "catalogo") {
        catalogo.insert(r.nome.clone(), r);
    }
    let (brain_squadra, brain_ruoli) = brains_da_cartelle(&cartelle);
    Progetto {
        regole: regole
            .split('\n')
            .take(RIGHE_REGOLE)
            .collect::<Vec<_>>()
            .join("\n"),
        memoria,
        ruoli,
        brain_squadra: if brain_squadra.is_empty() {
            None
        } else {
            Some(brain_squadra)
        },
        brain_ruoli,
        catalogo,
    }
}

/// A mandate with `base: name` inherits tipo, reads and persona from the role.
pub fn applica_ruolo_base(mandato: &Value, progetto: &Progetto) -> Result<Value, String> {
    let base = mandato
        .get("base")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let Some(base) = base else {
        return Ok(mandato.clone());
    };
    let ruolo = progetto
        .ruoli
        .get(base)
        .or_else(|| progetto.catalogo.get(base));
    let Some(ruolo) = ruolo else {
        let nome = mandato.get("ruolo").and_then(Value::as_str).unwrap_or("");
        return Err(format!(
            "{nome}: il ruolo base «{base}» non esiste (cerca in ~/.teamswarm/ruoli e .teamswarm/ruoli, o nei vecchi .squadra)"
        ));
    };
    let mut out = mandato.as_object().cloned().unwrap_or_default();
    if out.get("tipo").and_then(Value::as_str).is_none()
        && let Some(t) = &ruolo.tipo
    {
        out.insert("tipo".into(), json!(t));
    }
    let mut leggi = ruolo.leggi.clone();
    if let Some(esistenti) = mandato.get("leggi").and_then(Value::as_array) {
        for l in esistenti.iter().filter_map(Value::as_str) {
            if !leggi.iter().any(|x| x == l) {
                leggi.push(l.to_string());
            }
        }
    }
    out.insert("leggi".into(), json!(leggi));
    out.insert("persona".into(), json!(ruolo.persona));
    if !ruolo.skills.is_empty() {
        out.insert("skills".into(), json!(ruolo.skills));
    }
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let base = tempfile::tempdir().unwrap();
        let casa = base.path().join("casa");
        let repo = base.path().join("repo");
        std::fs::create_dir_all(casa.join(".squadra/ruoli")).unwrap();
        std::fs::create_dir_all(repo.join(".squadra/ruoli")).unwrap();
        std::fs::write(casa.join(".squadra/progetto.md"), "REGOLA COMUNE").unwrap();
        std::fs::write(repo.join(".squadra/progetto.md"), "REGOLA DEL PROGETTO").unwrap();
        std::fs::write(casa.join(".squadra/memoria.md"), "lezione comune\n").unwrap();
        let memoria: Vec<String> = (0..80).map(|i| format!("lezione {i}")).collect();
        std::fs::write(repo.join(".squadra/memoria.md"), memoria.join("\n")).unwrap();
        std::fs::write(
            casa.join(".squadra/ruoli/bravo.md"),
            "---\ntipo: file\nleggi: a.ts\n---\nPersona comune",
        )
        .unwrap();
        std::fs::write(
            repo.join(".squadra/ruoli/bravo.md"),
            "---\ntipo: 3d\nleggi: b.ts, c.ts\n---\nPersona del progetto",
        )
        .unwrap();
        (base, casa, repo)
    }

    #[test]
    fn le_regole_si_sommano_il_ruolo_del_progetto_vince() {
        let (_base, casa, repo) = setup();
        let p = leggi_progetto(&repo, &casa);
        assert_eq!(p.regole, "REGOLA COMUNE\n\nREGOLA DEL PROGETTO");
        let bravo = p.ruoli.get("bravo").unwrap();
        assert_eq!(bravo.persona, "Persona del progetto");
        assert_eq!(bravo.tipo.as_deref(), Some("3d"));
    }

    #[test]
    fn della_memoria_restano_le_ultime_60_righe_del_progetto() {
        let (_base, casa, repo) = setup();
        let memoria = leggi_progetto(&repo, &casa).memoria;
        let righe: Vec<&str> = memoria.split('\n').collect();
        assert_eq!(righe.last().copied(), Some("lezione 79"));
        assert!(righe.contains(&"lezione comune"));
        assert!(!righe.contains(&"lezione 0"));
    }

    #[test]
    fn senza_cartelle_squadra_non_cambia_niente() {
        let base = tempfile::tempdir().unwrap();
        let vuoto = leggi_progetto(&base.path().join("altro"), &base.path().join("altra-casa"));
        assert_eq!(vuoto, Progetto::default());
        assert_eq!(
            vuoto.to_json(),
            json!({"regole":"","memoria":"","ruoli":{}})
        );
    }

    #[test]
    fn leggi_ruolo_legge_intestazione_e_persona() {
        let r = leggi_ruolo(
            "x",
            "---\nmodello: auto\nleggi: a.ts, b.ts\nfile: src/*.ts\n---\nSei un operaio.",
        );
        assert_eq!(r.nome, "x");
        assert_eq!(r.modello.as_deref(), Some("auto"));
        assert_eq!(r.leggi, vec!["a.ts", "b.ts"]);
        assert_eq!(r.file, vec!["src/*.ts"]);
        assert_eq!(r.persona, "Sei un operaio.");
    }

    #[test]
    fn base_eredita_tipo_leggi_e_persona_e_ruolo_mancante_da_errore() {
        let (_base, casa, repo) = setup();
        let p = leggi_progetto(&repo, &casa);
        let m = json!({
            "ruolo": "lavoro",
            "modello": "auto",
            "base": "bravo",
            "file": ["src/x.ts"],
            "leggi": ["z.ts"],
            "corpo": "1. Fai.\nCHECK: fatto"
        });
        let a = applica_ruolo_base(&m, &p).unwrap();
        assert_eq!(a["tipo"], json!("3d"));
        assert_eq!(a["leggi"], json!(["b.ts", "c.ts", "z.ts"]));
        assert_eq!(a["persona"], json!("Persona del progetto"));
        let mut mancante = m.clone();
        mancante["base"] = json!("manca");
        assert!(
            applica_ruolo_base(&mancante, &p)
                .unwrap_err()
                .contains("non esiste")
        );
    }
}
