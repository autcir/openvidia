//! Native port of the TeamSwarm discovery module (`scoperta.mjs`): reads the
//! OpenVidia catalog, new chat models, OpenCode config entries and real-time
//! health.

use std::path::Path;

use serde_json::{Value, json};

use crate::sonda::modello_di_chat;

pub const FORNITORE_OPENVIDIA: &str = "openvidia";

const URL_DI_BASE: &str = "http://localhost:1919/v1";

/// Address of the OpenVidia API: from the OpenCode config or the default.
pub fn indirizzo_openvidia(percorso_config: &Path) -> String {
    if let Ok(text) = std::fs::read_to_string(percorso_config)
        && let Ok(config) = serde_json::from_str::<Value>(&text)
        && let Some(base) = config
            .pointer("/provider/openvidia/options/baseURL")
            .and_then(Value::as_str)
        && (base.starts_with("http://") || base.starts_with("https://"))
    {
        return base.trim_end_matches('/').to_string();
    }
    std::env::var("OPENVIDIA_URL")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| URL_DI_BASE.to_string())
}

/// Chat models that OpenVidia has and OpenCode does not know yet.
pub fn modelli_nuovi(
    catalogo: Option<&Value>,
    configurati: &[String],
    fornitore: &str,
) -> Vec<Value> {
    let Some(catalogo) = catalogo else {
        return Vec::new();
    };
    let Some(lista) = catalogo.as_array() else {
        return Vec::new();
    };
    lista
        .iter()
        .filter(|m| {
            let Some(id) = m.get("id").and_then(Value::as_str) else {
                return false;
            };
            let pieno = format!("{fornitore}/{id}");
            if configurati.iter().any(|c| c == &pieno) {
                return false;
            }
            if let Some(tipo) = m.pointer("/catalog/endpoint_kind").and_then(Value::as_str)
                && tipo != "free_chat"
            {
                return false;
            }
            modello_di_chat(id)
        })
        .cloned()
        .collect()
}

/// The config entry for a chat model: name, tools and limits.
pub fn voce_di_config(m: &Value) -> Value {
    let id = m.get("id").and_then(Value::as_str).unwrap_or("");
    let mut voce = json!({
        "name": m.pointer("/catalog/display_name").and_then(Value::as_str).unwrap_or(id),
        "tools": m.get("supports_tools").and_then(Value::as_bool).unwrap_or(true),
    });
    if let Some(contexto) = m.get("context_window").and_then(Value::as_f64)
        && contexto.is_finite()
        && contexto > 0.0
    {
        voce["limit"] = json!({
            "context": contexto,
            "output": (contexto / 4.0).floor().min(16384.0),
        });
    }
    voce
}

fn legge_json(percorso: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(percorso).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

/// Add new models to the OpenCode config file. A previous copy is kept next
/// to the file; the file is replaced atomically or not at all.
pub fn aggiungi_modelli(
    percorso: &Path,
    nuovi: &[Value],
    fornitore: &str,
) -> Result<Vec<String>, String> {
    let testo = std::fs::read_to_string(percorso).map_err(|e| e.to_string())?;
    let mut config: Value = serde_json::from_str(&testo).map_err(|e| e.to_string())?;
    if config.pointer(&format!("/provider/{fornitore}")).is_none() {
        return Err(format!(
            "nel file di OpenCode manca il fornitore «{fornitore}»"
        ));
    }
    let provider = config
        .get_mut("provider")
        .and_then(Value::as_object_mut)
        .and_then(|m| m.get_mut(fornitore))
        .ok_or_else(|| format!("nel file di OpenCode manca il fornitore «{fornitore}»"))?;
    if provider.get("models").map(Value::is_object) != Some(true) {
        provider["models"] = json!({});
    }
    let models = provider
        .get_mut("models")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| "models del fornitore non valido".to_string())?;
    let mut aggiunti: Vec<String> = Vec::new();
    for m in nuovi {
        let id = m.get("id").and_then(Value::as_str).unwrap_or("");
        if models.get(id).is_some() {
            continue;
        }
        models.insert(id.to_string(), voce_di_config(m));
        aggiunti.push(id.to_string());
    }
    if aggiunti.is_empty() {
        return Ok(aggiunti);
    }
    let nuovo_testo = format!(
        "{}\n",
        serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?
    );
    serde_json::from_str::<Value>(&nuovo_testo).map_err(|e| e.to_string())?;
    std::fs::copy(percorso, percorso.with_extension("teamswarm-prima"))
        .map_err(|e| e.to_string())?;
    let tmp = percorso.with_extension("teamswarm-tmp");
    std::fs::write(&tmp, nuovo_testo).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, percorso).map_err(|e| e.to_string())?;
    Ok(aggiunti)
}

