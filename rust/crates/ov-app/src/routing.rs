//! Reader and selector for `instradamento.json`.
//!
//! ```json
//! {"creato": "...", "fonti": ["..."],
//!  "rotte": {"codice:medio:breve": [{"agente": "x", "modello": "a/b", "punti": 7.5, "secondi": 12}]}}
//! ```
//!
//! A route key is `<tipo>:<facile|medio|difficile>:<breve|lunga>`. `punti` and
//! `secondi` are numbers or absent, never null. The list order in the file is the
//! preference order; OpenVidia reads the file and never writes it.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub agente: String,
    pub modello: String,
    pub punti: Option<f64>,
    pub secondi: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Routing {
    pub creato: Option<String>,
    pub fonti: Vec<String>,
    /// Route key and its entries, in file order.
    pub rotte: Vec<(String, Vec<Entry>)>,
}

pub fn route_key(tipo: &str, difficolta: &str, durata: &str) -> String {
    format!("{tipo}:{difficolta}:{durata}")
}

fn number(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

/// A missing, unreadable or wrongly shaped file means "no routing": the proxy
/// behaves as before. Entries without `modello` are dropped.
pub fn parse(text: &str) -> Routing {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else {
        return Routing::default();
    };
    let Some(Value::Object(rotte)) = root.get("rotte") else {
        return Routing::default();
    };
    let rotte = rotte
        .iter()
        .filter_map(|(key, list)| {
            let entries: Vec<Entry> = list
                .as_array()?
                .iter()
                .filter_map(|e| {
                    Some(Entry {
                        agente: e
                            .get("agente")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        modello: e.get("modello")?.as_str()?.to_string(),
                        punti: number(e.get("punti")),
                        secondi: number(e.get("secondi")),
                    })
                })
                .collect();
            (!entries.is_empty()).then(|| (key.clone(), entries))
        })
        .collect();
    Routing {
        creato: root
            .get("creato")
            .and_then(Value::as_str)
            .map(str::to_string),
        fonti: root
            .get("fonti")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        rotte,
    }
}

impl Routing {
    pub fn entries(&self, key: &str) -> Option<&[Entry]> {
        self.rotte
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, e)| e.as_slice())
    }

    /// The models of a route in file order; `None` when the route does not exist. `agente`
    /// filters entries when given (an entry with an empty agent matches any).
    pub fn models(&self, key: &str, agente: Option<&str>) -> Option<Vec<String>> {
        Some(
            self.entries(key)?
                .iter()
                .filter(|e| {
                    agente.is_none() || e.agente.is_empty() || Some(e.agente.as_str()) == agente
                })
                .map(|e| e.modello.clone())
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{"creato": "2026-12-06", "fonti": ["banco"], "rotte": {
        "codice:medio:breve": [
            {"agente": "opencode", "modello": "thinkingmachines/inkling-2-small", "punti": 8.5, "secondi": 20},
            {"agente": "", "modello": "z-ai/glm-5.3-flash"}],
        "veloce:facile:breve": [{"agente": "codex", "modello": "nvidia/nemotron-3.5-super-vl-120b-a12b", "secondi": 1.5}],
        "vuota:facile:breve": [],
        "storta:facile:breve": [{"agente": "x"}]
    }}"#;

    #[test]
    fn parses_the_real_shape_and_drops_bad_entries() {
        let r = parse(FILE);
        assert_eq!(r.creato.as_deref(), Some("2026-12-06"));
        assert_eq!(r.fonti, ["banco"]);
        assert_eq!(r.rotte.len(), 2);
        let e = &r.entries("codice:medio:breve").unwrap_or_default()[0];
        assert_eq!((e.punti, e.secondi), (Some(8.5), Some(20.0)));
        let e = &r.entries("codice:medio:breve").unwrap_or_default()[1];
        assert_eq!((e.punti, e.secondi), (None, None));
        assert_eq!(parse("{broken"), Routing::default());
        assert_eq!(parse("[]"), Routing::default());
        assert_eq!(parse(r#"{"rotte": 3}"#), Routing::default());
    }

    #[test]
    fn route_key_joins_the_three_parts() {
        assert_eq!(route_key("codice", "medio", "breve"), "codice:medio:breve");
    }

    #[test]
    fn a_route_lists_its_models_in_file_order() {
        let r = parse(FILE);
        assert_eq!(
            r.models("codice:medio:breve", None).unwrap(),
            ["thinkingmachines/inkling-2-small", "z-ai/glm-5.3-flash"]
        );
        assert_eq!(
            r.models("veloce:facile:breve", None).unwrap(),
            ["nvidia/nemotron-3.5-super-vl-120b-a12b"]
        );
        assert_eq!(r.models("altro:facile:lunga", None), None);
    }

    #[test]
    fn agent_filters_entries_but_empty_agent_matches_all() {
        let r = parse(FILE);
        let k = "codice:medio:breve";
        assert_eq!(r.models(k, Some("codex")).unwrap(), ["z-ai/glm-5.3-flash"]);
        assert_eq!(
            r.models(k, Some("opencode")).unwrap(),
            ["thinkingmachines/inkling-2-small", "z-ai/glm-5.3-flash"]
        );
    }
}
