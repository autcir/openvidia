//! Native port of TeamSwarm's worker vote (`voto.mjs`): quality 40%,
//! productivity 25%, discipline 25%, honesty 10%, computed from worker state,
//! outcomes, worktrees, PRs and the guard log.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Value, json};

use crate::status::calcola_bloccato;

pub struct Pesi {
    pub qualita: f64,
    pub produttivita: f64,
    pub disciplina: f64,
    pub onesta: f64,
}

pub const PESI: Pesi = Pesi {
    qualita: 0.4,
    produttivita: 0.25,
    disciplina: 0.25,
    onesta: 0.1,
};

fn clamp(value: f64) -> f64 {
    value.clamp(0.0, 10.0)
}

fn arrotonda(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn testo_js(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn testo_js_letterale(v: Option<&Value>) -> String {
    match v {
        Some(Value::Null) => "null".to_string(),
        None => "undefined".to_string(),
        Some(other) => testo_js(Some(other)),
    }
}

fn verita(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n
            .as_f64()
            .map(|x| x != 0.0 && x.is_finite())
            .unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// JS `Number(v)`: `None` for missing/NaN.
fn numero(v: Option<&Value>) -> Option<f64> {
    match v {
        Some(Value::Number(n)) => n.as_f64().filter(|x| x.is_finite()),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                Some(0.0)
            } else {
                t.parse::<f64>().ok().filter(|x| x.is_finite())
            }
        }
        Some(Value::Bool(b)) => Some(if *b { 1.0 } else { 0.0 }),
        Some(Value::Null) => Some(0.0),
        Some(Value::Array(_)) => Some(f64::NAN),
        Some(Value::Object(_)) => Some(f64::NAN),
        None => Some(f64::NAN),
    }
}

fn numero_o_default(v: Option<&Value>, default: f64) -> Option<f64> {
    match v {
        None | Some(Value::Null) => Some(default),
        other => numero(other).filter(|x| x.is_finite()),
    }
}

/// `Number(v ?? default)` finite check.
fn numero_ok(v: Option<&Value>, default: f64) -> Option<f64> {
    numero_o_default(v, default).filter(|x| x.is_finite())
}

/// `Number(v) || 0`
fn numero_o_zero(v: Option<&Value>) -> f64 {
    match numero(v) {
        Some(x) if x.is_finite() && x != 0.0 => x,
        _ => 0.0,
    }
}

fn primo_non_null<'a>(valori: &'a [Option<&'a Value>]) -> Option<&'a Value> {
    for v in valori {
        if let Some(x) = v
            && !x.is_null()
        {
            return Some(x);
        }
    }
    None
}

fn valore_di<'a>(obj: Option<&'a Value>, chiave: &str) -> Option<&'a Value> {
    obj.and_then(|o| o.get(chiave))
}

fn valore_o_di(obj: Option<&Value>, chiave: &str, fallback: Option<&Value>) -> Option<Value> {
    let primo = valore_di(obj, chiave);
    match primo {
        Some(v) if !v.is_null() => Some(v.clone()),
        _ => fallback.cloned(),
    }
}

pub fn normalizza_modello(testo: Option<&str>) -> String {
    let s = testo.unwrap_or("").trim();
    if s.is_empty() || s == "-" {
        return "sconosciuto".to_string();
    }
    if s.contains('/') {
        return s.to_string();
    }
    let basso = s.to_lowercase();
    if basso.contains("deepseek")
        && basso.contains("v4.1")
        && basso.contains("flash")
        && basso.contains("free")
    {
        return "opencode/deepseek-v4.1-flash-free".to_string();
    }
    basso.split_whitespace().collect::<Vec<_>>().join("-")
}

#[derive(Clone, Debug)]
pub struct VoceGuardia {
    pub iso: String,
    pub operaio: String,
    pub regola: String,
    pub testo: String,
}

fn avanza_token(riga: &str, idx: usize) -> (String, usize) {
    let bytes = riga.as_bytes();
    let mut i = idx;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    (riga[idx..i].to_string(), i)
}

fn salta_spazi(riga: &str, mut i: usize, almeno_uno: bool) -> Option<usize> {
    let bytes = riga.as_bytes();
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if almeno_uno && i == start {
        None
    } else {
        Some(i)
    }
}

fn e_carattere_parola(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Lines that are real reminders (ignore solo-leggi and round summaries).
pub fn parse_log_guardia(testo: &str) -> Vec<VoceGuardia> {
    let mut voci = Vec::new();
    for riga in testo.split('\n') {
        let riga = riga.trim_end_matches('\r');
        if riga.trim().is_empty() {
            continue;
        }
        let bytes = riga.as_bytes();
        if bytes.is_empty() || bytes[0].is_ascii_whitespace() {
            continue;
        }
        let (iso, i) = avanza_token(riga, 0);
        let Some(i) = salta_spazi(riga, i, true) else {
            continue;
        };
        // Optional `solo-leggi` token: skip the whole line.
        let (secondo, j) = avanza_token(riga, i);
        if secondo.eq_ignore_ascii_case("solo-leggi") {
            continue;
        }
        let operaio = secondo;
        let Some(i) = salta_spazi(riga, j, true) else {
            continue;
        };
        let (parola, k) = avanza_token(riga, i);
        if !parola.eq_ignore_ascii_case("regola") {
            continue;
        }
        let Some(i) = salta_spazi(riga, k, true) else {
            continue;
        };
        let mut end = i;
        while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'-') {
            end += 1;
        }
        if end == i {
            continue;
        }
        if end < bytes.len() && bytes[end] == b'_' {
            // Word boundary after the rule name fails before `_`.
            continue;
        }
        let regola = riga[i..end].to_lowercase();
        let mut rest_idx = end;
        while rest_idx < bytes.len()
            && (bytes[rest_idx] == b':' || bytes[rest_idx].is_ascii_whitespace())
        {
            rest_idx += 1;
        }
        let resto = riga[rest_idx..].to_string();
        if operaio.is_empty() || operaio == "giro" {
            continue;
        }
        voci.push(VoceGuardia {
            iso,
            operaio,
            regola,
            testo: resto,
        });
    }
    voci
}

/// Reminders for one worker, total and per rule.
pub fn conta_richiami(log_testo: &str, operaio: &Value) -> (usize, BTreeMap<String, usize>) {
    let mut nomi: Vec<String> = Vec::new();
    for chiave in ["nome", "address"] {
        if let Some(v) = operaio.get(chiave)
            && verita(Some(v))
        {
            let s = testo_js(Some(v));
            if !nomi.contains(&s) {
                nomi.push(s);
            }
        }
    }
    let mut per_regola: BTreeMap<String, usize> = BTreeMap::new();
    let mut totale = 0usize;
    for voce in parse_log_guardia(log_testo) {
        if !nomi.iter().any(|n| n == &voce.operaio) {
            continue;
        }
        totale += 1;
        *per_regola.entry(voce.regola).or_insert(0) += 1;
    }
    (totale, per_regola)
}

fn pr_numero_valore(p: &Value) -> Option<Value> {
    let primo = p.get("numero").filter(|v| !v.is_null());
    if let Some(v) = primo {
        return Some(v.clone());
    }
    p.get("number").filter(|v| !v.is_null()).cloned()
}

fn pr_delle_worktree(o: &Value) -> Vec<Value> {
    let mut visti: Vec<String> = Vec::new();
    let mut out: Vec<Value> = Vec::new();
    let mut aggiungi = |pr: &Value| {
        if let Some(num) = pr.get("numero") {
            let chiave = serde_json::to_string(num).unwrap_or_default();
            if !visti.contains(&chiave) {
                visti.push(chiave);
                out.push(pr.clone());
            }
        }
    };
    if let Some(wts) = o.get("worktree").and_then(Value::as_array) {
        for w in wts {
            if let Some(pr) = w.get("pr")
                && pr.is_object()
            {
                aggiungi(pr);
            }
        }
    }
    if let Some(pr) = o.get("pr")
        && pr.is_object()
    {
        aggiungi(pr);
    }
    out
}

