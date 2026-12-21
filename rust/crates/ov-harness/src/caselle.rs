//! Roadmap checkboxes: `- [ ] A1 text` under `## ...` headings. Pure:
//! reads the entries and ticks one only with written proof.

use serde_json::{Value, json};

fn parse_riga(riga: &str) -> Option<(char, String, String)> {
    let rest = riga.strip_prefix("- [")?;
    let mut chars = rest.chars();
    let segno = chars.next()?;
    if segno != ' ' && segno != 'x' {
        return None;
    }
    let rest = chars.as_str().strip_prefix("] ")?;
    let (id, cosa) = rest.split_once(' ')?;

    let mut id_chars = id.chars();
    let primo = id_chars.next()?;
    if !primo.is_ascii_uppercase() {
        return None;
    }
    let cifre = id_chars.as_str();
    if cifre.is_empty() || !cifre.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((segno, id.to_string(), cosa.to_string()))
}

/// Entries in the same shape as the table reader: `stato` is `fatto` or `da fare`.
pub fn leggi_caselle(testo: &str) -> Vec<Value> {
    let mut voci = Vec::new();
    let mut tappa = String::new();
    for riga in testo.split('\n') {
        if let Some(rest) = riga.strip_prefix("##") {
            let trimmed = rest.trim_start();
            if rest.starts_with(char::is_whitespace) && !trimmed.is_empty() {
                tappa = trimmed.trim().to_string();
                continue;
            }
        }
        if let Some((segno, id, cosa)) = parse_riga(riga) {
            voci.push(json!({
                "id": id,
                "cosa": cosa.trim(),
                "chi": "",
                "quando": "",
                "stato": if segno == 'x' { "fatto" } else { "da fare" },
                "tappa": tappa
            }));
        }
    }
    voci
}

/// Tick checkbox `id` and append the proof to the line. Rejects empty proof,
/// missing entry or an already ticked one.
pub fn spunta_casella(testo: &str, id: &str, prova: &str) -> Result<String, String> {
    let scritta = prova.split_whitespace().collect::<Vec<_>>().join(" ");
    if scritta.is_empty() {
        return Err(format!(
            "{id}: serve una prova scritta per spuntare la casella"
        ));
    }
    let mut righe: Vec<String> = testo.split('\n').map(str::to_string).collect();
    let indice = righe
        .iter()
        .position(|r| parse_riga(r).map(|x| x.1 == id).unwrap_or(false))
        .ok_or_else(|| format!("{id}: la voce non è nella roadmap"))?;
    let (segno, _, cosa) =
        parse_riga(&righe[indice]).ok_or_else(|| format!("{id}: la voce non è nella roadmap"))?;
    if segno == 'x' {
        return Err(format!("{id}: la casella è già spuntata"));
    }
    righe[indice] = format!("- [x] {id} {cosa} Prova: {scritta}");
    Ok(righe.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TESTO: &str = "# Roadmap\n## A. Rilascio\n- [x] A1 Valori letti. Prova: left 28, right 20.\n- [ ] A5 Gate pieno su soliso.\n## J. Squadra\n- [ ] J1 Cancello di progetto.\ntesto libero";

    #[test]
    fn legge_id_testo_stato_e_tappa() {
        let voci = leggi_caselle(TESTO);
        let coppie: Vec<(String, String, String)> = voci
            .iter()
            .map(|v| {
                (
                    v["id"].as_str().unwrap_or("").to_string(),
                    v["stato"].as_str().unwrap_or("").to_string(),
                    v["tappa"].as_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        assert_eq!(
            coppie,
            vec![
                ("A1".into(), "fatto".into(), "A. Rilascio".into()),
                ("A5".into(), "da fare".into(), "A. Rilascio".into()),
                ("J1".into(), "da fare".into(), "J. Squadra".into()),
            ]
        );
        assert_eq!(voci[1]["cosa"], json!("Gate pieno su soliso."));
    }

    #[test]
    fn ignora_righe_che_non_sono_caselle_valide() {
        let voci = leggi_caselle("- [ ] senza codice\n- [x] a1 minuscolo\n* [ ] A1 altro elenco");
        assert!(voci.is_empty());
    }

    #[test]
    fn spunta_e_scrive_la_prova_in_coda() {
        let nuovo = spunta_casella(TESTO, "A5", "gate verde, 6217 passati").unwrap();
        assert!(nuovo.contains("- [x] A5 Gate pieno su soliso. Prova: gate verde, 6217 passati"));
        assert!(nuovo.contains("- [ ] J1 Cancello di progetto."));
    }

    #[test]
    fn rifiuta_prova_vuota_voce_assente_e_gia_spuntata() {
        assert!(
            spunta_casella(TESTO, "A5", "  ")
                .unwrap_err()
                .contains("prova")
        );
        assert!(
            spunta_casella(TESTO, "Z9", "x")
                .unwrap_err()
                .contains("non è nella roadmap")
        );
        assert!(
            spunta_casella(TESTO, "A1", "x")
                .unwrap_err()
                .contains("già spuntata")
        );
    }

    #[test]
    fn tiene_la_prova_su_una_riga_sola() {
        let nuovo = spunta_casella(TESTO, "J1", "riga uno\nriga due").unwrap();
        assert!(nuovo.contains("Prova: riga uno riga due"));
    }
}
