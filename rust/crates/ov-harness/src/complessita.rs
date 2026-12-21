//! What kind of work an order is and how hard it is, read from the mandate.
//! Pure: no network, no clock. Chooses the bench role and therefore the model.

use serde_json::{Value, json};

pub const LIVELLI: [&str; 4] = ["banale", "semplice", "media", "difficile"];

fn contiene_parola(testo: &str, parola: &str) -> bool {
    testo.contains(parola)
}

fn segni_difficili(corpo: &str) -> usize {
    let low = corpo.to_lowercase();
    let gruppi: [&[&str]; 7] = [
        &[
            "algorithm",
            "algoritm",
            "topolog",
            "graph",
            "grafo",
            "parser",
            "parsing",
            "tokeniz",
            "state machine",
            "automa",
        ],
        &[
            "concurren",
            "concorren",
            "race condition",
            "deadlock",
            "mutex",
            "atomic",
            "async iterator",
            "backpressure",
        ],
        &[
            "refactor",
            "rifattoriz",
            "migrat",
            "migrazion",
            "rewrite",
            "riscrivi",
        ],
        &[
            "crypto",
            "cripto",
            "auth",
            "autentic",
            "autorizz",
            "permission",
            "permessi",
            "sanitiz",
            "injection",
            "xss",
            "csrf",
        ],
        &[
            "optimi",
            "optimis",
            "optimiz",
            "ottimizz",
            "performance",
            "memory leak",
            "cache",
            "lru",
            "invalidat",
        ],
        &[
            "idempoten",
            "transaction",
            "transazion",
            "rollback",
            "consisten",
        ],
        &["edge case", "casi limite", "invarian"],
    ];
    gruppi
        .iter()
        .filter(|parole| parole.iter().any(|p| contiene_parola(&low, p)))
        .count()
}

fn revisione(corpo: &str) -> bool {
    let low = corpo.to_lowercase();
    low.contains("review")
        || low.contains("revisione")
        || low.contains("audit")
        || low.contains("code review")
        || low.contains("find the defect")
        || low.contains("find the bug")
        || low.contains("find defects")
        || low.contains("find bugs")
        || low.contains("trova i difetti")
        || low.contains("trova difetti")
        || low.contains("trova i bug")
        || low.contains("trova bug")
}

fn testo_ordine(corpo: &str) -> bool {
    let low = corpo.to_lowercase();
    let parole = [
        "translate",
        "traduc",
        "traduzione",
        "riassum",
        "summar",
        "handoff",
        "changelog",
        "readme",
        "copywriting",
    ];
    if parole.iter().any(|p| low.contains(p)) {
        return true;
    }
    let azioni = ["write ", "scrivi ", "riscrivi "];
    let oggetti = [
        "post",
        "article",
        "articolo",
        "text",
        "testo",
        "copy",
        "email",
        "doc",
        "documento",
    ];
    azioni.iter().any(|a| low.contains(a)) && oggetti.iter().any(|o| low.contains(o))
}

fn file_testo(file: &str) -> bool {
    let low = file.to_lowercase();
    if [".md", ".mdx", ".txt", ".rst"]
        .iter()
        .any(|ext| low.ends_with(ext))
    {
        return true;
    }
    let segmenti: Vec<&str> = file.split('/').collect();
    for (i, s) in segmenti.iter().enumerate() {
        if i + 1 < segmenti.len()
            && (*s == "i18n" || *s == "locale" || *s == "locales" || *s == "messages")
        {
            return true;
        }
    }
    false
}

fn file_scena(file: &str) -> bool {
    let low = file.to_lowercase();
    if low.ends_with(".glsl") || low.ends_with(".vert") || low.ends_with(".frag") {
        return true;
    }
    let segmenti: Vec<&str> = low.split('/').collect();
    for (i, s) in segmenti.iter().enumerate() {
        if (*s == "renderer3d" || *s == "three") && i + 1 < segmenti.len() {
            return true;
        }
        if (s.starts_with("scena") || s.starts_with("shader"))
            && i + 1 == segmenti.len()
            && (s.ends_with(".ts")
                || s.ends_with(".tsx")
                || s.ends_with(".js")
                || s.ends_with(".jsx"))
        {
            return true;
        }
    }
    false
}