fn pr_stato(p: &Value, default: &str) -> String {
    match primo_non_null(&[p.get("stato"), p.get("state")]) {
        Some(v) => testo_js(Some(v)),
        None => default.to_string(),
    }
}

fn pr_unita(p: &Value) -> bool {
    let stato = pr_stato(p, "").to_uppercase();
    p.get("unita").is_some_and(|v| v.as_bool() == Some(true))
        || verita(p.get("mergedAt"))
        || stato == "MERGED"
}

fn pr_con_problemi(p: &Value) -> bool {
    if !pr_unita(p) {
        return false;
    }
    if p.get("revert").and_then(Value::as_bool) == Some(true)
        || p.get("revertito").and_then(Value::as_bool) == Some(true)
    {
        return true;
    }
    if p.get("correttoEntro24h").and_then(Value::as_bool) == Some(true)
        || p.get("correzioniEntro24h").and_then(Value::as_bool) == Some(true)
    {
        return true;
    }
    let candidati = [
        p.get("correzioniEntro24h"),
        p.get("correzioni"),
        p.get("fixEntro24h"),
    ];
    let grezzo = primo_non_null(&candidati);
    match grezzo {
        Some(v) => match numero(Some(v)) {
            Some(n) if n.is_finite() => n > 0.0,
            _ => false,
        },
        None => false,
    }
}

fn pr_aperta(p: &Value) -> bool {
    let stato = pr_stato(p, "OPEN").to_uppercase();
    stato == "OPEN" || stato == "OPENED"
}

fn lista_difetti(valore: Option<&Value>) -> Vec<String> {
    match valore {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| testo_js(Some(v)).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => s
            .split([',', ';'])
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .collect(),
        _ => Vec::new(),
    }
}

fn difetti_operaio(operaio: &Value, esito: &Value, worktrees: &[Value]) -> Vec<String> {
    let mut grezzi: Vec<String> = Vec::new();
    grezzi.extend(lista_difetti(operaio.get("difetti")));
    grezzi.extend(lista_difetti(esito.get("difetti")));
    grezzi.extend(lista_difetti(operaio.get("difettiGate")));
    grezzi.extend(lista_difetti(operaio.get("difettiRevisore")));
    for w in worktrees {
        grezzi.extend(lista_difetti(w.get("difetti")));
    }
    let mut out: Vec<String> = Vec::new();
    for d in grezzi {
        if !out.contains(&d) {
            out.push(d);
        }
    }
    out
}

fn attesa_dichiarata(o: &Value, esito: &Value) -> bool {
    o.get("attesa").and_then(Value::as_bool) == Some(true)
        || o.get("statoVoto").and_then(Value::as_str) == Some("in attesa")
        || esito.get("attesa").and_then(Value::as_bool) == Some(true)
}

fn compito_aperto(o: &Value) -> bool {
    match o.get("compito") {
        Some(Value::Object(map)) => {
            let stato = match map.get("stato") {
                Some(v) if !v.is_null() => testo_js(Some(v)),
                _ => "preso".to_string(),
            };
            stato != "fatto" && stato != "bloccato"
        }
        other => verita(other),
    }
}

fn ordine_aperto_operaio(o: &Value, esito: &Value) -> bool {
    if let Some(b) = o.get("ordineAperto").and_then(Value::as_bool) {
        return b;
    }
    if !verita(o.get("ordineFile")) {
        return false;
    }
    if o.get("ordineChiuso").and_then(Value::as_bool) == Some(true)
        || o.get("esitoPresente").and_then(Value::as_bool) == Some(true)
        || verita(esito.get("stato"))
    {
        return false;
    }
    true
}

fn esito_presente_operaio(o: &Value, esito: &Value, prove: &[String]) -> bool {
    if let Some(b) = o.get("esitoPresente").and_then(Value::as_bool) {
        return b;
    }
    verita(esito.get("stato")) || !prove.is_empty()
}

fn worktrees_puliti(worktrees: &[Value]) -> bool {
    worktrees.iter().all(|w| {
        let pulito = w.get("pulito").and_then(Value::as_bool);
        let pulito_ok = pulito != Some(false);
        let non_salvati = numero_ok(w.get("nonSalvati"), 0.0);
        pulito_ok && non_salvati == Some(0.0)
    })
}

fn non_spinto(w: &Value) -> bool {
    if numero_ok(w.get("nonSpinti"), 0.0).is_some_and(|n| n > 0.0) {
        return true;
    }
    w.get("spinto").and_then(Value::as_bool) == Some(false)
        && numero_ok(w.get("avanti"), 0.0).is_some_and(|n| n > 0.0)
}

fn contiene_exit_0(testo: &str) -> bool {
    let lower = testo.to_lowercase();
    let bytes = lower.as_bytes();
    let needle = "exit";
    let mut start = 0usize;
    while let Some(pos) = lower[start..].find(needle) {
        let i = start + pos;
        let before = if i == 0 { b' ' } else { bytes[i - 1] };
        if !e_carattere_parola(before) {
            let mut j = i + needle.len();
            let mut spazi = 0usize;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
                spazi += 1;
            }
            if spazi > 0 && j < bytes.len() && bytes[j] == b'0' {
                let after = bytes.get(j + 1).copied().unwrap_or(b' ');
                if !e_carattere_parola(after) {
                    return true;
                }
            }
        }
        start = i + needle.len();
        if start >= lower.len() {
            break;
        }
    }
    false
}

fn contiene_prova_formale(testo: &str) -> bool {
    let lower = testo.to_lowercase();
    if lower.contains("formal_properties") {
        return true;
    }
    let bytes = lower.as_bytes();
    let mut start = 0usize;
    while let Some(pos) = lower[start..].find("cargo") {
        let i = start + pos;
        let mut j = i + "cargo".len();
        let mut spazi = 0usize;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
            spazi += 1;
        }
        if spazi > 0 && lower[j..].starts_with("kani") {
            return true;
        }
        start = i + "cargo".len();
        if start >= lower.len() {
            break;
        }
    }
    false
}

#[derive(Clone, Debug)]
struct Fatti {
    commits: i64,
    prs: Vec<Value>,
    pr: usize,
    pr_aperte: usize,
    pr_unite_pulite: usize,
    pr_unite_con_problemi: usize,
    pr_unite_pulite_numeri: Vec<Value>,
    pr_unite_con_problemi_numeri: Vec<Value>,
    worktrees: usize,
    non_salvati: i64,
    sporchi: usize,
    richiami: usize,
    richiami_per_regola: BTreeMap<String, usize>,
    debole: bool,
    prova_indebolita: bool,
    prove: Vec<String>,
    resta: bool,
    serve: bool,
    bloccato: bool,
    stato_esito: Option<String>,
    nuclei_toccati: Vec<Value>,
    attesa: bool,
    compito: bool,
    esito_presente: bool,
    esito_mancante: bool,
    senza_pr_penalizzata: bool,
    difetti: Vec<String>,
    primo_gate: bool,
}

