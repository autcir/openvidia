//! Dependency graph between JS/TS files of a project: who imports whom.

use std::collections::{BTreeMap, BTreeSet};

pub fn importazioni(testo: &str) -> Vec<String> {
    let bytes = testo.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let is_word_start =
            i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !is_word_start {
            i += 1;
            continue;
        }
        let rest = &testo[i..];
        let mut keyword_len = 0usize;
        if rest.starts_with("from") {
            keyword_len = 4;
        } else if rest.starts_with("import") {
            keyword_len = 6;
        } else if rest.starts_with("require") {
            keyword_len = 7;
        }
        if keyword_len == 0 {
            i += 1;
            continue;
        }
        let after = &rest[keyword_len..];
        let next_char = after.chars().next();
        let word_ok = next_char
            .map(|c| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(true);
        if !word_ok {
            i += 1;
            continue;
        }
        let keyword = &rest[..keyword_len];
        let mut cursor = after;
        if keyword == "require" {
            cursor = cursor.trim_start();
            if let Some(r) = cursor.strip_prefix('(') {
                cursor = r.trim_start();
            } else {
                i += keyword_len;
                continue;
            }
        } else if keyword == "import" {
            cursor = cursor.trim_start();
            if let Some(r) = cursor.strip_prefix('(') {
                cursor = r.trim_start();
            }
        } else {
            cursor = cursor.trim_start();
        }
        let mut chars = cursor.chars();
        let quote = match chars.next() {
            Some(q @ ('\'' | '"')) => q,
            _ => {
                i += keyword_len;
                continue;
            }
        };
        let after_quote = &cursor[quote.len_utf8()..];
        if let Some(end) = after_quote.find(quote) {
            let path = &after_quote[..end];
            if path.starts_with("./") || path.starts_with("../") {
                out.push(path.to_string());
            }
            i += keyword_len + (after.len() - after_quote.len()) + end + quote.len_utf8();
        } else {
            i += keyword_len;
        }
    }
    out
}

fn normalizza_join(dir: &str, rel: &str) -> String {
    let mut parti: Vec<&str> = Vec::new();
    for segmento in dir.split('/').chain(rel.split('/')) {
        match segmento {
            "" | "." => {}
            ".." => {
                parti.pop();
            }
            altro => parti.push(altro),
        }
    }
    parti.join("/")
}

fn codice(file: &str) -> bool {
    [".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs"]
        .iter()
        .any(|ext| file.ends_with(ext))
}

const CODE_FINALI: [&str; 12] = [
    "",
    ".ts",
    ".tsx",
    ".mjs",
    ".js",
    ".jsx",
    ".cjs",
    ".json",
    "/index.ts",
    "/index.tsx",
    "/index.js",
    "/index.mjs",
];

pub fn costruisci_grafo(
    elenco: &[String],
    leggi: &dyn Fn(&str) -> String,
) -> BTreeMap<String, Vec<String>> {
    let tutti: BTreeSet<&str> = elenco.iter().map(String::as_str).collect();
    let mut grafo: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in elenco {
        if !codice(file) {
            continue;
        }
        let dir = match file.rfind('/') {
            Some(pos) => &file[..pos],
            None => ".",
        };
        let mut usati: BTreeSet<String> = BTreeSet::new();
        for percorso in importazioni(&leggi(file)) {
            let base = normalizza_join(dir, &percorso);
            let mut trovato = None;
            for coda in CODE_FINALI {
                let candidato = format!("{base}{coda}");
                if tutti.contains(candidato.as_str()) {
                    trovato = Some(candidato);
                    break;
                }
            }
            if let Some(t) = trovato
                && t != *file
            {
                usati.insert(t);
            }
        }
        grafo.insert(file.clone(), usati.into_iter().collect());
    }
    grafo
}

/// Graph of the files tracked by git in the repository.
pub fn grafo_di_progetto(repo: &std::path::Path) -> BTreeMap<String, Vec<String>> {
    let Ok(out) = crate::paths::run_git(repo, &["ls-files", "-z"]) else {
        return BTreeMap::new();
    };
    let elenco: Vec<String> = out
        .split('\0')
        .filter(|f| !f.is_empty())
        .filter(|f| repo.join(f).is_file())
        .map(str::to_string)
        .collect();
    costruisci_grafo(&elenco, &|f| {
        std::fs::read_to_string(repo.join(f)).unwrap_or_default()
    })
}

