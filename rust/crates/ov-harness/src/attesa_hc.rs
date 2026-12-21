//! `hc send --wait --json` nests the outcome under `wait`, while
//! `hc wait --json` prints it at the top level.

use serde_json::{Value, json};

pub fn esito_attesa(risposta: &Value) -> Value {
    if let Some(wait) = risposta.get("wait").filter(|v| v.is_object()) {
        return wait.clone();
    }
    if risposta.is_null() {
        json!({})
    } else {
        risposta.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legge_il_motivo_annidato_di_hc_send_wait() {
        let r = json!({"sent": true, "wait": {"reason": "timeout", "status": "working"}});
        assert_eq!(esito_attesa(&r)["reason"], json!("timeout"));
    }

    #[test]
    fn legge_il_motivo_al_livello_alto_di_hc_wait() {
        let r = json!({"ended": false, "reason": "timeout", "status": "working"});
        assert_eq!(esito_attesa(&r)["reason"], json!("timeout"));
    }

    #[test]
    fn risposta_vuota_o_strana_non_rompe_il_giro() {
        assert_eq!(esito_attesa(&Value::Null), json!({}));
        let r = json!("x");
        assert!(esito_attesa(&r).get("reason").is_none());
    }
}