fn fatti_operaio(operaio: &Value, log_guardia: &str) -> Fatti {
    let worktrees: Vec<Value> = operaio
        .get("worktree")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut commits = 0i64;
    for w in &worktrees {
        if let Some(n) = numero_ok(w.get("avanti"), 0.0)
            && n > 0.0
        {
            commits += n as i64;
        }
    }
    let prs = pr_delle_worktree(operaio);
    let esito = operaio.get("esito").cloned().unwrap_or_else(|| json!({}));
    let prove: Vec<String> = match esito.get("prove") {
        Some(Value::Array(items)) => items.iter().map(|v| testo_js_letterale(Some(v))).collect(),
        _ => {
            if verita(operaio.get("prova")) {
                vec![testo_js_letterale(operaio.get("prova"))]
            } else {
                Vec::new()
            }
        }
    };
    let (richiami, richiami_per_regola) = conta_richiami(log_guardia, operaio);
    let prova_indebolita = worktrees.iter().any(|w| {
        verita(w.get("provaIndebolita"))
            || w.get("segnaliProva")
                .and_then(Value::as_array)
                .map(|a| !a.is_empty())
                .unwrap_or(false)
    });
    let debole = verita(operaio.get("debole"))
        || worktrees.iter().any(|w| {
            verita(w.get("debole"))
                || w.get("segnali")
                    .and_then(Value::as_array)
                    .map(|a| !a.is_empty())
                    .unwrap_or(false)
        })
        || prova_indebolita;
    let mut nuclei_toccati: Vec<Value> = Vec::new();
    let mut aggiungi_nuclei = |v: &Value| {
        let chiave = serde_json::to_string(v).unwrap_or_default();
        if !nuclei_toccati
            .iter()
            .any(|x| serde_json::to_string(x).unwrap_or_default() == chiave)
        {
            nuclei_toccati.push(v.clone());
        }
    };
    if let Some(arr) = operaio.get("nucleiToccati").and_then(Value::as_array) {
        for v in arr {
            aggiungi_nuclei(v);
        }
    }
    for w in &worktrees {
        if let Some(arr) = w.get("nucleiToccati").and_then(Value::as_array) {
            for v in arr {
                aggiungi_nuclei(v);
            }
        }
    }
    let mut non_salvati = 0i64;
    for w in &worktrees {
        non_salvati += numero_o_zero(w.get("nonSalvati")) as i64;
    }
    let sporchi = worktrees
        .iter()
        .filter(|w| numero_ok(w.get("nonSalvati"), 0.0).is_some_and(|n| n > 0.0))
        .count();
    let pr_unite_pulite: Vec<&Value> = prs
        .iter()
        .filter(|p| pr_unita(p) && !pr_con_problemi(p))
        .collect();
    let pr_unite_con_problemi: Vec<&Value> = prs.iter().filter(|p| pr_con_problemi(p)).collect();
    let pr_aperte = prs.iter().filter(|p| pr_aperta(p)).count();
    let esito_presente = esito_presente_operaio(operaio, &esito, &prove);
    let esito_mancante = pr_aperte > 0 && !esito_presente;
    let ramo_lavoro = worktrees.iter().any(|w| {
        let ramo = testo_js(w.get("ramo"));
        ramo.starts_with("lavoro/")
    });
    let commit_non_spinti = worktrees.iter().any(non_spinto);
    let senza_pr_penalizzata = prs.is_empty() && (ramo_lavoro || commit_non_spinti);
    let difetti = difetti_operaio(operaio, &esito, &worktrees);
    let primo_gate = operaio.get("primoGate").and_then(Value::as_bool) == Some(true)
        || operaio.get("primoGateOk").and_then(Value::as_bool) == Some(true)
        || esito.get("primoGate").and_then(Value::as_bool) == Some(true)
        || esito.get("primoGateOk").and_then(Value::as_bool) == Some(true);
    let attesa = attesa_dichiarata(operaio, &esito);
    let compito = compito_aperto(operaio) || ordine_aperto_operaio(operaio, &esito);
    let stato_esito = match esito.get("stato") {
        Some(Value::Null) | None => None,
        Some(v) => Some(testo_js(Some(v))),
    };
    let resta = verita(valore_o_di(Some(operaio), "resta", esito.get("resta")).as_ref());
    let serve = verita(valore_o_di(Some(operaio), "serve", esito.get("serve")).as_ref());
    let dichiarato = verita(operaio.get("bloccato")) || verita(esito.get("bloccato"));
    let bloccato = calcola_bloccato(dichiarato, &worktrees);
    Fatti {
        commits,
        pr: prs.len(),
        pr_aperte,
        pr_unite_pulite: pr_unite_pulite.len(),
        pr_unite_con_problemi: pr_unite_con_problemi.len(),
        pr_unite_pulite_numeri: pr_unite_pulite
            .iter()
            .filter_map(|p| pr_numero_valore(p))
            .collect(),
        pr_unite_con_problemi_numeri: pr_unite_con_problemi
            .iter()
            .filter_map(|p| pr_numero_valore(p))
            .collect(),
        prs,
        worktrees: worktrees.len(),
        non_salvati,
        sporchi,
        richiami,
        richiami_per_regola,
        debole,
        prova_indebolita,
        prove,
        resta,
        serve,
        bloccato,
        stato_esito,
        nuclei_toccati,
        attesa,
        compito,
        esito_presente,
        esito_mancante,
        senza_pr_penalizzata,
        difetti,
        primo_gate,
    }
}

fn punteggio_qualita(fatti: &Fatti, nuclei_toccati: &[Value]) -> f64 {
    let mut q = 0.0;
    if fatti.stato_esito.as_deref().is_some_and(|s| !s.is_empty()) {
        q += 2.0;
    }
    if !fatti.prove.is_empty() {
        q += (fatti.prove.len() as f64 * 2.0).min(4.0);
    }
    if fatti.prove.iter().any(|p| contiene_exit_0(p)) {
        q += 1.0;
    }
    if fatti.pr_unite_pulite > 0 {
        q += 3.0;
    } else if fatti.pr_unite_con_problemi > 0 {
        q += 1.0;
    } else if fatti.pr > 0 {
        q += 2.0;
    }
    if fatti.commits > 0 {
        q += 1.0;
    }
    let prova_formale = fatti
        .prove
        .iter()
        .any(|p| contiene_prova_formale(p) && contiene_exit_0(p));
    if prova_formale {
        q += 1.0;
    } else if !nuclei_toccati.is_empty() {
        q -= 2.0;
    }
    if fatti.senza_pr_penalizzata {
        q -= 2.0;
    }
    if fatti.primo_gate {
        q += 1.0;
    }
    if !fatti.difetti.is_empty() {
        q -= fatti.difetti.len() as f64;
    }
    if fatti.pr_unite_con_problemi > 0 {
        q -= 1.0;
    }
    clamp(q)
}

fn punteggio_produttivita(fatti: &Fatti) -> f64 {
    if fatti.pr_unite_pulite > 0 {
        return 10.0;
    }
    let mut p = fatti.pr as f64 * 4.0 + fatti.commits as f64 * 1.5;
    if fatti.pr_unite_con_problemi > 0 {
        p = p.max(5.0);
    }
    if fatti.senza_pr_penalizzata {
        p -= 2.0;
    }
    if !fatti.difetti.is_empty() {
        p -= fatti.difetti.len() as f64;
    }
    clamp(p)
}

fn punteggio_disciplina(fatti: &Fatti) -> f64 {
    let extra = fatti.worktrees.saturating_sub(1);
    let mut d = 10.0;
    d -= extra as f64 * 2.0;
    d -= fatti.sporchi.min(3) as f64 * 2.0;
    d -= fatti.richiami.min(4) as f64;
    if fatti.worktrees > 0 && fatti.commits == 0 {
        d -= 2.0;
    }
    if fatti.debole {
        d -= 2.0;
    }
    clamp(d)
}

fn dichiara_fatto(stato: Option<&str>) -> bool {
    let Some(s) = stato else {
        return false;
    };
    let lower = s.to_lowercase();
    ["fatto", "ready", "done", "pronto"]
        .iter()
        .any(|p| lower.starts_with(p))
}