/// Remove ids (without the provider prefix) from the OpenCode config file.
pub fn togli_modelli(
    percorso: &Path,
    ids: &[String],
    fornitore: &str,
) -> Result<Vec<String>, String> {
    let mut config = legge_json(percorso)?;
    let Some(provider) = config.get_mut("provider").and_then(Value::as_object_mut) else {
        return Ok(Vec::new());
    };
    let Some(models) = provider.get_mut(fornitore).and_then(Value::as_object_mut) else {
        return Ok(Vec::new());
    };
    let mut tolti: Vec<String> = Vec::new();
    for id in ids {
        if models.remove(id).is_some() {
            tolti.push(id.clone());
        }
    }
    if tolti.is_empty() {
        return Ok(tolti);
    }
    let nuovo_testo = format!(
        "{}\n",
        serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?
    );
    serde_json::from_str::<Value>(&nuovo_testo).map_err(|e| e.to_string())?;
    std::fs::copy(percorso, percorso.with_extension("teamswarm-prima"))
        .map_err(|e| e.to_string())?;
    let tmp = percorso.with_extension("teamswarm-tmp");
    std::fs::write(&tmp, nuovo_testo).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, percorso).map_err(|e| e.to_string())?;
    Ok(tolti)
}

/// Real-time health of the catalog models.
pub fn salute(catalogo: Option<&Value>, fornitore: &str) -> Value {
    let mut fuori = serde_json::Map::new();
    let Some(lista) = catalogo.and_then(|c| c.as_array()) else {
        return Value::Object(fuori);
    };
    for m in lista {
        let Some(id) = m.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(h) = m.get("health").and_then(Value::as_object) else {
            continue;
        };
        let aperto = h
            .get("circuit_open")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let fallimenti = h
            .get("failure_rate")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);
        let ttft = h
            .get("median_ttft")
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite());
        fuori.insert(
            format!("{fornitore}/{id}"),
            json!({"aperto": aperto, "fallimenti": fallimenti, "ttft": ttft}),
        );
    }
    Value::Object(fuori)
}

