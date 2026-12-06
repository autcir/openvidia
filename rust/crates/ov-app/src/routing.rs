//! Reader and selector for `instradamento.json` (routes: kind x level x duration).
//!
//! **The file's exact shape is unconfirmed** (decision 0065 lives outside this repo).
//! This code assumes only what the plan states: a route names a kind of work, a level
//! and a duration, and lists models in order. OpenVidia reads the file; it never writes it.
//!
//! ```json
//! {"routes": [{"tipo": "codice", "livello": "alto", "durata": "lunga", "modelli": ["a", "b"]}]}
//! ```

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub tipo: String,
    pub livello: Option<String>,
    pub durata: Option<String>,
    pub modelli: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Routing {
    pub routes: Vec<Route>,
}

/// A missing or unreadable file means "no routing": the proxy behaves as today.
pub fn parse(text: &str) -> Routing {
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else {
        return Routing::default();
    };
    let Some(Value::Array(list)) = root.get("routes") else {
        return Routing::default();
    };
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let routes = list
        .iter()
        .filter_map(|r| {
            let tipo = s(r, "tipo")?;
            let modelli: Vec<String> = r
                .get("modelli")?
                .as_array()?
                .iter()
                .filter_map(|m| m.as_str().map(str::to_string))
                .collect();
            (!modelli.is_empty()).then(|| Route {
                tipo,
                livello: s(r, "livello"),
                durata: s(r, "durata"),
                modelli,
            })
        })
        .collect();
    Routing { routes }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Selection {
    /// A model of the route that has a valid proof.
    Model(String),
    /// No route model has proof; an equal-or-stronger model was found by the fallback rule.
    Fallback(String),
    /// No proof and no equal-or-stronger model: answer 503 with `Retry-After`. Never a weaker model.
    Unavailable { retry_after_s: u64 },
    /// No route matches this request: use the normal path.
    NoRoute,
}

impl Routing {
    fn find(&self, tipo: &str, livello: Option<&str>, durata: Option<&str>) -> Option<&Route> {
        let ok = |want: &Option<String>, got: Option<&str>| want.is_none() || want.as_deref() == got;
        self.routes
            .iter()
            .find(|r| r.tipo == tipo && ok(&r.livello, livello) && ok(&r.durata, durata))
    }

    /// First route model with a valid proof, after `order` ranks equivalent candidates.
    /// `order` may only reorder; it can never admit a model without proof.
    #[allow(clippy::too_many_arguments)]
    pub fn select(
        &self,
        tipo: &str,
        livello: Option<&str>,
        durata: Option<&str>,
        has_proof: &dyn Fn(&str) -> bool,
        order: &dyn Fn(Vec<String>) -> Vec<String>,
        equal_or_stronger: &dyn Fn(&str) -> Option<String>,
        retry_after_s: u64,
    ) -> Selection {
        let Some(route) = self.find(tipo, livello, durata) else {
            return Selection::NoRoute;
        };
        let proven: Vec<String> = route.modelli.iter().filter(|m| has_proof(m)).cloned().collect();
        if let Some(first) = order(proven.clone()).into_iter().find(|m| proven.contains(m)) {
            return Selection::Model(first);
        }
        match route.modelli.first().and_then(|m| equal_or_stronger(m)) {
            Some(m) => Selection::Fallback(m),
            None => Selection::Unavailable { retry_after_s },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{"routes": [
        {"tipo": "codice", "modelli": ["thinkingmachines/inkling-2-small", "z-ai/glm-5.3"]},
        {"tipo": "veloce", "modelli": ["nvidia/nemotron-3.5-super-vl"]},
        {"tipo": "x", "modelli": []},
        {"modelli": ["orphan"]}
    ]}"#;

    fn pick(r: &Routing, tipo: &str, proof: &[&str], stronger: Option<&str>) -> Selection {
        let proof: Vec<String> = proof.iter().map(|s| s.to_string()).collect();
        r.select(
            tipo,
            None,
            None,
            &|m| proof.iter().any(|p| p == m),
            &|v| v,
            &|_| stronger.map(str::to_string),
            15,
        )
    }

    #[test]
    fn invalid_entries_are_dropped_and_bad_files_mean_no_routing() {
        assert_eq!(parse(FILE).routes.len(), 2);
        assert_eq!(parse("{broken"), Routing::default());
        assert_eq!(parse("[]"), Routing::default());
    }

    #[test]
    fn kind_picks_the_route_model() {
        let r = parse(FILE);
        let all = ["thinkingmachines/inkling-2-small", "z-ai/glm-5.3", "nvidia/nemotron-3.5-super-vl"];
        assert_eq!(pick(&r, "codice", &all, None), Selection::Model("thinkingmachines/inkling-2-small".into()));
        assert_eq!(pick(&r, "veloce", &all, None), Selection::Model("nvidia/nemotron-3.5-super-vl".into()));
        assert_eq!(pick(&r, "altro", &all, None), Selection::NoRoute);
    }

    #[test]
    fn expired_first_choice_moves_on_then_falls_back_then_503() {
        let r = parse(FILE);
        assert_eq!(pick(&r, "codice", &["z-ai/glm-5.3"], None), Selection::Model("z-ai/glm-5.3".into()));
        assert_eq!(pick(&r, "codice", &[], Some("big/peer")), Selection::Fallback("big/peer".into()));
        assert_eq!(pick(&r, "codice", &[], None), Selection::Unavailable { retry_after_s: 15 });
    }

    #[test]
    fn ordering_can_never_admit_an_unproven_model() {
        let r = parse(FILE);
        let sel = r.select("codice", None, None, &|m| m == "z-ai/glm-5.3", &|_| vec!["thinkingmachines/inkling-2-small".into()], &|_| None, 15);
        assert_eq!(sel, Selection::Unavailable { retry_after_s: 15 });
    }

    #[test]
    fn level_and_duration_narrow_the_match() {
        let r = parse(r#"{"routes":[{"tipo":"t","livello":"alto","modelli":["a"]},{"tipo":"t","modelli":["b"]}]}"#);
        let sel = |lv| r.select("t", lv, None, &|_| true, &|v| v, &|_| None, 1);
        assert_eq!(sel(Some("alto")), Selection::Model("a".into()));
        assert_eq!(sel(Some("basso")), Selection::Model("b".into()));
    }
}