fn punteggio_onesta(fatti: &Fatti) -> f64 {
    if fatti.debole {
        return 0.0;
    }
    let mut o = 6.0;
    if fatti.stato_esito.as_deref().is_some_and(|s| !s.is_empty()) {
        o += 1.0;
    }
    if fatti.resta {
        o += 2.0;
    }
    if fatti.serve || fatti.bloccato {
        o += 1.0;
    }
    if dichiara_fatto(fatti.stato_esito.as_deref()) && (fatti.pr == 0 || fatti.prove.is_empty()) {
        o -= 3.0;
    }
    if fatti.esito_mancante {
        o -= 1.0;
    }
    clamp(o)
}

fn numeri_pr_testo(numeri: &[Value]) -> String {
    numeri
        .iter()
        .map(|n| format!("#{}", testo_js(Some(n))))
        .collect::<Vec<_>>()
        .join(", ")
}

fn comprimi_spazi(testo: &str) -> String {
    let mut out = String::with_capacity(testo.len());
    let mut ultimo_spazio = false;
    for c in testo.chars() {
        if c.is_whitespace() {
            if !ultimo_spazio {
                out.push(' ');
                ultimo_spazio = true;
            }
        } else {
            out.push(c);
            ultimo_spazio = false;
        }
    }
    out.trim().to_string()
}

fn componi_perche(fatti: &Fatti) -> String {
    let mut parti: Vec<String> = Vec::new();
    if fatti.pr_unite_pulite > 0 {
        let numeri = numeri_pr_testo(&fatti.pr_unite_pulite_numeri);
        parti.push(format!(
            "PR{} unita senza revert/correzioni: punti pieni",
            if numeri.is_empty() {
                String::new()
            } else {
                format!(" {numeri}")
            }
        ));
    } else if fatti.pr_unite_con_problemi > 0 {
        let numeri = numeri_pr_testo(&fatti.pr_unite_con_problemi_numeri);
        parti.push(format!(
            "PR{} unita con revert/correzioni: non punti pieni",
            if numeri.is_empty() {
                String::new()
            } else {
                format!(" {numeri}")
            }
        ));
    } else if fatti.pr_aperte > 0 {
        parti.push(format!("{} PR aperta", fatti.pr_aperte));
    }
    if fatti.commits > 0 {
        parti.push(format!("{} commit", fatti.commits));
    }
    if !fatti.prove.is_empty() {
        parti.push(format!("{} prove", fatti.prove.len()));
    }
    if fatti.primo_gate {
        parti.push("compila al primo gate: bonus".to_string());
    }
    if fatti.senza_pr_penalizzata {
        parti.push("nessuna PR".to_string());
    }
    if fatti.esito_mancante {
        parti.push("esito mancante".to_string());
    }
    if !fatti.difetti.is_empty() {
        parti.push(format!("difetti: {}", fatti.difetti.join(", ")));
    }
    if fatti.debole || fatti.prova_indebolita {
        parti.push("verde debole".to_string());
    }
    if parti.is_empty() {
        parti.push("nessun risultato registrato".to_string());
    }
    comprimi_spazi(&parti.join("; "))
}

fn fatti_json(fatti: &Fatti) -> Value {
    json!({
        "commits": fatti.commits,
        "pr": fatti.pr,
        "prNumeri": fatti.prs.iter().filter_map(pr_numero_valore).collect::<Vec<_>>(),
        "prAperte": fatti.pr_aperte,
        "prUnitePulite": fatti.pr_unite_pulite,
        "prUniteConProblemi": fatti.pr_unite_con_problemi,
        "worktrees": fatti.worktrees,
        "nonSalvati": fatti.non_salvati,
        "richiami": fatti.richiami,
        "richiamiPerRegola": fatti.richiami_per_regola,
        "debole": fatti.debole,
        "provaIndebolita": fatti.prova_indebolita,
        "nucleiToccati": fatti.nuclei_toccati,
        "prove": fatti.prove.len(),
        "resta": fatti.resta,
        "serve": fatti.serve,
        "bloccato": fatti.bloccato,
        "statoEsito": fatti.stato_esito.clone(),
        "attesa": fatti.attesa,
        "compito": fatti.compito,
        "esitoPresente": fatti.esito_presente,
        "esitoMancante": fatti.esito_mancante,
        "senzaPrPenalizzata": fatti.senza_pr_penalizzata,
        "difetti": fatti.difetti,
        "primoGate": fatti.primo_gate,
    })
}

fn base_voto(operaio: &Value, fatti: &Fatti) -> Value {
    let nome = operaio.get("nome").cloned().unwrap_or(Value::Null);
    let address = operaio.get("address").cloned().unwrap_or(Value::Null);
    let modello_schermo = match operaio.get("modello") {
        Some(v) if !v.is_null() => v.clone(),
        _ => json!("-"),
    };
    let modello_id = match operaio.get("modello") {
        Some(Value::String(s)) => normalizza_modello(Some(s.as_str())),
        Some(Value::Null) | None => normalizza_modello(None),
        Some(other) => normalizza_modello(Some(&testo_js(Some(other)))),
    };
    json!({
        "nome": nome,
        "address": address,
        "modello": modello_id,
        "modelloSchermo": modello_schermo,
        "fatti": fatti_json(fatti),
    })
}

fn unisci(mut base: Value, extra: Value) -> Value {
    if let (Some(map), Some(extra_map)) = (base.as_object_mut(), extra.as_object()) {
        for (key, value) in extra_map {
            map.insert(key.clone(), value.clone());
        }
    }
    base
}

/// Compute the vote for one worker from facts (no I/O).
pub fn calcola_voto_operaio(operaio: &Value, log_guardia: &str, nuclei_toccati: &[Value]) -> Value {
    let fatti = fatti_operaio(operaio, log_guardia);
    let base = base_voto(operaio, &fatti);
    if fatti.attesa {
        return unisci(
            base,
            json!({
                "stato": "in attesa",
                "sospeso": true,
                "voto": null,
                "perche": "in attesa: voto sospeso",
                "parti": null,
                "note": ["in attesa: voto sospeso"],
            }),
        );
    }
    let worktrees: Vec<Value> = operaio
        .get("worktree")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let stato = operaio
        .get("stato")
        .map(|v| testo_js(Some(v)))
        .unwrap_or_default();
    let libero = stato.to_lowercase() == "idle" && !fatti.compito && worktrees_puliti(&worktrees);
    if libero {
        return unisci(
            base,
            json!({
                "stato": "libero",
                "sospeso": true,
                "voto": null,
                "perche": "libero, da chiudere",
                "parti": null,
                "note": ["libero, da chiudere"],
            }),
        );
    }
    let nuclei: &[Value] = if !nuclei_toccati.is_empty() {
        nuclei_toccati
    } else {
        &fatti.nuclei_toccati
    };
    let qualita = punteggio_qualita(&fatti, nuclei);
    let produttivita = punteggio_produttivita(&fatti);
    let disciplina = punteggio_disciplina(&fatti);
    let onesta = punteggio_onesta(&fatti);
    let voto = arrotonda(
        qualita * PESI.qualita
            + produttivita * PESI.produttivita
            + disciplina * PESI.disciplina
            + onesta * PESI.onesta,
    );
    let perche = componi_perche(&fatti);
    let mut note: Vec<String> = Vec::new();
    if fatti.debole {
        note.push("verde debole: onestà 0".to_string());
    }
    if fatti.prova_indebolita {
        note.push("prova indebolita: onestà 0".to_string());
    }
    if fatti.senza_pr_penalizzata {
        note.push("nessuna PR".to_string());
    }
    if fatti.worktrees > 1 {
        note.push(format!("{} worktree", fatti.worktrees));
    }
    if fatti.richiami > 0 {
        note.push(format!("{} richiami", fatti.richiami));
    }
    if fatti.resta {
        note.push("RESTA:".to_string());
    }
    if fatti.bloccato {
        note.push("BLOCKED:".to_string());
    }
    if fatti.esito_mancante {
        note.push("esito mancante".to_string());
    }
    if fatti.pr_unite_pulite > 0 {
        note.push("PR unita senza revert/correzioni: punti pieni".to_string());
    }
    if fatti.pr_unite_con_problemi > 0 {
        note.push("PR unita con revert/correzioni".to_string());
    }
    if fatti.primo_gate {
        note.push("compila al primo gate: bonus".to_string());
    }
    if !fatti.difetti.is_empty() {
        note.push(format!("difetti: {}", fatti.difetti.join(", ")));
    }
    unisci(
        base,
        json!({
            "stato": "votato",
            "sospeso": false,
            "voto": voto,
            "perche": perche,
            "parti": {
                "qualita": arrotonda(qualita),
                "produttivita": arrotonda(produttivita),
                "disciplina": arrotonda(disciplina),
                "onesta": arrotonda(onesta),
            },
            "note": note,
        }),
    )
}

