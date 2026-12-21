//! Draft an order file (`--bozza`).

fn ruolo_valido(ruolo: &str) -> bool {
    let mut chars = ruolo.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub fn bozza_ordine(
    ruolo: &str,
    file: &[String],
    leggi: &[String],
    scopo: &str,
) -> Result<String, String> {
    if !ruolo_valido(ruolo) {
        return Err("ruolo non valido".into());
    }
    if file.is_empty() || file.iter().any(|f| f.contains("..") || f.starts_with('/')) {
        return Err("file non validi".into());
    }
    let mut righe: Vec<String> = vec![
        "---".into(),
        "modello: auto".into(),
        "tipo: file".into(),
        "file:".into(),
    ];
    for f in file {
        righe.push(format!("  - {f}"));
    }
    if !leggi.is_empty() {
        righe.push("leggi:".into());
        for l in leggi {
            righe.push(format!("  - {l}"));
        }
    }
    righe.push("---".into());
    righe.push(format!(
        "GOAL: {}",
        if scopo.is_empty() {
            "DA SCRIVERE"
        } else {
            scopo
        }
    ));
    righe.push(String::new());
    righe.push("1. DA SCRIVERE".into());
    righe.push(String::new());
    righe.push("CHECK:".into());
    righe.push(format!("- the only files touched are {}", file.join(", ")));
    Ok(format!("{}\n", righe.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn con_un_file_e_senza_leggi_restituisce_ordine_intero() {
        let testo = bozza_ordine("bozza", &["bozza.mjs".into()], &[], "scrivere la bozza").unwrap();
        assert_eq!(
            testo,
            "---\nmodello: auto\ntipo: file\nfile:\n  - bozza.mjs\n---\nGOAL: scrivere la bozza\n\n1. DA SCRIVERE\n\nCHECK:\n- the only files touched are bozza.mjs\n"
        );
    }

    #[test]
    fn senza_scopo_scrive_da_scrivere_e_con_leggi_aggiunge_il_blocco() {
        let testo = bozza_ordine(
            "revisore",
            &["revisore.mjs".into(), "gabbia.mjs".into()],
            &["regole.md".into()],
            "",
        )
        .unwrap();
        assert_eq!(
            testo,
            "---\nmodello: auto\ntipo: file\nfile:\n  - revisore.mjs\n  - gabbia.mjs\nleggi:\n  - regole.md\n---\nGOAL: DA SCRIVERE\n\n1. DA SCRIVERE\n\nCHECK:\n- the only files touched are revisore.mjs, gabbia.mjs\n"
        );
    }

    #[test]
    fn ruolo_non_valido_da_errore() {
        assert!(bozza_ordine("Bo", &["a.mjs".into()], &[], "").is_err());
        assert!(bozza_ordine("", &["a.mjs".into()], &[], "").is_err());
    }

    #[test]
    fn file_vuoto_con_punti_o_assoluto_da_errore() {
        assert!(bozza_ordine("bozza", &[], &[], "").is_err());
        assert!(bozza_ordine("bozza", &["../a.mjs".into()], &[], "").is_err());
        assert!(bozza_ordine("bozza", &["/a.mjs".into()], &[], "").is_err());
    }
}
