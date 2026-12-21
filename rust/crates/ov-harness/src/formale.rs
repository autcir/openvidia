//! Formal nuclei (`docs/formale/NUCLEI.md`): orders touching a nucleus
//! crate need `PROVA:`, the worker diff must update harness or register, and
//! kani proofs must not be weakened.

use std::path::Path;

use serde_json::{Value, json};

/// Read the `ID | Crate` table; missing file means no nuclei and no rules.
pub fn leggi_nuclei(repo: &Path) -> Vec<Value> {
    let percorso = repo.join("docs").join("formale").join("NUCLEI.md");
    let Ok(testo) = std::fs::read_to_string(&percorso) else {
        return Vec::new();
    };
    let mut id_col: Option<usize> = None;
    let mut crate_col: Option<usize> = None;
    let mut nuclei = Vec::new();
    for riga in testo.split('\n') {
        if !riga.contains('|') {
            continue;
        }
        let trimmed = riga.trim();
        let trimmed = trimmed.strip_prefix('|').unwrap_or(trimmed);
        let trimmed = trimmed.strip_suffix('|').unwrap_or(trimmed);
        let celle: Vec<String> = trimmed
            .split('|')
            .map(|c| {
                let t = c.trim();
                let t = t.strip_prefix('`').unwrap_or(t);
                let t = t.strip_suffix('`').unwrap_or(t);
                t.to_string()
            })
            .collect();
        if id_col.is_none() {
            let i_id = celle.iter().position(|c| c.eq_ignore_ascii_case("id"));
            let i_crate = celle.iter().position(|c| c.eq_ignore_ascii_case("crate"));
            if let (Some(i), Some(c)) = (i_id, i_crate) {
                id_col = Some(i);
                crate_col = Some(c);
            }
            continue;
        }
        let (Some(id_i), Some(crate_i)) = (id_col, crate_col) else {
            continue;
        };
        let separatore = celle.iter().all(|c| c.is_empty() || is_separatore(c));
        if separatore {
            continue;
        }
        if celle.len() <= id_i.max(crate_i) {
            continue;
        }
        let id = &celle[id_i];
        let krate = &celle[crate_i];
        if !id.is_empty() && !krate.is_empty() {
            nuclei.push(json!({"id": id, "crate": krate}));
        }
    }
    nuclei
}

fn is_separatore(c: &str) -> bool {
    let t = c.trim_matches(':');
    t.len() >= 2 && t.chars().all(|ch| ch == '-')
}

struct Blocco {
    file: Option<String>,
    aggiunte: Vec<String>,
    rimosse: Vec<String>,
}

fn blocchi_diff(diff: &str) -> Vec<Blocco> {
    let mut blocchi: Vec<Blocco> = Vec::new();
    let mut corrente: Option<usize> = None;
    let nuovo = || Blocco {
        file: None,
        aggiunte: Vec::new(),
        rimosse: Vec::new(),
    };
    for riga in diff.split('\n') {
        if riga.starts_with("diff --git ") {
            blocchi.push(nuovo());
            corrente = Some(blocchi.len() - 1);
            continue;
        }
        if let Some(rest) = riga.strip_prefix("--- ") {
            let vuoto = match corrente {
                None => true,
                Some(i) => {
                    let c = &blocchi[i];
                    c.file.is_none() && c.aggiunte.is_empty() && c.rimosse.is_empty()
                }
            };
            if vuoto {
                blocchi.push(nuovo());
                corrente = Some(blocchi.len() - 1);
            }
            let p = rest.trim();
            if p != "/dev/null"
                && let Some(i) = corrente
            {
                blocchi[i].file = Some(p.strip_prefix("a/").unwrap_or(p).to_string());
            }
            continue;
        }
        if let Some(rest) = riga.strip_prefix("+++ ") {
            if corrente.is_none() {
                blocchi.push(nuovo());
                corrente = Some(blocchi.len() - 1);
            }
            let p = rest.trim();
            let p = p.strip_prefix("b/").unwrap_or(p);
            if p != "/dev/null"
                && let Some(i) = corrente
            {
                blocchi[i].file = Some(p.to_string());
            }
            continue;
        }
        let Some(i) = corrente else {
            continue;
        };
        if riga.starts_with("@@") {
            continue;
        }
        if let Some(rest) = riga.strip_prefix('+') {
            blocchi[i].aggiunte.push(rest.to_string());
        } else if let Some(rest) = riga.strip_prefix('-') {
            blocchi[i].rimosse.push(rest.to_string());
        }
    }
    blocchi
}