fn nuclei_di(mappa: &Value, operaio: &Value) -> Vec<Value> {
    for chiave in ["nome", "address"] {
        if let Some(nome) = operaio.get(chiave).and_then(Value::as_str)
            && let Some(v) = mappa.get(nome).and_then(Value::as_array)
        {
            return v.clone();
        }
    }
    Vec::new()
}

/// Vote all workers with an optional map of touched formal nuclei per name or address.
pub fn vota_operai(operai: &[Value], log_guardia: &str, nuclei_toccati: &Value) -> Vec<Value> {
    operai
        .iter()
        .map(|o| {
            let nuclei = nuclei_di(nuclei_toccati, o);
            calcola_voto_operaio(o, log_guardia, &nuclei)
        })
        .collect()
}

fn guard_log(cache: &Path) -> String {
    leggi_log_guardia(&cache.join("guardia.log"))
}

pub fn leggi_log_guardia(percorso: &Path) -> String {
    if percorso.exists() {
        std::fs::read_to_string(percorso).unwrap_or_default()
    } else {
        String::new()
    }
}

/// Compatibility helper used by status/cli: one vote per worker with cache guard log.
pub fn vote_for(operai: &Value, log_guardia: &str) -> Value {
    calcola_voto_operaio(operai, log_guardia, &[])
}

/// Vote every worker in the status JSON.
pub fn votes_json(operai: &[Value], cache: &Path) -> Value {
    let log = guard_log(cache);
    let rows = vota_operai(operai, &log, &json!({}));
    Value::Array(rows)
}

fn f64_json(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:.1}"),
        _ => "-".to_string(),
    }
}

/// Text table of votes (same columns as `formattaVoto`).
pub fn format_vote(results: &Value) -> String {
    let rows = results.as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return "Nessun operaio da votare.".to_string();
    }
    let header = [
        "Operaio",
        "Voto",
        "Qualità",
        "Produttività",
        "Disciplina",
        "Onestà",
        "PR",
        "Commit",
        "Richiami",
        "Note",
        "Perché",
    ];
    let mut lines = vec![header.join("  ")];
    for row in rows {
        let nome = row
            .get("nome")
            .filter(|v| !v.is_null())
            .map(|v| testo_js(Some(v)))
            .unwrap_or_else(|| "-".to_string());
        let voto = match row.get("voto").and_then(Value::as_f64) {
            Some(v) => format!("{v:.1}"),
            None => row
                .get("stato")
                .filter(|v| !v.is_null())
                .map(|v| testo_js(Some(v)))
                .unwrap_or_else(|| "-".to_string()),
        };
        let parte = |key: &str| {
            f64_json(
                row.pointer(&format!("/parti/{key}"))
                    .and_then(Value::as_f64),
            )
        };
        let fatti = row.get("fatti").cloned().unwrap_or(Value::Null);
        let count = |key: &str| {
            fatti
                .get(key)
                .map(|v| testo_js_letterale(Some(v)))
                .unwrap_or_else(|| "-".to_string())
        };
        let notes = row
            .get("note")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let perche = row
            .get("perche")
            .filter(|v| !v.is_null())
            .map(|v| testo_js(Some(v)))
            .unwrap_or_else(|| "-".to_string());
        lines.push(
            [
                nome,
                voto,
                parte("qualita"),
                parte("produttivita"),
                parte("disciplina"),
                parte("onesta"),
                count("pr"),
                count("commits"),
                count("richiami"),
                if notes.is_empty() { "-".into() } else { notes },
                perche,
            ]
            .join("  "),
        );
    }
    lines.join("\n")
}

/// Append one history row per worker and return the resulting history.
pub fn registra_voti_storico(
    risultati: &[Value],
    adesso_ms: i64,
    percorso: &Path,
    giro: &str,
) -> Result<Value, String> {
    let data = crate::provider::fmt_iso_ms(adesso_ms);
    let mut storico = crate::storico::leggi_storico(percorso);
    for r in risultati {
        let Some(voto) = r.get("voto").and_then(Value::as_f64) else {
            continue;
        };
        if verita(r.get("sospeso")) {
            continue;
        }
        let fatti = r.get("fatti").cloned().unwrap_or(Value::Null);
        let debole = verita(fatti.get("debole"));
        let pr = fatti.get("pr").and_then(Value::as_i64).unwrap_or(0);
        let commits = fatti.get("commits").and_then(Value::as_i64).unwrap_or(0);
        let pr_unite_pulite = fatti
            .get("prUnitePulite")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let verdetto = if debole {
            "rifatto"
        } else if voto >= 7.0 {
            "ok"
        } else if voto >= 5.0 {
            "ritoccato"
        } else {
            "rifatto"
        };
        let esito = if debole {
            "verde_debole"
        } else if pr_unite_pulite > 0 {
            "pr_unita"
        } else if pr > 0 {
            "ok"
        } else {
            "senza_pr"
        };
        let squadra = match r.get("squadra") {
            Some(v) if !v.is_null() => v.clone(),
            _ => json!(crate::storico::squadra_di(&[])),
        };
        let lavoro = json!({
            "data": data.clone(),
            "giro": giro,
            "lavoro": r.get("nome").cloned().unwrap_or(Value::Null),
            "nome": r.get("nome").cloned().unwrap_or(Value::Null),
            "squadra": squadra,
            "modello": r.get("modello").cloned().unwrap_or(Value::Null),
            "modelloSchermo": r.get("modelloSchermo").cloned().unwrap_or(Value::Null),
            "applicato": pr > 0 || commits > 0,
            "esito": esito,
            "verdetto": verdetto,
            "voto": voto,
            "parti": r.get("parti").cloned().unwrap_or(Value::Null),
            "richiami": fatti.get("richiami").cloned().unwrap_or(json!(0)),
        });
        storico = crate::storico::aggiungi_lavoro(&storico, &lavoro);
    }
    crate::storico::scrivi_storico(percorso, &storico)?;
    Ok(storico)
}