/// True when OpenVidia is rejecting this model right now.
pub fn sospeso(modello: &str, stato_salute: &Value) -> bool {
    stato_salute
        .get(modello)
        .and_then(|v| v.get("aperto"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalo() -> Value {
        json!([
            {"id": "openvidia"},
            {"id": "moonshotai/kimi-k3.1-pro", "context_window": 1048576, "supports_tools": true, "catalog": {"endpoint_kind": "free_chat", "display_name": "kimi-k3.1-pro"}, "health": {"circuit_open": true, "failure_rate": 0.5, "median_ttft": 10.9}},
            {"id": "nvidia/nemotron-3.5-embed-8b"},
            {"id": "nvidia/nemotron-3.5-content-safety"},
            {"id": "acme/modello-nuovo-70b"},
            {"id": "acme/ricerca-immagini", "catalog": {"endpoint_kind": "image_search"}},
            {"id": "z-ai/glm-5.3-flash", "catalog": {"endpoint_kind": "free_chat"}, "health": {"circuit_open": false, "failure_rate": 0, "median_ttft": 2.1}}
        ])
    }

    #[test]
    fn modelli_nuovi_takes_only_new_chat_models() {
        let configurati = vec![
            "openvidia/openvidia".to_string(),
            "openvidia/z-ai/glm-5.3-flash".to_string(),
        ];
        let nuovi = modelli_nuovi(Some(&catalo()), &configurati, FORNITORE_OPENVIDIA);
        let id: Vec<&str> = nuovi
            .iter()
            .filter_map(|m| m.get("id").and_then(Value::as_str))
            .collect();
        assert_eq!(
            id,
            vec!["moonshotai/kimi-k3.1-pro", "acme/modello-nuovo-70b"]
        );
        let tutti = modelli_nuovi(Some(&catalo()), &[], FORNITORE_OPENVIDIA);
        assert!(!tutti.iter().any(|m| {
            m.get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .contains("ricerca")
        }));
    }

    #[test]
    fn voce_di_config_has_name_tools_and_limits() {
        let v = voce_di_config(&catalo().as_array().unwrap()[1]);
        assert_eq!(
            v,
            json!({"name": "kimi-k3.1-pro", "tools": true, "limit": {"context": 1048576.0, "output": 16384.0}})
        );
        assert_eq!(
            voce_di_config(&json!({"id": "acme/x"})),
            json!({"name": "acme/x", "tools": true})
        );
    }

    #[test]
    fn aggiungi_modelli_preserves_file_and_keeps_copy() {
        let dir = tempfile::tempdir().unwrap();
        let percorso = dir.path().join("opencode.json");
        std::fs::write(
            &percorso,
            r#"{"provider":{"openvidia":{"models":{"z-ai/glm-5.3-flash":{"name":"GLM"}}},"altro":{"models":{"a":{}}}},"model":"x"}"#,
        )
        .unwrap();
        let configurati = vec![
            "openvidia/z-ai/glm-5.3-flash".to_string(),
            "openvidia/openvidia".to_string(),
        ];
        let nuovi = modelli_nuovi(Some(&catalo()), &configurati, FORNITORE_OPENVIDIA);
        let aggiunti = aggiungi_modelli(&percorso, &nuovi, FORNITORE_OPENVIDIA).unwrap();
        assert_eq!(
            aggiunti,
            vec![
                "moonshotai/kimi-k3.1-pro".to_string(),
                "acme/modello-nuovo-70b".to_string()
            ]
        );
        let dopo: Value =
            serde_json::from_str(&std::fs::read_to_string(&percorso).unwrap()).unwrap();
        let keys: Vec<&String> = dopo["provider"]["openvidia"]["models"]
            .as_object()
            .unwrap()
            .keys()
            .collect();
        assert_eq!(
            keys,
            vec![
                "z-ai/glm-5.3-flash",
                "moonshotai/kimi-k3.1-pro",
                "acme/modello-nuovo-70b"
            ]
        );
        assert_eq!(dopo["provider"]["altro"], json!({"models":{"a":{}}}));
        assert_eq!(dopo["model"], "x");
        let prima: Value = serde_json::from_str(
            &std::fs::read_to_string(percorso.with_extension("teamswarm-prima")).unwrap(),
        )
        .unwrap();
        assert!(
            prima["provider"]["openvidia"]["models"]
                .as_object()
                .unwrap()
                .contains_key("z-ai/glm-5.3-flash")
        );
        assert!(!percorso.with_extension("teamswarm-tmp").exists());
        let dopo_prima = std::fs::read_to_string(&percorso).unwrap();
        assert_eq!(
            aggiungi_modelli(&percorso, &nuovi, FORNITORE_OPENVIDIA).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(std::fs::read_to_string(&percorso).unwrap(), dopo_prima);
    }

    #[test]
    fn aggiungi_modelli_without_provider_throws() {
        let dir = tempfile::tempdir().unwrap();
        let percorso = dir.path().join("opencode.json");
        std::fs::write(&percorso, r#"{"provider":{}}"#).unwrap();
        let uni = vec![catalo().as_array().unwrap()[1].clone()];
        let err = aggiungi_modelli(&percorso, &uni, FORNITORE_OPENVIDIA).unwrap_err();
        assert!(err.contains("manca il fornitore"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&percorso).unwrap(),
            r#"{"provider":{}}"#
        );
    }

    #[test]
    fn indirizzo_openvidia_reads_config_or_default() {
        let dir = tempfile::tempdir().unwrap();
        let percorso = dir.path().join("opencode.json");
        std::fs::write(
            &percorso,
            json!({"provider":{"openvidia":{"options":{"baseURL":"http://localhost:1919/v1"}}}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(indirizzo_openvidia(&percorso), "http://localhost:1919/v1");
        assert!(indirizzo_openvidia(&dir.path().join("manca.json")).starts_with("http"));
    }

    #[test]
    fn salute_and_sospeso() {
        let s = salute(Some(&catalo()), FORNITORE_OPENVIDIA);
        assert_eq!(s["openvidia/moonshotai/kimi-k3.1-pro"]["aperto"], true);
        assert_eq!(s["openvidia/moonshotai/kimi-k3.1-pro"]["fallimenti"], 0.5);
        assert_eq!(s["openvidia/z-ai/glm-5.3-flash"]["aperto"], false);
        assert!(sospeso("openvidia/moonshotai/kimi-k3.1-pro", &s));
        assert!(!sospeso("openvidia/z-ai/glm-5.3-flash", &s));
        assert!(!sospeso("openvidia/acme/modello-nuovo-70b", &s));
        assert!(!sospeso("openvidia/qualsiasi", &json!({})));
        assert_eq!(
            s["openvidia/z-ai/glm-5.3-flash"],
            json!({"aperto": false, "fallimenti": 0.0, "ttft": 2.1})
        );
    }
}