/// Nucleus IDs whose crate is touched by one of the changed files.
pub fn nuclei_toccati(nuclei: &[Value], modificati: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for n in nuclei {
        let krate = n.get("crate").and_then(Value::as_str).unwrap_or("");
        let pref = format!("crates/{krate}/");
        let toccato = modificati
            .iter()
            .any(|f| *f == format!("crates/{krate}") || f.starts_with(&pref));
        if toccato {
            let id = n
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    ids
}

/// Rule (i): a nucleus crate changed without touching harness or register.
pub fn segnali_nuclei(nuclei: &[Value], modificati: &[String]) -> Vec<String> {
    let mut segnali = Vec::new();
    for n in nuclei {
        let krate = n.get("crate").and_then(Value::as_str).unwrap_or("");
        let pref = format!("crates/{krate}/");
        let toccati: Vec<&String> = modificati
            .iter()
            .filter(|f| *f == &format!("crates/{krate}") || f.starts_with(&pref))
            .collect();
        if toccati.is_empty() {
            continue;
        }
        let harness = toccati.iter().any(|f| {
            f.eq_ignore_ascii_case("formal_proofs.rs")
                || f.to_lowercase().ends_with("/formal_proofs.rs")
        });
        let registro = modificati.iter().any(|f| {
            f == "docs/formale/NUCLEI.md"
                || f == &format!("{pref}docs/formale/NUCLEI.md")
                || (f.starts_with(&pref)
                    && (f.to_lowercase().ends_with("/docs/formale/nuclei.md")
                        || f.eq_ignore_ascii_case("docs/formale/NUCLEI.md")))
        });
        if !harness && !registro {
            segnali.push(format!(
                "Hai cambiato un nucleo ({}) senza toccare harness o registro: aggiorna la prova o scrivi BLOCKED:",
                n.get("id").and_then(Value::as_str).unwrap_or("")
            ));
        }
    }
    segnali
}

fn conta_parola(testo: &str, parola: &str) -> usize {
    let bytes = testo.as_bytes();
    let pbytes = parola.as_bytes();
    if pbytes.is_empty() || bytes.len() < pbytes.len() {
        return 0;
    }
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut count = 0;
    let mut i = 0;
    while i + pbytes.len() <= bytes.len() {
        if &bytes[i..i + pbytes.len()] == pbytes {
            let before_ok = i == 0 || !is_word(bytes[i - 1]);
            let after_ok = i + pbytes.len() == bytes.len() || !is_word(bytes[i + pbytes.len()]);
            if before_ok && after_ok {
                count += 1;
                i += pbytes.len();
                continue;
            }
        }
        i += 1;
    }
    count
}

fn numeri_unwind(righe: &[String]) -> Vec<i64> {
    let mut out = Vec::new();
    for riga in righe {
        let mut rest = riga.as_str();
        while let Some(pos) = rest.find("#[") {
            let after = rest[pos + 2..].trim_start();
            if let Some(after) = after.strip_prefix("kani::unwind")
                && let Some(after) = after.trim_start().strip_prefix('(')
            {
                let after = after.trim_start();
                let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !digits.is_empty() {
                    let tail = after[digits.len()..].trim_start();
                    if let Some(tail) = tail.strip_prefix(')')
                        && tail.trim_start().starts_with(']')
                        && let Ok(n) = digits.parse::<i64>()
                    {
                        out.push(n);
                    }
                }
            }
            rest = &rest[pos + 2..];
        }
    }
    out
}

/// Rule (j): weakened kani proof in a unified diff.
pub fn segnali_prova_indebolita(diff: &str) -> Vec<String> {
    let mut segnali = Vec::new();
    for blocco in blocchi_diff(diff) {
        let file = blocco
            .file
            .clone()
            .unwrap_or_else(|| "(file sconosciuto)".into());
        let conta = |righe: &[String], parola: &str| -> usize {
            righe.iter().map(|r| conta_parola(r, parola)).sum()
        };
        let aggiunti = conta(&blocco.aggiunte, "kani::assume");
        let tolti = conta(&blocco.rimosse, "kani::assume");
        if aggiunti > tolti {
            segnali.push(format!(
                "kani::assume aggiunti in {file}: {aggiunti} contro {tolti} tolti"
            ));
        }
        let unwind_tolti = numeri_unwind(&blocco.rimosse);
        let unwind_aggiunti = numeri_unwind(&blocco.aggiunte);
        for a in &unwind_aggiunti {
            if let Some(r) = unwind_tolti.iter().find(|r| a < *r) {
                segnali.push(format!("kani::unwind abbassato in {file}: da {r} a {a}"));
                break;
            }
        }
        let proof_tolti = conta(&blocco.rimosse, "#[kani::proof");
        let proof_aggiunti = conta(&blocco.aggiunte, "#[kani::proof");
        if proof_tolti > proof_aggiunti {
            segnali.push(format!("#[kani::proof] rimosso in {file}"));
        }
    }
    segnali
}

fn prova_valida(corpo: &str) -> bool {
    for riga in corpo.split('\n') {
        let t = riga.trim_start();
        let t = t
            .strip_prefix("- ")
            .or_else(|| t.strip_prefix("* "))
            .unwrap_or(t)
            .trim_start();
        let low = t.to_lowercase();
        if low.starts_with("prova:") {
            let contenuto = t[6..].trim();
            if let Some(idx) = contenuto.find('/') {
                let sinistra = &contenuto[..idx];
                let destra = &contenuto[idx + 1..];
                let spazio_prima = sinistra
                    .chars()
                    .next_back()
                    .map(|c| c.is_whitespace())
                    .unwrap_or(false);
                let spazio_dopo = destra
                    .chars()
                    .next()
                    .map(|c| c.is_whitespace())
                    .unwrap_or(false);
                if !sinistra.trim().is_empty()
                    && !destra.trim().is_empty()
                    && spazio_prima
                    && spazio_dopo
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Does an order touching a nucleus crate carry a valid `PROVA: <comando> / <frase>` line?
pub fn controlla_ordine_nuclei(file: &[String], corpo: &str, nuclei: &[Value]) -> Vec<String> {
    let valida = prova_valida(corpo);
    let mut difetti = Vec::new();
    for n in nuclei {
        let krate = n.get("crate").and_then(Value::as_str).unwrap_or("");
        let pref = format!("crates/{krate}/");
        if !file
            .iter()
            .any(|f| *f == format!("crates/{krate}") || f.starts_with(&pref))
        {
            continue;
        }
        if !valida {
            difetti.push(format!(
                "ordine su un nucleo ({}): manca PROVA: <comando> / <frase da dimostrare>",
                n.get("id").and_then(Value::as_str).unwrap_or("")
            ));
        }
    }
    difetti
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NUCLEI: &str = "# Nuclei formali\n\n| ID | Crate | Frase | unwind | Ipotesi |\n|---|---|---|---|---|\n| VF-001 | nucleo-core | il conto non perde soldi | 4 | importi non negativi |\n| VF-002 | nucleo-cli | il comando esce pulito | 2 | argomenti validi |\n";

    #[test]
    fn legge_la_tabella_id_crate_e_tollera_file_mancante() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join("docs/formale")).unwrap();
        std::fs::write(repo.path().join("docs/formale/NUCLEI.md"), NUCLEI).unwrap();
        assert_eq!(
            leggi_nuclei(repo.path()),
            vec![
                json!({"id": "VF-001", "crate": "nucleo-core"}),
                json!({"id": "VF-002", "crate": "nucleo-cli"})
            ]
        );
        assert!(leggi_nuclei(&repo.path().join("manca")).is_empty());
    }

    #[test]
    fn rifiuta_ordine_su_nucleo_senza_prova_comando_e_frase() {
        let nuclei = vec![
            json!({"id": "VF-001", "crate": "nucleo-core"}),
            json!({"id": "VF-002", "crate": "nucleo-cli"}),
        ];
        let file = vec!["crates/nucleo-core/src/lib.rs".to_string()];
        assert_eq!(
            controlla_ordine_nuclei(&file, "1. Modifica.\nCHECK: ok\n", &nuclei),
            vec!["ordine su un nucleo (VF-001): manca PROVA: <comando> / <frase da dimostrare>"]
        );
        assert_eq!(
            controlla_ordine_nuclei(
                &file,
                "1. Modifica.\nPROVA: cargo kani -p nucleo-core\nCHECK: ok\n",
                &nuclei
            )
            .len(),
            1
        );
        assert!(controlla_ordine_nuclei(
            &file,
            "1. Modifica.\nPROVA: cargo kani -p nucleo-core / il conto non perde soldi\nCHECK: ok\n",
            &nuclei
        )
        .is_empty());
        assert!(
            controlla_ordine_nuclei(&["src/lib.rs".to_string()], "1. x\nCHECK: ok", &nuclei)
                .is_empty()
        );
    }

    #[test]
    fn segnala_crate_di_nucleo_senza_harness_o_registro() {
        let nuclei = vec![json!({"id": "VF-001", "crate": "nucleo-core"})];
        assert_eq!(
            nuclei_toccati(&nuclei, &["crates/nucleo-core/src/lib.rs".into()]),
            vec!["VF-001"]
        );
        assert_eq!(
            segnali_nuclei(&nuclei, &["crates/nucleo-core/src/lib.rs".into()]),
            vec![
                "Hai cambiato un nucleo (VF-001) senza toccare harness o registro: aggiorna la prova o scrivi BLOCKED:"
            ]
        );
        assert!(
            segnali_nuclei(
                &nuclei,
                &[
                    "crates/nucleo-core/src/lib.rs".into(),
                    "crates/nucleo-core/tests/formal_proofs.rs".into()
                ]
            )
            .is_empty()
        );
        assert!(
            segnali_nuclei(
                &nuclei,
                &[
                    "crates/nucleo-core/src/lib.rs".into(),
                    "docs/formale/NUCLEI.md".into()
                ]
            )
            .is_empty()
        );
        assert!(segnali_nuclei(&nuclei, &["src/altro.rs".into()]).is_empty());
    }

    #[test]
    fn richiama_assume_unwind_e_proof_rimosso_senza_falsi_positivi() {
        let con_assume = [
            "diff --git a/crates/nucleo-core/tests/formal_proofs.rs b/crates/nucleo-core/tests/formal_proofs.rs",
            "--- a/crates/nucleo-core/tests/formal_proofs.rs",
            "+++ b/crates/nucleo-core/tests/formal_proofs.rs",
            "@@ -1,2 +1,4 @@",
            "+#[kani::proof]",
            "+fn prova() {",
            "+    kani::assume(x > 0);",
            " }",
        ]
        .join("\n");
        assert!(
            segnali_prova_indebolita(&con_assume)
                .join("; ")
                .contains("kani::assume aggiunti")
        );
        let unwind = [
            "diff --git a/crates/nucleo-core/tests/formal_proofs.rs b/crates/nucleo-core/tests/formal_proofs.rs",
            "--- a/crates/nucleo-core/tests/formal_proofs.rs",
            "+++ b/crates/nucleo-core/tests/formal_proofs.rs",
            "@@ -1,2 +1,2 @@",
            "-#[kani::unwind(4)]",
            "+#[kani::unwind(2)]",
        ]
        .join("\n");
        assert!(
            segnali_prova_indebolita(&unwind)
                .join("; ")
                .contains("unwind abbassato")
        );
        let proof = [
            "diff --git a/crates/nucleo-core/tests/formal_proofs.rs b/crates/nucleo-core/tests/formal_proofs.rs",
            "--- a/crates/nucleo-core/tests/formal_proofs.rs",
            "+++ b/crates/nucleo-core/tests/formal_proofs.rs",
            "@@ -1,3 +1,2 @@",
            "-#[kani::proof]",
            " fn prova() {}",
        ]
        .join("\n");
        assert!(
            segnali_prova_indebolita(&proof)
                .join("; ")
                .contains("proof] rimosso")
        );
        let harness = [
            "diff --git a/crates/nucleo-core/tests/formal_proofs.rs b/crates/nucleo-core/tests/formal_proofs.rs",
            "--- a/crates/nucleo-core/tests/formal_proofs.rs",
            "+++ b/crates/nucleo-core/tests/formal_proofs.rs",
            "@@ -1,2 +1,3 @@",
            " fn prova() {",
            "+    assert!(x > 0);",
            " }",
        ]
        .join("\n");
        assert!(segnali_prova_indebolita(&harness).is_empty());
    }
}