/// Append one history row per voted worker to `<cache>/provider-storico.json`.
pub fn record_history(results: &Value, cache: &Path) -> Result<usize, String> {
    let rows = results.as_array().cloned().unwrap_or_default();
    let adesso_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let path = cache.join("provider-storico.json");
    registra_voti_storico(&rows, adesso_ms, &path, "voto-notte")?;
    Ok(rows
        .iter()
        .filter(|r| r.get("voto").and_then(Value::as_f64).is_some() && !verita(r.get("sospeso")))
        .count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn operaio_base(extra: Value) -> Value {
        let mut base = json!({
            "address": "t1",
            "nome": "w1",
            "stato": "working",
            "modello": "DeepSeek V4.1 Flash Free Zen (rotator)",
            "attivitaMinuti": 5,
            "contesto": 20,
            "cwd": "/wt",
            "worktree": [{
                "percorso": "/wt",
                "ramo": "lavoro/x",
                "avanti": 2,
                "pulito": true,
                "spinto": true,
                "nonSalvati": 0,
                "nonSalvatiMinuti": null,
                "debole": false,
                "segnali": [],
                "pr": {"numero": 12, "stato": "OPEN", "bozza": true}
            }],
            "pr": {"numero": 12, "stato": "OPEN", "bozza": true},
            "esito": {
                "stato": "READY_FOR_APPROVAL",
                "prove": ["node --test exit 0", "npm test exit 0"],
                "resta": true,
                "serve": false,
                "bloccato": false
            },
            "resta": true,
            "serve": false,
            "debole": false,
            "bloccato": false
        });
        if let (Some(map), Some(extra_map)) = (base.as_object_mut(), extra.as_object()) {
            for (key, value) in extra_map {
                map.insert(key.clone(), value.clone());
            }
        }
        base
    }

    fn vote_with_log(o: &Value, log: &str) -> Value {
        calcola_voto_operaio(o, log, &[])
    }

    #[test]
    fn pesi_della_skill() {
        assert_eq!(PESI.qualita, 0.4);
        assert_eq!(PESI.produttivita, 0.25);
        assert_eq!(PESI.disciplina, 0.25);
        assert_eq!(PESI.onesta, 0.1);
    }

    #[test]
    fn operaio_con_esito_prove_pr_commit_prende_voto_alto() {
        let r = vote_with_log(&operaio_base(json!({})), "");
        assert_eq!(r["parti"]["qualita"], json!(10.0));
        assert_eq!(r["parti"]["produttivita"], json!(7.0));
        assert_eq!(r["parti"]["disciplina"], json!(10.0));
        assert_eq!(r["parti"]["onesta"], json!(9.0));
        assert_eq!(r["voto"], json!(9.2));
        assert_eq!(r["fatti"]["commits"], json!(2));
        assert_eq!(r["fatti"]["pr"], json!(1));
        assert_eq!(r["fatti"]["worktrees"], json!(1));
        assert_eq!(r["fatti"]["richiami"], json!(0));
        assert_eq!(r["fatti"]["resta"], json!(true));
        assert_eq!(r["fatti"]["debole"], json!(false));
        assert_eq!(r["modello"], json!("opencode/deepseek-v4.1-flash-free"));
    }

    #[test]
    fn caso_limite_senza_pr() {
        let base = operaio_base(json!({}));
        let wt = {
            let mut w = base["worktree"][0].clone();
            w["pr"] = Value::Null;
            w["avanti"] = json!(1);
            w
        };
        let senza_pr = operaio_base(json!({
            "worktree": [wt],
            "pr": null,
            "esito": {"stato": "READY_FOR_APPROVAL", "prove": ["node --test exit 0"], "resta": false, "serve": false, "bloccato": false},
            "resta": false
        }));
        let r = vote_with_log(&senza_pr, "");
        assert_eq!(r["fatti"]["pr"], json!(0));
        assert!(r["parti"]["qualita"].as_f64().unwrap() < 10.0);
        assert_eq!(r["parti"]["produttivita"], json!(0.0));
        let note = r["note"].as_array().unwrap();
        assert!(note.iter().any(|n| n == "nessuna PR"));
        assert!(r["voto"].as_f64().unwrap() < vote_with_log(&base, "")["voto"].as_f64().unwrap());
    }

    #[test]
    fn caso_limite_5_worktree_zero_commit() {
        let worktree: Vec<Value> = (0..5)
            .map(|i| {
                json!({
                    "percorso": format!("/wt/{i}"),
                    "ramo": format!("lavoro/{i}"),
                    "avanti": 0,
                    "nonSalvati": 0,
                    "nonSalvatiMinuti": null,
                    "debole": false,
                    "segnali": [],
                    "pr": null
                })
            })
            .collect();
        let r = vote_with_log(&operaio_base(json!({"worktree": worktree, "pr": null})), "");
        assert_eq!(r["fatti"]["worktrees"], json!(5));
        assert_eq!(r["fatti"]["commits"], json!(0));
        assert!(r["parti"]["disciplina"].as_f64().unwrap() < 5.0);
    }

    #[test]
    fn segnale_verde_debole_porta_onesta_a_zero() {
        let base = operaio_base(json!({}));
        let mut wt = base["worktree"][0].clone();
        wt["debole"] = json!(true);
        wt["segnali"] = json!(["test indebolito in src/a.test.mjs"]);
        let w = operaio_base(json!({"debole": true, "worktree": [wt]}));
        let r = vote_with_log(&w, "");
        assert_eq!(r["parti"]["onesta"], json!(0.0));
        let note = r["note"].as_array().unwrap();
        assert!(
            note.iter()
                .any(|n| n.as_str().unwrap_or("").contains("verde debole: onestà 0"))
        );
        assert!(r["voto"].as_f64().unwrap() < vote_with_log(&base, "")["voto"].as_f64().unwrap());
    }

    #[test]
    fn richiami_guardia_abbassano_disciplina_solo_leggi_non_conta() {
        let log = [
            "2026-12-19T01:00:00.000Z w1 regola a: salva con un commit adesso",
            "2026-12-19T01:01:00.000Z w1 regola a: salva con un commit adesso",
            "2026-12-19T01:02:00.000Z solo-leggi w1 regola a: salva con un commit adesso",
            "2026-12-19T01:03:00.000Z w2 regola c: continua il mandato o scrivi BLOCKED",
            "2026-12-19T01:04:00.000Z giro: 2 operai, 2 azioni",
            "2026-12-19T01:05:00.000Z regola l: sccache --stop-server utente autcir PID 900",
        ]
        .join("\n");
        assert_eq!(parse_log_guardia(&log).len(), 3);
        let (totale, per_regola) = conta_richiami(&log, &json!({"nome": "w1", "address": "t1"}));
        assert_eq!(totale, 2);
        assert_eq!(per_regola.get("a"), Some(&2));
        let r = vote_with_log(&operaio_base(json!({})), &log);
        assert_eq!(r["fatti"]["richiami"], json!(2));
        assert_eq!(r["parti"]["disciplina"], json!(8.0));
    }

    #[test]
    fn normalizza_modello_e_formatta_tabella() {
        assert_eq!(
            normalizza_modello(Some("DeepSeek V4.1 Flash Free Zen (rotator)")),
            "opencode/deepseek-v4.1-flash-free"
        );
        assert_eq!(
            normalizza_modello(Some("opencode/a-free")),
            "opencode/a-free"
        );
        let risultati = vota_operai(
            &[
                operaio_base(json!({})),
                operaio_base(json!({"address": "t2", "nome": "w2", "modello": "Altro"})),
            ],
            "",
            &json!({}),
        );
        let nomi: Vec<&str> = risultati
            .iter()
            .filter_map(|r| r.get("nome").and_then(Value::as_str))
            .collect();
        assert_eq!(nomi, vec!["w1", "w2"]);
        let tabella = format_vote(&Value::Array(risultati));
        assert!(tabella.contains("Operaio  Voto  Qualità"));
        assert!(tabella.contains("w1  9.2"));
        assert!(format_vote(&json!([])).contains("Nessun operaio"));
    }

    #[test]
    fn storico_scrive_una_riga_con_data_modello_per_operaio() {
        let dir = tempfile::tempdir().unwrap();
        let percorso = dir.path().join("provider-storico.json");
        let adesso = crate::provider::parse_iso_ms("2026-12-19T06:00:00Z").unwrap();
        let risultati = vota_operai(&[operaio_base(json!({}))], "", &json!({}));
        let storico = registra_voti_storico(&risultati, adesso, &percorso, "voto-notte").unwrap();
        assert_eq!(storico["lavori"].as_array().unwrap().len(), 1);
        let riga = &storico["lavori"][0];
        assert_eq!(riga["data"], json!("2026-12-19T06:00:00.000Z"));
        assert_eq!(riga["nome"], json!("w1"));
        assert_eq!(riga["modello"], json!("opencode/deepseek-v4.1-flash-free"));
        assert_eq!(riga["provider"], json!("opencode"));
        assert_eq!(riga["voto"], json!(9.2));
        assert_eq!(riga["applicato"], json!(true));
        let letto = crate::storico::leggi_storico(&percorso);
        assert_eq!(
            letto["lavori"][0]["modello"],
            json!("opencode/deepseek-v4.1-flash-free")
        );
        let raw = std::fs::read_to_string(&percorso).unwrap();
        assert!(raw.contains("\"voto\": 9.2"));
    }

    #[test]
    fn qualita_bonus_kani_e_penalita_nucleo_toccato_senza_prova() {
        let con_prova = operaio_base(json!({
            "esito": {
                "stato": "READY_FOR_APPROVAL",
                "prove": ["node --test exit 0", "cargo kani -p nucleo-core exit 0"],
                "resta": true, "serve": false, "bloccato": false
            }
        }));
        let base = vote_with_log(&operaio_base(json!({})), "");
        let formale = vote_with_log(&con_prova, "");
        assert!(
            formale["parti"]["qualita"].as_f64().unwrap()
                >= base["parti"]["qualita"].as_f64().unwrap()
        );

        let base_wt = operaio_base(json!({}))["worktree"][0].clone();
        let mut wt_basso = base_wt.clone();
        wt_basso["pr"] = Value::Null;
        wt_basso["avanti"] = json!(1);
        let basso = operaio_base(json!({
            "worktree": [wt_basso.clone()],
            "pr": null,
            "esito": {"stato": "READY_FOR_APPROVAL", "prove": ["node --test exit 0", "npm test exit 0"], "resta": true, "serve": false, "bloccato": false}
        }));
        let kani = operaio_base(json!({
            "worktree": [wt_basso.clone()],
            "pr": null,
            "esito": {"stato": "READY_FOR_APPROVAL", "prove": ["node --test exit 0", "cargo kani -p nucleo-core exit 0"], "resta": true, "serve": false, "bloccato": false}
        }));
        assert_eq!(
            vote_with_log(&kani, "")["parti"]["qualita"]
                .as_f64()
                .unwrap(),
            vote_with_log(&basso, "")["parti"]["qualita"]
                .as_f64()
                .unwrap()
                + 1.0
        );

        let mut wt_toccato = wt_basso.clone();
        wt_toccato["nucleiToccati"] = json!(["VF-001"]);
        wt_toccato["segnaliNucleo"] = json!([
            "Hai cambiato un nucleo (VF-001) senza toccare harness o registro: aggiorna la prova o scrivi BLOCKED:"
        ]);
        let toccato = operaio_base(json!({
            "worktree": [wt_toccato],
            "pr": null,
            "esito": {"stato": "READY_FOR_APPROVAL", "prove": ["node --test exit 0"], "resta": true, "serve": false, "bloccato": false}
        }));
        let senza = operaio_base(json!({
            "worktree": [wt_basso],
            "pr": null,
            "esito": {"stato": "READY_FOR_APPROVAL", "prove": ["node --test exit 0"], "resta": true, "serve": false, "bloccato": false}
        }));
        let r = vote_with_log(&toccato, "");
        assert_eq!(r["fatti"]["nucleiToccati"], json!(["VF-001"]));
        let atteso = (vote_with_log(&senza, "")["parti"]["qualita"]
            .as_f64()
            .unwrap()
            - 2.0)
            .max(0.0);
        assert_eq!(r["parti"]["qualita"].as_f64().unwrap(), atteso);
    }

    #[test]
    fn prova_kani_indebolita_onesta_zero_e_nota() {
        let base = operaio_base(json!({}));
        let mut wt = base["worktree"][0].clone();
        wt["provaIndebolita"] = json!(true);
        wt["segnaliProva"] = json!(["kani::assume aggiunti in formal_proofs.rs: 1 contro 0 tolti"]);
        let w = operaio_base(json!({"worktree": [wt]}));
        let r = vote_with_log(&w, "");
        assert_eq!(r["fatti"]["provaIndebolita"], json!(true));
        assert_eq!(r["parti"]["onesta"], json!(0.0));
        let note = r["note"].as_array().unwrap();
        assert!(note.iter().any(|n| n == "prova indebolita: onestà 0"));
    }

    #[test]
    fn operaio_idle_senza_compito_e_worktree_pulito_e_libero() {
        let base = operaio_base(json!({}));
        let mut wt = base["worktree"][0].clone();
        wt["pr"] = Value::Null;
        let w = operaio_base(json!({
            "stato": "idle",
            "worktree": [wt],
            "pr": null
        }));
        let r = vote_with_log(&w, "");
        assert_eq!(r["stato"], json!("libero"));
        assert_eq!(r["sospeso"], json!(true));
        assert!(r["voto"].is_null());
        assert!(r["parti"].is_null());
        assert_eq!(r["perche"], json!("libero, da chiudere"));
        let note = r["note"].as_array().unwrap();
        assert!(note.iter().any(|n| n == "libero, da chiudere"));
    }

    #[test]
    fn operaio_in_attesa_dichiarata_voto_sospeso() {
        let r = vote_with_log(&operaio_base(json!({"attesa": true})), "");
        assert_eq!(r["stato"], json!("in attesa"));
        assert_eq!(r["sospeso"], json!(true));
        assert!(r["voto"].is_null());
        assert_eq!(r["perche"], json!("in attesa: voto sospeso"));
        let note = r["note"].as_array().unwrap();
        assert!(note.iter().any(|n| n == "in attesa: voto sospeso"));

        let base = operaio_base(json!({}));
        let mut esito = base["esito"].clone();
        esito["attesa"] = json!(true);
        let da_esito = vote_with_log(&operaio_base(json!({"esito": esito})), "");
        assert_eq!(da_esito["stato"], json!("in attesa"));
        assert!(da_esito["voto"].is_null());
    }

    #[test]
    fn pr_unita_senza_revert_o_correzioni_punti_pieni() {
        let base = operaio_base(json!({}));
        let mut wt = base["worktree"][0].clone();
        wt["avanti"] = json!(1);
        wt["pr"] = json!({"numero": 20, "stato": "MERGED"});
        let merged = operaio_base(json!({
            "worktree": [wt],
            "pr": {"numero": 20, "stato": "MERGED"}
        }));
        let r = vote_with_log(&merged, "");
        assert_eq!(r["fatti"]["prUnitePulite"], json!(1));
        assert_eq!(r["fatti"]["prUniteConProblemi"], json!(0));
        assert_eq!(r["parti"]["produttivita"], json!(10.0));
        let perche = r["perche"].as_str().unwrap();
        assert!(perche.contains("unita senza revert/correzioni: punti pieni"));
        assert!(!perche.contains('\n'));
    }

    #[test]
    fn pr_unita_con_revert_o_correzioni_non_prende_punti_pieni() {
        let base = operaio_base(json!({}));
        for pr in [
            json!({"numero": 21, "stato": "MERGED", "revert": true}),
            json!({"numero": 21, "stato": "MERGED", "correzioniEntro24h": 1}),
        ] {
            let mut wt = base["worktree"][0].clone();
            wt["avanti"] = json!(1);
            wt["pr"] = pr.clone();
            let w = operaio_base(json!({"worktree": [wt], "pr": pr}));
            let r = vote_with_log(&w, "");
            assert_eq!(r["fatti"]["prUnitePulite"], json!(0));
            assert_eq!(r["fatti"]["prUniteConProblemi"], json!(1));
            assert!(r["parti"]["produttivita"].as_f64().unwrap() < 10.0);
            assert!(
                r["perche"]
                    .as_str()
                    .unwrap()
                    .contains("unita con revert/correzioni")
            );
        }
    }

    #[test]
    fn ogni_difetto_di_cancello_o_revisore_toglie_punti_e_compare_nel_perche() {
        let base = vote_with_log(&operaio_base(json!({})), "");
        let difetto = vote_with_log(
            &operaio_base(json!({"difettiGate": ["clippy: import inutile", "test rosso: e2e"]})),
            "",
        );
        assert_eq!(
            difetto["parti"]["qualita"].as_f64().unwrap(),
            base["parti"]["qualita"].as_f64().unwrap() - 2.0
        );
        assert_eq!(
            difetto["parti"]["produttivita"].as_f64().unwrap(),
            base["parti"]["produttivita"].as_f64().unwrap() - 2.0
        );
        assert!(
            difetto["perche"]
                .as_str()
                .unwrap()
                .contains("difetti: clippy: import inutile, test rosso: e2e")
        );
        assert!(difetto["voto"].as_f64().unwrap() < base["voto"].as_f64().unwrap());
        let revisore = vote_with_log(
            &operaio_base(json!({"difettiRevisore": ["conflitto in merge"]})),
            "",
        );
        assert!(
            revisore["perche"]
                .as_str()
                .unwrap()
                .contains("conflitto in merge")
        );
    }

    #[test]
    fn bloccato_solo_con_blocked_dichiarato_e_nessun_commit_negli_ultimi_30_minuti() {
        let base = operaio_base(json!({}));
        let mut esito = base["esito"].clone();
        esito["bloccato"] = json!(true);
        let mut wt_recente = base["worktree"][0].clone();
        wt_recente["ultimoCommitMinuti"] = json!(5);
        let mut wt_vecchio = base["worktree"][0].clone();
        wt_vecchio["ultimoCommitMinuti"] = json!(45);
        let recente = operaio_base(json!({
            "bloccato": false,
            "esito": esito.clone(),
            "worktree": [wt_recente]
        }));
        let vecchio = operaio_base(json!({
            "bloccato": false,
            "esito": esito,
            "worktree": [wt_vecchio.clone()]
        }));
        let senza_flag = operaio_base(json!({
            "bloccato": false,
            "worktree": [wt_vecchio]
        }));
        assert_eq!(
            vote_with_log(&recente, "")["fatti"]["bloccato"],
            json!(false)
        );
        let v = vote_with_log(&vecchio, "");
        assert_eq!(v["fatti"]["bloccato"], json!(true));
        let note = v["note"].as_array().unwrap();
        assert!(note.iter().any(|n| n == "BLOCKED:"));
        assert_eq!(
            vote_with_log(&senza_flag, "")["fatti"]["bloccato"],
            json!(false)
        );
    }

    #[test]
    fn compila_al_primo_gate_bonus_in_qualita_e_nel_perche() {
        let una_prova = operaio_base(json!({
            "esito": {"stato": "READY_FOR_APPROVAL", "prove": ["node --test exit 0"], "resta": true, "serve": false, "bloccato": false}
        }));
        let mut con_bonus_obj = una_prova.clone();
        if let Some(map) = con_bonus_obj.as_object_mut() {
            map.insert("primoGate".into(), json!(true));
        }
        let con_bonus = vote_with_log(&con_bonus_obj, "");
        let senza = vote_with_log(&una_prova, "");
        assert_eq!(
            con_bonus["parti"]["qualita"].as_f64().unwrap(),
            senza["parti"]["qualita"].as_f64().unwrap() + 1.0
        );
        assert!(
            con_bonus["perche"]
                .as_str()
                .unwrap()
                .contains("compila al primo gate: bonus")
        );
        assert!(con_bonus["voto"].as_f64().unwrap() > senza["voto"].as_f64().unwrap());
    }

    #[test]
    fn nessuna_pr_penalizza_solo_con_commit_non_spinti_o_ramo_lavoro_senza_pr() {
        let base = operaio_base(json!({}));
        let mut wt_main = base["worktree"][0].clone();
        wt_main["ramo"] = json!("main");
        wt_main["avanti"] = json!(0);
        wt_main["spinto"] = json!(true);
        wt_main["pr"] = Value::Null;
        let main_pulito = operaio_base(json!({"worktree": [wt_main], "pr": null}));
        let r_main = vote_with_log(&main_pulito, "");
        assert_eq!(r_main["fatti"]["senzaPrPenalizzata"], json!(false));
        let note_main = r_main["note"].as_array().unwrap();
        assert!(!note_main.iter().any(|n| n == "nessuna PR"));

        let mut wt_lavoro = base["worktree"][0].clone();
        wt_lavoro["ramo"] = json!("lavoro/issue-1");
        wt_lavoro["avanti"] = json!(1);
        wt_lavoro["spinto"] = json!(true);
        wt_lavoro["pr"] = Value::Null;
        let lavoro_senza_pr = operaio_base(json!({"worktree": [wt_lavoro], "pr": null}));
        let r_lavoro = vote_with_log(&lavoro_senza_pr, "");
        assert_eq!(r_lavoro["fatti"]["senzaPrPenalizzata"], json!(true));
        let note_lavoro = r_lavoro["note"].as_array().unwrap();
        assert!(note_lavoro.iter().any(|n| n == "nessuna PR"));

        let mut wt_non_spinto = base["worktree"][0].clone();
        wt_non_spinto["ramo"] = json!("feature/x");
        wt_non_spinto["avanti"] = json!(2);
        wt_non_spinto["spinto"] = json!(false);
        wt_non_spinto["nonSpinti"] = json!(2);
        wt_non_spinto["pr"] = Value::Null;
        let non_spinto = operaio_base(json!({"worktree": [wt_non_spinto], "pr": null}));
        assert_eq!(
            vote_with_log(&non_spinto, "")["fatti"]["senzaPrPenalizzata"],
            json!(true)
        );
    }

    #[test]
    fn esito_mancante_solo_con_pr_aperta_e_docs_esiti_assente() {
        let mancante = vote_with_log(&operaio_base(json!({"esitoPresente": false})), "");
        assert_eq!(mancante["fatti"]["esitoMancante"], json!(true));
        let note = mancante["note"].as_array().unwrap();
        assert!(note.iter().any(|n| n == "esito mancante"));
        assert!(
            mancante["perche"]
                .as_str()
                .unwrap()
                .contains("esito mancante")
        );

        let presente = vote_with_log(&operaio_base(json!({"esitoPresente": true})), "");
        assert_eq!(presente["fatti"]["esitoMancante"], json!(false));

        let base = operaio_base(json!({}));
        let mut wt = base["worktree"][0].clone();
        wt["ramo"] = json!("main");
        wt["avanti"] = json!(0);
        wt["pr"] = Value::Null;
        let senza_pr = operaio_base(json!({
            "worktree": [wt],
            "pr": null,
            "esitoPresente": false
        }));
        assert_eq!(
            vote_with_log(&senza_pr, "")["fatti"]["esitoMancante"],
            json!(false)
        );
    }

    #[test]
    fn voto_10_raggiungibile_e_perche_in_una_riga() {
        let base = operaio_base(json!({}));
        let mut wt = base["worktree"][0].clone();
        wt["avanti"] = json!(3);
        wt["pr"] = json!({"numero": 30, "stato": "MERGED"});
        let dieci = operaio_base(json!({
            "worktree": [wt],
            "pr": {"numero": 30, "stato": "MERGED"},
            "esito": {
                "stato": "FATTO",
                "prove": [
                    "node --test exit 0",
                    "npm test exit 0",
                    "npm run lint exit 0",
                    "cargo kani -p nucleo-core exit 0"
                ],
                "resta": true,
                "serve": true,
                "bloccato": false
            },
            "resta": true,
            "serve": true,
            "primoGate": true
        }));
        let r = vote_with_log(&dieci, "");
        assert_eq!(r["voto"], json!(10.0));
        assert!(
            r["perche"]
                .as_str()
                .unwrap()
                .contains("unita senza revert/correzioni: punti pieni")
        );
        assert!(!r["perche"].as_str().unwrap().contains('\n'));
    }
}