fn fmt_numero(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// Classify a mandate. Input `{ file, corpo, righe }` and allowed minutes.
/// Output `{ dominio, livello (1-4), nome, motivi, ruolo }`.
pub fn classifica_complessita(mandato: &Value, minuti: f64) -> Value {
    let file: Vec<String> = mandato
        .get("file")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let corpo = mandato
        .get("corpo")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let mut motivi: Vec<String> = Vec::new();

    let mut dominio = "codice";
    if file.iter().any(|f| f.to_lowercase().ends_with(".sculta")) {
        dominio = "3d";
    } else if file.iter().any(|f| file_scena(f)) {
        dominio = "scena";
    } else if revisione(&corpo) && !file.iter().any(|f| !f.to_lowercase().ends_with(".md")) {
        dominio = "revisione";
    } else if !file.is_empty() && file.iter().all(|f| file_testo(f)) {
        dominio = if revisione(&corpo) {
            "revisione"
        } else {
            "testo"
        };
    } else if file.is_empty() && testo_ordine(&corpo) {
        dominio = "testo";
    }

    let mut punti: i64 = 0;
    if file.len() >= 2 {
        punti += 1;
        motivi.push(format!("{} file", file.len()));
    }
    if file.len() >= 4 {
        punti += 1;
        motivi.push("molti file".into());
    }
    let passi = corpo
        .lines()
        .filter(|r| {
            let t = r.trim_start();
            let mut it = t.chars();
            let Some(_) = it.next().filter(|c| c.is_ascii_digit()) else {
                return false;
            };
            // digits then ". " at start; port of /^\s*\d+\.\s/
            let mut seen_dot = false;
            for c in it {
                if c.is_ascii_digit() {
                    continue;
                }
                if c == '.' {
                    seen_dot = true;
                    continue;
                }
                if seen_dot && c.is_whitespace() {
                    return true;
                }
                return false;
            }
            false
        })
        .count() as i64;
    if passi >= 5 {
        punti += 1;
        motivi.push(format!("{passi} passi"));
    }
    if corpo.chars().count() > 6000 {
        punti += 1;
        motivi.push("ordine lungo".into());
    }
    let difficili = segni_difficili(&corpo);
    if difficili > 0 {
        punti += std::cmp::min(2, difficili as i64);
        motivi.push(format!("{difficili} segni di logica difficile"));
    }
    if minuti >= 30.0 {
        punti += 1;
        motivi.push(format!("{} minuti", fmt_numero(minuti)));
    }
    let righe = mandato.get("righe").and_then(Value::as_f64).unwrap_or(0.0);
    if righe >= 800.0 {
        punti += 1;
        motivi.push(format!("file di {} righe", fmt_numero(righe)));
    }

    let livello = if punti <= 0 {
        1
    } else if punti == 1 {
        2
    } else if punti <= 3 {
        3
    } else {
        4
    };
    json!({
        "dominio": dominio,
        "livello": livello,
        "nome": LIVELLI[(livello - 1) as usize],
        "motivi": motivi,
        "ruolo": ruolo_per(dominio, livello, file.len(), minuti)
    })
}

/// From domain and level to the bench role: hard work needs a hard-work model.
pub fn ruolo_per(dominio: &str, livello: i64, n_file: usize, minuti: f64) -> String {
    if matches!(dominio, "3d" | "scena" | "revisione" | "testo") {
        return dominio.to_string();
    }
    if n_file >= 3 || minuti >= 30.0 {
        return "agente".into();
    }
    if livello >= 3 {
        "difficile".into()
    } else {
        "file".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(m: Value, minuti: f64) -> Value {
        classifica_complessita(&m, minuti)
    }

    #[test]
    fn ritocco_a_un_file_e_banale_e_va_al_ruolo_file() {
        let r = c(
            json!({"file": ["src/App.tsx"], "corpo": "1. Change the colour of the button.\nCHECK: tsc passes"}),
            0.0,
        );
        assert_eq!(r["dominio"], json!("codice"));
        assert_eq!(r["livello"], json!(1));
        assert_eq!(r["ruolo"], json!("file"));
    }

    #[test]
    fn logica_dura_in_un_file_solo_va_a_difficile() {
        let r = c(
            json!({"file": ["src/cache.ts"], "corpo": "Implement an LRU cache with ttl eviction and handle the edge cases around concurrency"}),
            0.0,
        );
        assert!(r["livello"].as_i64().unwrap() >= 3);
        assert_eq!(r["ruolo"], json!("difficile"));
        let motivi = r["motivi"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(motivi.contains("logica difficile"));
    }

    #[test]
    fn tre_file_o_mezz_ora_e_lavoro_da_agente() {
        assert_eq!(
            c(
                json!({"file": ["a.ts", "b.ts", "c.ts"], "corpo": "rename"}),
                0.0
            )["ruolo"],
            json!("agente")
        );
        assert_eq!(
            c(json!({"file": ["a.ts"], "corpo": "rename"}), 45.0)["ruolo"],
            json!("agente")
        );
    }

    #[test]
    fn documenti_testo_o_revisione_se_chiede_di_cercare_difetti() {
        assert_eq!(
            c(
                json!({"file": ["docs/handoff.md"], "corpo": "Write the handoff"}),
                0.0
            )["dominio"],
            json!("testo")
        );
        assert_eq!(
            c(
                json!({"file": ["docs/handoff.md"], "corpo": "Write the handoff"}),
                0.0
            )["ruolo"],
            json!("testo")
        );
        assert_eq!(
            c(
                json!({"file": ["src/i18n/en.json"], "corpo": "Translate the new strings"}),
                0.0
            )["dominio"],
            json!("testo")
        );
        assert_eq!(
            c(
                json!({"file": ["docs/audit.md"], "corpo": "Code review: find the defects"}),
                0.0
            )["dominio"],
            json!("revisione")
        );
    }

    #[test]
    fn ordine_senza_file_che_chiede_un_testo_e_lavoro_di_testo() {
        let r = c(
            json!({"file": [], "corpo": "Scrivi un post per il blog"}),
            0.0,
        );
        assert_eq!(r["dominio"], json!("testo"));
    }

    #[test]
    fn scena_e_3d_dai_percorsi() {
        assert_eq!(
            c(
                json!({"file": ["src/renderer3d/campus-scena.ts"], "corpo": "fix"}),
                0.0
            )["ruolo"],
            json!("scena")
        );
        assert_eq!(
            c(json!({"file": ["x/scrivania.sculta"], "corpo": "fix"}), 0.0)["ruolo"],
            json!("3d")
        );
    }

    #[test]
    fn piu_segni_si_sommano_fino_al_livello_massimo() {
        let r = c(
            json!({
                "file": ["a.ts", "b.ts"],
                "righe": 1200,
                "corpo": "1. a\n2. b\n3. c\n4. d\n5. e\nRefactor the auth module, migrate the cache, optimise the parser."
            }),
            40.0,
        );
        assert_eq!(r["livello"], json!(4));
        assert_eq!(r["nome"], json!("difficile"));
    }

    #[test]
    fn ruolo_per_e_puro_e_coerente() {
        assert_eq!(ruolo_per("codice", 1, 0, 0.0), "file");
        assert_eq!(ruolo_per("codice", 3, 0, 0.0), "difficile");
        assert_eq!(ruolo_per("codice", 4, 3, 0.0), "agente");
        assert_eq!(ruolo_per("testo", 4, 0, 0.0), "testo");
    }
}