pub fn usato_da(grafo: &BTreeMap<String, Vec<String>>, file: &str) -> Vec<String> {
    let mut out: Vec<String> = grafo
        .iter()
        .filter(|(_, usati)| usati.iter().any(|u| u == file))
        .map(|(f, _)| f.clone())
        .collect();
    out.sort();
    out
}

pub fn piu_usati(grafo: &BTreeMap<String, Vec<String>>, quanti: usize) -> Vec<(String, usize)> {
    let mut conto: BTreeMap<&str, usize> = BTreeMap::new();
    for usati in grafo.values() {
        for u in usati {
            *conto.entry(u.as_str()).or_insert(0) += 1;
        }
    }
    let mut v: Vec<(String, usize)> = conto.into_iter().map(|(k, n)| (k.to_string(), n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(quanti);
    v
}

pub fn ordini_collegati(
    grafo: &BTreeMap<String, Vec<String>>,
    mandati: &[(String, Vec<String>)],
) -> Vec<serde_json::Value> {
    let mut coppie = Vec::new();
    for i in 0..mandati.len() {
        for j in (i + 1)..mandati.len() {
            let (uno, file_uno) = &mandati[i];
            let (altro, file_altro) = &mandati[j];
            let mut ponte = Vec::new();
            for fa in file_uno {
                let usati_a = grafo.get(fa);
                for fb in file_altro {
                    let usati_b = grafo.get(fb);
                    let incrocio = usati_a.map(|u| u.iter().any(|x| x == fb)).unwrap_or(false)
                        || usati_b.map(|u| u.iter().any(|x| x == fa)).unwrap_or(false);
                    if incrocio {
                        ponte.push(format!("{fa} ↔ {fb}"));
                    }
                }
            }
            if !ponte.is_empty() {
                coppie.push(serde_json::json!({
                    "uno": uno,
                    "altro": altro,
                    "file": ponte
                }));
            }
        }
    }
    coppie
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sorgenti() -> Vec<(String, String)> {
        vec![
            (
                "src/a.ts".into(),
                "import { b } from './b';\nimport react from 'react';".into(),
            ),
            (
                "src/b.ts".into(),
                "export * from './c/index';\nconst x = await import('./d.mjs');".into(),
            ),
            ("src/c/index.ts".into(), "const y = require('../b');".into()),
            ("src/d.mjs".into(), "import './a';".into()),
            ("LEGGIMI.md".into(), "from './src/a'".into()),
        ]
    }

    fn grafo() -> BTreeMap<String, Vec<String>> {
        let s = sorgenti();
        let elenco: Vec<String> = s.iter().map(|(f, _)| f.clone()).collect();
        costruisci_grafo(&elenco, &|f| {
            s.iter()
                .find(|(n, _)| n == f)
                .map(|(_, t)| t.clone())
                .unwrap_or_default()
        })
    }

    #[test]
    fn legge_import_export_import_dinamico_e_require_solo_relativi() {
        let s = sorgenti();
        assert_eq!(importazioni(&s[0].1), vec!["./b"]);
        let g = grafo();
        assert_eq!(
            g.get("src/b.ts"),
            Some(&vec!["src/c/index.ts".to_string(), "src/d.mjs".to_string()])
        );
        assert!(!g.contains_key("LEGGIMI.md"));
    }

    #[test]
    fn dice_chi_usa_un_file_e_quali_pesano_di_piu() {
        let g = grafo();
        assert_eq!(usato_da(&g, "src/b.ts"), vec!["src/a.ts", "src/c/index.ts"]);
        assert_eq!(piu_usati(&g, 1), vec![("src/b.ts".to_string(), 2)]);
    }

    #[test]
    fn avvisa_quando_due_ordini_toccano_file_che_si_importano() {
        let coppie = ordini_collegati(
            &grafo(),
            &[
                ("uno".into(), vec!["src/a.ts".into()]),
                ("due".into(), vec!["src/b.ts".into()]),
                ("tre".into(), vec!["LEGGIMI.md".into()]),
            ],
        );
        assert_eq!(
            coppie,
            vec![json!({"uno": "uno", "altro": "due", "file": ["src/a.ts ↔ src/b.ts"]})]
        );
    }
}
