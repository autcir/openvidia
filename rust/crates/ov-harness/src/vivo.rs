//! Live TeamSwarm view (`vivo.mjs`): what workers are doing now from `hc`
//! output, round logs and local history. Pure parsing plus injected `hc`.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value, json};

pub const MINUTI_MASSIMI_PREDEFINITI: i64 = 30;
pub const RIGHE_ULTIME: usize = 5;
const LARGHEZZA_RIGA: usize = 150;

fn senza_ansi(testo: &str) -> String {
    let chars: Vec<char> = testo.chars().collect();
    let mut out = String::with_capacity(testo.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\u{1b}' {
            if i + 1 < chars.len() && chars[i + 1] == '[' {
                let mut j = i + 2;
                while j < chars.len() && !('@'..='~').contains(&chars[j]) {
                    j += 1;
                }
                if j < chars.len() {
                    i = j + 1;
                    continue;
                }
            } else if i + 1 < chars.len() && chars[i + 1] == ']' {
                let mut j = i + 2;
                while j < chars.len() && chars[j] != '\u{7}' {
                    j += 1;
                }
                if j < chars.len() {
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Machine of an hc address: `soliso/t26` is on soliso, `t8g` on this PC.
pub fn macchina_di(indirizzo: &str) -> String {
    match indirizzo.find('/') {
        Some(i) if i > 0 => indirizzo[..i].to_string(),
        _ => "questo PC".to_string(),
    }
}

/// Round and order from the worker folder: `…/giro-piani-1-1797772166914/piano-390[/copia]`.
pub fn giro_da_cartella(cwd: &str) -> Option<Value> {
    let mut search = 0usize;
    while let Some(pos) = cwd[search..].find("/giro-") {
        let seg_start = search + pos + 1;
        let rest = &cwd[seg_start..];
        let seg_end_rel = rest.find('/')?;
        let seg_end = seg_start + seg_end_rel;
        let segment = &cwd[seg_start..seg_end];
        if seg_end < cwd.len()
            && cwd[seg_end..].starts_with('/')
            && let Some(dash) = segment.rfind('-')
        {
            let lancio_txt = &segment[dash + 1..];
            if lancio_txt.len() >= 10
                && lancio_txt.chars().all(|c| c.is_ascii_digit())
                && let Ok(lancio) = lancio_txt.parse::<i64>()
            {
                let after = &cwd[seg_end + 1..];
                let ordine = after.split('/').next().unwrap_or("");
                if !ordine.is_empty() {
                    return Some(json!({
                        "giro": &segment[..dash],
                        "lancio": lancio,
                        "ordine": ordine,
                    }));
                }
            }
        }
        search = seg_start;
    }
    None
}

fn solo_simboli(riga: &str) -> bool {
    if riga.is_empty() {
        return true;
    }
    riga.chars().all(|c| {
        let code = c as u32;
        c.is_whitespace()
            || (0x2000..=0x206f).contains(&code)
            || (0x2190..=0x21ff).contains(&code)
            || (0x2500..=0x259f).contains(&code)
            || (0x25a0..=0x25ff).contains(&code)
            || (0x2800..=0x28ff).contains(&code)
            || (0x2b00..=0x2bff).contains(&code)
            || code == 0xfe0f
            || matches!(c, '-' | '_' | '=' | '+' | '.' | ':' | '·' | '•' | '|' | '┃')
    })
}

fn e_cornice(riga: &str) -> bool {
    let lower = riga.to_lowercase();
    if lower.contains("esc interrupt")
        || lower.contains("ctrl+p commands")
        || lower.contains("% used")
        || lower.contains("% cached")
        || lower.starts_with("[hc]")
        || lower.contains(" auto ·")
        || lower.starts_with('┃')
    {
        return true;
    }
    if lower.contains("ctrl+") && lower.contains(' ') {
        // ctrl+<letter> <something>
        if let Some(pos) = lower.find("ctrl+") {
            let rest: Vec<char> = lower[pos + 5..].chars().collect();
            if !rest.is_empty()
                && rest[0].is_ascii_alphabetic()
                && rest.get(1).is_some_and(|c| *c == ' ')
            {
                return true;
            }
        }
    }
    if lower.contains("cache") && lower.contains("ctrl") {
        return true;
    }
    if lower == "context" {
        return true;
    }
    if lower.ends_with("tokens") {
        return true;
    }
    if let Some(dopo) = lower.strip_prefix("mcp") {
        let after = dopo.chars().next();
        if after
            .map(|c| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(true)
        {
            return true;
        }
    }
    if lower.ends_with("connected") {
        return true;
    }
    if riga
        .chars()
        .all(|c| c.is_whitespace() || matches!(c, '┃' | '╹' | '▀' | '▄' | '■' | '⬝'))
    {
        return true;
    }
    if let Some(rest) = riga.strip_prefix('•') {
        let t = rest.trim_start();
        if !t.is_empty()
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        {
            return true;
        }
    }
    // ^[⠀-⣿\s]*\d+ thoughts
    {
        let mut idx = 0usize;
        let chars: Vec<char> = riga.chars().collect();
        while idx < chars.len() {
            let code = chars[idx] as u32;
            if chars[idx].is_whitespace() || (0x2800..=0x28ff).contains(&code) {
                idx += 1;
            } else {
                break;
            }
        }
        let digit_start = idx;
        while idx < chars.len() && chars[idx].is_ascii_digit() {
            idx += 1;
        }
        if idx > digit_start {
            let tail: String = chars[idx..].iter().collect();
            if tail.starts_with(" thoughts") {
                return true;
            }
        }
    }
    false
}

fn split_first_prima_di_spazi_lunghi(riga: &str) -> &str {
    let bytes = riga.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b' ' || bytes[i] == b'\t' {
            let mut j = i;
            while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
                j += 1;
            }
            if j - i >= 6 {
                return &riga[..i];
            }
            i = j;
        } else {
            i += 1;
        }
    }
    riga
}

/// Last useful lines of an OpenCode screen, without the side column.
pub fn righe_utili(schermo: &str, quante: usize) -> Vec<String> {
    let mut utili: Vec<String> = Vec::new();
    for grezza in senza_ansi(schermo).split('\n') {
        let con_spazi = grezza.replace('\t', " ");
        let trimmed = con_spazi.trim().trim_end_matches('\r').trim();
        let riga = split_first_prima_di_spazi_lunghi(trimmed).trim();
        if riga.is_empty() || solo_simboli(riga) || e_cornice(riga) {
            continue;
        }
        let out = if riga.chars().count() > LARGHEZZA_RIGA {
            let mut s: String = riga.chars().take(LARGHEZZA_RIGA - 1).collect();
            s.push('…');
            s
        } else {
            riga.to_string()
        };
        utili.push(out);
    }
    if utili.len() > quante {
        utili.split_off(utili.len() - quante)
    } else {
        utili
    }
}

#[derive(Clone, Debug, Default)]
pub struct ModelloRiga {
    pub agente: Option<String>,
    pub modello: Option<String>,
}

fn taglia_suffisso_provider(modello: &str) -> String {
    let lower = modello.to_lowercase();
    let mut cut = modello.len();
    for nome in ["opencode zen", "openvidia", "openrouter"] {
        if let Some(pos) = lower.find(&format!(" {nome}")) {
            let after_idx = pos + 1 + nome.len();
            let after = lower[after_idx..].chars().next();
            let after_ok = after
                .map(|c| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(true);
            if after_ok && pos < cut {
                cut = pos;
            }
        }
    }
    modello[..cut].trim().to_string()
}

/// Model and agent name from the bottom OpenCode line.
pub fn modello_da_riga(schermo: &str) -> ModelloRiga {
    let clean = senza_ansi(schermo);
    for r in clean.split('\n').rev() {
        let r = r.trim_end_matches('\r');
        let Some(pos) = r.find('┃') else {
            continue;
        };
        let mut rest = r[pos + '┃'.len_utf8()..].trim_start();
        if rest.is_empty() {
            continue;
        }
        let agente_len = rest
            .chars()
            .take_while(|c| !c.is_whitespace())
            .map(char::len_utf8)
            .sum::<usize>();
        if agente_len == 0 || agente_len >= rest.len() {
            continue;
        }
        let agente = rest[..agente_len].to_string();
        rest = rest[agente_len..].trim_start();
        if !rest.starts_with("auto") {
            continue;
        }
        rest = rest["auto".len()..].trim_start();
        let Some(after_dot) = rest.strip_prefix('·') else {
            continue;
        };
        let mut modello = after_dot.trim().to_string();
        if modello.is_empty() {
            continue;
        }
        // Optional trailing `· <token>`.
        if let Some(idx) = modello.rfind(" · ") {
            let tail = modello[idx + 3..].trim();
            if !tail.is_empty() && !tail.chars().any(char::is_whitespace) {
                modello = modello[..idx].trim().to_string();
            }
        }
        let modello = taglia_suffisso_provider(&modello);
        return ModelloRiga {
            agente: Some(agente),
            modello: Some(modello),
        };
    }
    ModelloRiga::default()
}

/// Context percentage: `(37%)` at the bottom or `26% used` in the side column.
pub fn contesto_da_schermo(schermo: &str) -> Option<i64> {
    let clean = senza_ansi(schermo);
    for r in clean.split('\n').rev() {
        let r = r.trim_end_matches('\r');
        // \( (\d{1,3})% \)
        let chars: Vec<char> = r.chars().collect();
        for i in 0..chars.len() {
            if chars[i] == '(' {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_digit() && j - (i + 1) < 3 {
                    j += 1;
                }
                if j > i + 1 && j + 1 < chars.len() && chars[j] == '%' && chars[j + 1] == ')' {
                    let s: String = chars[i + 1..j].iter().collect();
                    if let Ok(n) = s.parse::<i64>() {
                        return Some(n);
                    }
                }
            }
        }
        // (\d{1,3})% used
        for i in 0..chars.len() {
            if chars[i].is_ascii_digit() {
                let mut j = i;
                while j < chars.len() && chars[j].is_ascii_digit() && j - i < 3 {
                    j += 1;
                }
                let tail: String = chars[j..].iter().collect();
                if tail.to_lowercase().starts_with("% used") {
                    let s: String = chars[i..j].iter().collect();
                    if let Ok(n) = s.parse::<i64>() {
                        return Some(n);
                    }
                }
            }
        }
    }
    None
}

/// Minutes allowed, written in the order: «Time limit 25 minutes».
pub fn minuti_massimi_da_schermo(schermo: &str) -> Option<i64> {
    let clean = senza_ansi(schermo);
    let lower = clean.to_lowercase();
    let pos = lower.find("time limit")?;
    let mut chars = clean[pos + "time limit".len()..].chars().peekable();
    let mut skipped = 0;
    loop {
        match chars.peek() {
            Some(c) if c.is_ascii_digit() => break,
            Some(_) => {
                if skipped >= 12 {
                    return None;
                }
                chars.next();
                skipped += 1;
            }
            None => return None,
        }
    }
    let mut digits = String::new();
    while let Some(c) = chars.peek() {
        if c.is_ascii_digit() && digits.len() < 3 {
            digits.push(*c);
            chars.next();
        } else {
            break;
        }
    }
    if digits.is_empty() {
        return None;
    }
    let rest: String = chars.collect();
    let rest_lower = rest.trim_start().to_lowercase();
    if rest_lower.starts_with("min") {
        digits.parse::<i64>().ok()
    } else {
        None
    }
}

fn strip_list_marker(s: &str) -> String {
    let t = s.trim_start();
    if let Some(r) = t.strip_prefix('-') {
        return r.trim_start().to_string();
    }
    if let Some(r) = t.strip_prefix('*') {
        return r.trim_start().to_string();
    }
    t.to_string()
}

/// Goal line: `Goal:`/`GOAL:` if present, or the first requirement of the order.
pub fn goal_da_schermo(schermo: &str) -> Option<String> {
    let clean = senza_ansi(schermo);
    let righe: Vec<String> = clean
        .split('\n')
        .map(|r| {
            let t = r.trim().trim_end_matches('\r').trim();
            split_first_prima_di_spazi_lunghi(t).trim().to_string()
        })
        .collect();
    // 1. goal/obiettivo: text on one line
    for r in &righe {
        let t =
            r.trim_start_matches(|c: char| c == '-' || c == '*' || c == '#' || c.is_whitespace());
        let lower = t.to_lowercase();
        for label in ["goal", "obiettivo"] {
            if lower.starts_with(label) {
                let after_label = t[label.len()..].trim_start();
                if let Some(rest) = after_label.strip_prefix(':') {
                    let val = rest.trim();
                    if val.chars().count() >= 6 {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    // 2. heading goal/obiettivo alone, next line
    for i in 0..righe.len() {
        let t = righe[i]
            .trim_start_matches('#')
            .trim_start()
            .trim_end_matches(':')
            .trim();
        let lower = t.to_lowercase();
        if (lower == "goal" || lower == "obiettivo")
            && let Some(dopo) = righe[i + 1..]
                .iter()
                .find(|r| !r.is_empty() && !solo_simboli(r))
        {
            return Some(strip_list_marker(dopo).trim().to_string());
        }
    }
    // 3. Requirements heading, next list item
    for i in 0..righe.len() {
        if righe[i].trim().eq_ignore_ascii_case("requirements")
            && let Some(dopo) = righe[i + 1..].iter().find(|r| {
                let t = r.trim_start();
                (t.starts_with("- ") || t.starts_with("* ")) && t.len() > 2
            })
        {
            return Some(strip_list_marker(dopo).trim().to_string());
        }
    }
    None
}

#[derive(Clone, Debug, Default)]
pub struct Contatori {
    pub pensieri: i64,
    pub letture: i64,
    pub strumenti: i64,
}

impl Contatori {
    pub fn to_json(&self) -> Value {
        json!({
            "pensieri": self.pensieri,
            "letture": self.letture,
            "strumenti": self.strumenti,
        })
    }
}

/// OpenCode counters: `21 thoughts, 22 reads, 25 tools`.
pub fn contatori_da_schermo(schermo: &str) -> Option<Contatori> {
    let clean = senza_ansi(schermo);
    for r in clean.split('\n').rev() {
        let lower = r.to_lowercase();
        let Some(pos) = lower.find("thought") else {
            continue;
        };
        // Walk back from the word "thought" to the start of the digit run.
        let before = lower[..pos].trim_end();
        let digits: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        if digits.is_empty() {
            continue;
        }
        let pensieri = digits.parse::<i64>().unwrap_or(0);
        let mut letture = 0i64;
        let mut strumenti = 0i64;
        let after = &lower[pos + "thought".len()..];
        let after = after.strip_prefix('s').unwrap_or(after);
        let mut rest = after.trim_start();
        if let Some(r1) = rest.strip_prefix(',') {
            let r1 = r1.trim_start();
            let d: String = r1.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !d.is_empty() {
                if let Ok(n) = d.parse::<i64>() {
                    letture = n;
                }
                let tail = r1[d.len()..].trim_start();
                let tail_l = tail.to_lowercase();
                let tail_rest = if tail_l.starts_with("reads") {
                    &tail[5..]
                } else if tail_l.starts_with("read") {
                    &tail[4..]
                } else {
                    ""
                };
                rest = tail_rest;
                if let Some(r2) = rest.strip_prefix(',') {
                    let r2 = r2.trim_start();
                    let d2: String = r2.chars().take_while(|c| c.is_ascii_digit()).collect();
                    if let Ok(n) = d2.parse::<i64>() {
                        strumenti = n;
                    }
                }
            }
        }
        return Some(Contatori {
            pensieri,
            letture,
            strumenti,
        });
    }
    None
}

/// Whether the screen shows the worker writing files or only reading.
pub fn sta_scrivendo(schermo: &str) -> bool {
    let testo = senza_ansi(schermo);
    if testo.contains("Wrote file") {
        return true;
    }
    for r in testo.split('\n') {
        let mut line = r.trim().trim_end_matches('\r').trim();
        if let Some(rest) = line.strip_prefix('←') {
            line = rest.trim_start();
        } else if let Some(rest) = line.strip_prefix('→') {
            line = rest.trim_start();
        }
        for verb in ["Write", "Edit", "Patch"] {
            if let Some(rest) = line.strip_prefix(verb) {
                let rest = rest.trim_start();
                if rest.is_empty() || rest.starts_with(' ') {
                    let rest = rest.trim();
                    if let Some((_, ext)) = rest.rsplit_once('.')
                        && !ext.is_empty()
                        && ext.len() <= 6
                        && ext.chars().all(|c| c.is_ascii_alphanumeric())
                        && rest.split_whitespace().count() == 1
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn voce_registro<'a>(mappa: &'a mut BTreeMap<String, Value>, nome: &str) -> &'a mut Value {
    mappa.entry(nome.to_string()).or_insert_with(|| {
        json!({
            "ordine": nome,
            "file": [],
            "perche": null,
            "avviato": false,
            "cancello": null,
            "fine": null,
            "fermo": null
        })
    })
}

fn parse_linea_file(riga: &str) -> Option<(String, Vec<String>)> {
    // `<ordine>: <modello>: <file[, file]> [<voce>]`
    let (ordine, rest) = riga.split_once(": ")?;
    if ordine.is_empty() || ordine.chars().any(char::is_whitespace) {
        return None;
    }
    let (modello, resto) = rest.split_once(": ")?;
    if modello.is_empty() || modello.contains(char::is_whitespace) {
        return None;
    }
    let (lista, tail) = resto.split_once(" [")?;
    if !tail.ends_with(']') || tail[..tail.len() - 1].contains(']') {
        return None;
    }
    let files: Vec<String> = lista.split(", ").map(str::to_string).collect();
    if files
        .iter()
        .any(|f| f.is_empty() || f.chars().any(char::is_whitespace))
    {
        return None;
    }
    // modello allowed shapes: auto, provider/model or slug
    if modello != "auto"
        && !modello.contains('/')
        && !modello
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
    {
        return None;
    }
    Some((ordine.to_string(), files))
}

/// The launcher writes in English; logs of an older one are in Italian.
fn after_either<'a>(line: &'a str, english: &str, italian: &str) -> Option<&'a str> {
    line.strip_prefix(english)
        .or_else(|| line.strip_prefix(italian))
}

/// Lines printed by the round launcher: model choice, start, gate, end.
pub fn leggi_registro_giro(schermo: &str) -> Value {
    let mut mappa: BTreeMap<String, Value> = BTreeMap::new();
    for grezza in senza_ansi(schermo).split('\n') {
        let riga = grezza.trim();
        if riga.is_empty() {
            continue;
        }
        if let Some(rest) = after_either(riga, "start ", "avvio ") {
            let nome = rest.trim();
            if !nome.is_empty() && !nome.chars().any(char::is_whitespace) {
                let v = voce_registro(&mut mappa, nome);
                v["avviato"] = json!(true);
                v["fine"] = Value::Null;
                continue;
            }
        }
        if let Some(rest) = after_either(riga, "done ", "fine ")
            && let Some((nome, resto)) = rest.split_once(": ")
            && !nome.is_empty()
            && !nome.chars().any(char::is_whitespace)
        {
            let (stato, tail) = match resto.split_once(", ") {
                Some((a, b)) => (a, Some(b)),
                None => (resto, None),
            };
            let applied = matches!(stato, "applied" | "applicato");
            if applied || matches!(stato, "NOT applied" | "NON applicato") {
                let mut minuti: Option<i64> = None;
                let mut motivo: Option<String> = None;
                if let Some(t) = tail {
                    if let Some(n) = t.strip_suffix(" min") {
                        minuti = n.trim().parse::<i64>().ok();
                    } else if !t.is_empty() {
                        motivo = Some(t.to_string());
                    }
                }
                let v = voce_registro(&mut mappa, nome);
                v["fine"] = json!({
                    "applicato": applied,
                    "minuti": minuti,
                    "motivo": motivo,
                });
                continue;
            }
        }
        if let Some(rest) = after_either(riga, "gate ", "cancello ")
            && let Some((nome, resto)) = rest.split_once(": ")
        {
            if let Some(passo) = resto
                .strip_suffix(" red")
                .or_else(|| resto.strip_suffix(" rosso"))
            {
                let v = voce_registro(&mut mappa, nome);
                v["cancello"] = json!({"passo": passo, "esito": "rosso", "rimandato": false});
                continue;
            }
            if let Some(idx) = resto
                .rfind(" red, sending the errors back")
                .or_else(|| resto.rfind(" rosso, rimando gli errori all"))
            {
                let passo = &resto[..idx];
                let v = voce_registro(&mut mappa, nome);
                v["cancello"] = json!({"passo": passo, "esito": "rosso", "rimandato": true});
                continue;
            }
        }
        // fermo: `<ordine>: <modello> fermo (<motivo>); riprovo su un altro modello`
        if let Some((nome, resto)) = riga.split_once(": ") {
            if let Some((modello, after)) = resto.split_once(" fermo (")
                && let Some((motivo, tail)) = after.rsplit_once("); riprovo su un altro modello")
                && tail.is_empty()
            {
                let v = voce_registro(&mut mappa, nome);
                v["fermo"] = json!({"modello": modello, "motivo": motivo});
                continue;
            }
            // perche: `<ordine>: auto: ...«...>`
            if let Some(perche) = resto.strip_prefix("auto: ")
                && perche.contains('«')
                && perche.contains('»')
            {
                let v = voce_registro(&mut mappa, nome);
                v["perche"] = json!(perche.trim());
                continue;
            }
            if let Some((nome_ord, files)) = parse_linea_file(riga) {
                let v = voce_registro(&mut mappa, &nome_ord);
                v["file"] = json!(files);
                continue;
            }
        }
    }
    Value::Object(mappa.into_iter().collect::<Map<String, Value>>())
}

fn testo_di(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Simple wording for the current step from the round log and the worker screen.
pub fn passo_di(registro: Option<&Value>, schermo: &str, vivo: bool) -> Value {
    if let Some(reg) = registro {
        if let Some(fine) = reg.get("fine").filter(|f| !f.is_null()) {
            if fine
                .get("applicato")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return json!({
                    "codice": "applicato",
                    "testo": "Applicato: le modifiche sono entrate nel repo."
                });
            }
            let motivo = if let Some(can) = reg.get("cancello").filter(|c| !c.is_null()) {
                format!(
                    "il controllo «{}» è rimasto rosso",
                    testo_di(can.get("passo"))
                )
            } else if let Some(fermo) = reg.get("fermo").filter(|f| !f.is_null()) {
                format!(
                    "il modello si è fermato ({})",
                    testo_di(fermo.get("motivo"))
                )
            } else {
                let m = testo_di(fine.get("motivo"));
                if m.is_empty() {
                    "nessuna modifica valida è entrata nel repo".to_string()
                } else {
                    m
                }
            };
            return json!({
                "codice": "rifiutato",
                "testo": format!("Rifiutato: {motivo}.")
            });
        }
        if let Some(can) = reg.get("cancello").filter(|c| !c.is_null()) {
            let rimandato = can
                .get("rimandato")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let extra = if rimandato {
                ", gli errori sono stati rimandati all’operaio per correggere"
            } else {
                ""
            };
            return json!({
                "codice": "cancello",
                "testo": format!(
                    "Controllo «{}»: rosso{extra}.",
                    testo_di(can.get("passo"))
                )
            });
        }
    }
    if !vivo {
        return json!({"codice": "fermo", "testo": "Il terminale non risponde più."});
    }
    if sta_scrivendo(schermo) {
        return json!({"codice": "scrive", "testo": "Sta scrivendo i file dell’ordine."});
    }
    if let Some(c) = contatori_da_schermo(schermo)
        && (c.letture > 0 || c.strumenti > 0)
    {
        return json!({
            "codice": "legge",
            "testo": format!(
                "Sta studiando il codice: {} letture e {} strumenti usati finora, non ha ancora scritto.",
                c.letture, c.strumenti
            )
        });
    }
    json!({"codice": "avviato", "testo": "Avviato: ha appena ricevuto l’ordine."})
}

fn minuti_da(ms: Option<f64>, adesso_ms: i64) -> Option<i64> {
    let ms = ms.filter(|v| v.is_finite() && *v > 0.0)?;
    Some(((adesso_ms as f64 - ms) / 60_000.0).floor() as i64).map(|m| m.max(0))
}

pub fn e_operaio(t: &Value) -> bool {
    t.get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .starts_with("sq-")
}

fn iso_ms(ms: i64) -> String {
    crate::provider::fmt_iso_ms(ms)
}

fn estrai_ruolo_registrato(registro: Option<&Value>, chiave: &str) -> Option<String> {
    registro
        .and_then(|r| r.get(chiave))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn estrai_campo(registro: Option<&Value>, chiave: &str) -> Option<String> {
    registro
        .and_then(|r| r.get(chiave))
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// Everything shown by the page and panel. `hc(args)` returns the text of `hc <args>`.
pub struct VivoOpzioni<'a> {
    pub hc: &'a dyn Fn(&[&str]) -> Option<String>,
    pub adesso_ms: i64,
    pub storico: &'a [Value],
    pub operai_registrati: &'a Value,
    pub macchina_locale: String,
}

pub fn leggi_vivo(op: &VivoOpzioni<'_>) -> Value {
    let mut errori: Vec<String> = Vec::new();
    let lista: Option<Value> =
        (op.hc)(&["ls", "--json"]).and_then(|s| serde_json::from_str(&s).ok());
    let Some(lista) = lista.filter(|v| v.get("terminals").map(Value::is_array).unwrap_or(false))
    else {
        return json!({
            "aggiornato": iso_ms(op.adesso_ms),
            "disponibile": false,
            "errore": "Non riesco a leggere i terminali: il comando «hc» non risponde.",
            "macchine": [],
            "lavorano": [],
            "giri": [],
            "finiti": finiti_da_storico(op.storico, op.adesso_ms, 48),
            "errori": errori,
        });
    };
    let mut macchine: Vec<Value> = vec![json!({"nome": op.macchina_locale, "stato": "connected"})];
    if let Some(ms) = lista.get("machines").and_then(Value::as_array) {
        for m in ms {
            macchine.push(json!({
                "nome": m.get("name").cloned().unwrap_or(Value::Null),
                "stato": m.get("state").cloned().unwrap_or(Value::Null),
            }));
        }
    }
    for m in &macchine {
        let stato = m.get("stato").and_then(Value::as_str).unwrap_or("");
        if stato != "connected" {
            errori.push(format!(
                "La macchina {} non è collegata: i suoi giri non si vedono.",
                m.get("nome").and_then(Value::as_str).unwrap_or("")
            ));
        }
    }

    let terminals = lista
        .get("terminals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let operai: Vec<Value> = terminals.into_iter().filter(e_operaio).collect();
    let mut genitori: Vec<String> = Vec::new();
    for t in &operai {
        if let Some(p) = t.get("parent").and_then(Value::as_str)
            && !p.is_empty()
            && !genitori.iter().any(|g| g == p)
        {
            genitori.push(p.to_string());
        }
    }
    let mut registri_letti: BTreeMap<String, Value> = BTreeMap::new();
    for g in &genitori {
        let testo = (op.hc)(&["read", "--lines", "400", g]).unwrap_or_default();
        registri_letti.insert(g.clone(), leggi_registro_giro(&testo));
    }

    let mut lavorano: Vec<Value> = Vec::new();
    for t in &operai {
        let address = t.get("address").and_then(Value::as_str).unwrap_or("");
        let dettaglio: Value = (op.hc)(&["get", address, "--json"])
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({}));
        let schermo: Option<String> = (op.hc)(&["read", "--lines", "120", address]);
        let cwd = t
            .get("cwd")
            .and_then(Value::as_str)
            .or_else(|| dettaglio.get("cwd").and_then(Value::as_str))
            .unwrap_or("");
        let cartella = giro_da_cartella(cwd);
        let parent = t.get("parent").and_then(Value::as_str).unwrap_or("");
        let ordine_cartella = cartella
            .as_ref()
            .and_then(|c| c.get("ordine"))
            .and_then(Value::as_str);
        let registro = ordine_cartella
            .and_then(|ord| registri_letti.get(parent).and_then(|r| r.get(ord)).cloned());
        let nome = t.get("name").and_then(Value::as_str).unwrap_or("");
        let registrato = op.operai_registrati.get(nome);
        let testo_schermo = schermo.clone().unwrap_or_default();
        let minuti = minuti_da(
            dettaglio.get("created_ms").and_then(Value::as_f64),
            op.adesso_ms,
        );
        let massimi =
            minuti_massimi_da_schermo(&testo_schermo).unwrap_or(MINUTI_MASSIMI_PREDEFINITI);
        let mr = modello_da_riga(&testo_schermo);
        let stato = dettaglio
            .pointer("/status/state")
            .and_then(Value::as_str)
            .or_else(|| t.get("status").and_then(Value::as_str))
            .unwrap_or("sconosciuto")
            .to_string();
        let ordine = ordine_cartella
            .map(str::to_string)
            .or_else(|| estrai_ruolo_registrato(registrato, "ruolo"))
            .unwrap_or_else(|| nome.to_string());
        let file_reg = registro
            .as_ref()
            .and_then(|r| r.get("file"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let goal = if !file_reg.is_empty() {
            let files = file_reg
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("Scrivere {files}"))
        } else {
            goal_da_schermo(&testo_schermo)
        };
        let perche = registro
            .as_ref()
            .and_then(|r| r.get("perche"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let modello_id = perche
            .as_deref()
            .and_then(|p| {
                let a = p.find('«')?;
                let b = p[a + '«'.len_utf8()..].find('»')? + a + '«'.len_utf8();
                Some(p[a + '«'.len_utf8()..b].to_string())
            })
            .or_else(|| mr.modello.clone())
            .or_else(|| estrai_campo(registrato, "modello"));
        let giro_val = cartella
            .as_ref()
            .and_then(|c| c.get("giro"))
            .cloned()
            .or_else(|| {
                registrato
                    .and_then(|r| r.get("giro"))
                    .filter(|v| !v.is_null())
                    .cloned()
            })
            .unwrap_or(Value::Null);
        let ruolo = mr
            .agente
            .clone()
            .or_else(|| estrai_ruolo_registrato(registrato, "ruolo"))
            .unwrap_or_else(|| ordine.clone());
        let passo = passo_di(registro.as_ref(), &testo_schermo, schermo.is_some());
        let contesto = contesto_da_schermo(&testo_schermo);
        let attivita = contatori_da_schermo(&testo_schermo);
        let righe = righe_utili(&testo_schermo, RIGHE_ULTIME);
        let minuti_json = minuti.map(|m| json!(m)).unwrap_or(Value::Null);
        let in_ritardo = minuti.is_some_and(|m| m > massimi);
        let modello_schermo = mr.modello.clone().map(|s| json!(s)).unwrap_or(Value::Null);
        let modello_json = modello_id.clone().map(|s| json!(s)).unwrap_or(Value::Null);
        let perche_json = perche.clone().map(|s| json!(s)).unwrap_or(Value::Null);
        let goal_json = goal.clone().map(|s| json!(s)).unwrap_or(Value::Null);
        lavorano.push(json!({
            "indirizzo": address,
            "macchina": macchina_di(address),
            "terminale": nome,
            "giro": giro_val,
            "ordine": ordine,
            "ruolo": ruolo,
            "modello": modello_json,
            "modelloSchermo": modello_schermo,
            "perche": perche_json,
            "goal": goal_json,
            "file": file_reg,
            "minuti": minuti_json,
            "minutiMassimi": massimi,
            "inRitardo": in_ritardo,
            "stato": stato,
            "attivo": stato == "working",
            "passo": passo,
            "contesto": contesto.map(|n| json!(n)).unwrap_or(Value::Null),
            "attivita": attivita.as_ref().map(Contatori::to_json).unwrap_or(Value::Null),
            "righe": righe,
            "leggibile": schermo.is_some(),
            "genitore": t.get("parent").cloned().unwrap_or(Value::Null),
        }));
    }

    // Giri: grouped by round and machine; in progress until every order has its fine line.
    let mut giri: Vec<Value> = Vec::new();
    for (genitore, registro) in &registri_letti {
        let Some(obj) = registro.as_object() else {
            continue;
        };
        if obj.is_empty() {
            continue;
        }
        let mut ordini: Vec<Value> = Vec::new();
        for v in obj.values() {
            let ordine = v.get("ordine").and_then(Value::as_str).unwrap_or("");
            let fine = v.get("fine").filter(|f| !f.is_null());
            let avviato = v.get("avviato").and_then(Value::as_bool).unwrap_or(false);
            let esito = if let Some(f) = fine {
                if f.get("applicato").and_then(Value::as_bool).unwrap_or(false) {
                    "applicato"
                } else {
                    "rifiutato"
                }
            } else if avviato {
                "in corso"
            } else {
                "in coda"
            };
            let minuti = fine
                .and_then(|f| f.get("minuti"))
                .cloned()
                .unwrap_or(Value::Null);
            let motivo = if let Some(f) =
                fine.filter(|f| !f.get("applicato").and_then(Value::as_bool).unwrap_or(false))
            {
                if let Some(can) = v.get("cancello").filter(|c| !c.is_null()) {
                    Some(format!("controllo «{}» rosso", testo_di(can.get("passo"))))
                } else if let Some(fermo) = v.get("fermo").filter(|f| !f.is_null()) {
                    Some(format!("modello fermo: {}", testo_di(fermo.get("motivo"))))
                } else {
                    let m = testo_di(f.get("motivo"));
                    Some(if m.is_empty() {
                        "nessuna modifica valida".to_string()
                    } else {
                        m
                    })
                }
            } else {
                None
            };
            ordini.push(json!({
                "ordine": ordine,
                "esito": esito,
                "minuti": minuti,
                "motivo": motivo,
            }));
        }
        let nome_giro = lavorano
            .iter()
            .find(|l| l.get("genitore").and_then(Value::as_str) == Some(genitore.as_str()))
            .and_then(|l| l.get("giro"))
            .filter(|g| !g.is_null())
            .cloned()
            .unwrap_or_else(|| json!(genitore));
        let finito = ordini.iter().all(|o| {
            matches!(
                o.get("esito").and_then(Value::as_str),
                Some("applicato") | Some("rifiutato")
            )
        });
        let applicati = ordini
            .iter()
            .filter(|o| o.get("esito").and_then(Value::as_str) == Some("applicato"))
            .count();
        let rifiutati = ordini
            .iter()
            .filter(|o| o.get("esito").and_then(Value::as_str) == Some("rifiutato"))
            .count();
        giri.push(json!({
            "giro": nome_giro,
            "macchina": macchina_di(genitore),
            "genitore": genitore,
            "ordini": ordini,
            "finito": finito,
            "applicati": applicati,
            "rifiutati": rifiutati,
        }));
    }

    lavorano.sort_by(|a, b| {
        let aa = a.get("attivo").and_then(Value::as_bool).unwrap_or(false);
        let ba = b.get("attivo").and_then(Value::as_bool).unwrap_or(false);
        ba.cmp(&aa)
            .then_with(|| {
                let am = a.get("macchina").and_then(Value::as_str).unwrap_or("");
                let bm = b.get("macchina").and_then(Value::as_str).unwrap_or("");
                am.cmp(bm)
            })
            .then_with(|| {
                let ao = a.get("ordine").and_then(Value::as_str).unwrap_or("");
                let bo = b.get("ordine").and_then(Value::as_str).unwrap_or("");
                ao.cmp(bo)
            })
    });

    let mut finiti: Vec<Value> = giri
        .iter()
        .filter(|g| g.get("finito").and_then(Value::as_bool).unwrap_or(false))
        .cloned()
        .collect();
    finiti.extend(finiti_da_storico(op.storico, op.adesso_ms, 48));
    finiti.truncate(12);
    let giri_correnti: Vec<Value> = giri
        .into_iter()
        .filter(|g| !g.get("finito").and_then(Value::as_bool).unwrap_or(false))
        .collect();

    json!({
        "aggiornato": iso_ms(op.adesso_ms),
        "disponibile": true,
        "errore": Value::Null,
        "macchine": macchine,
        "lavorano": lavorano,
        "giri": giri_correnti,
        "finiti": finiti,
        "errori": errori,
    })
}

/// Finished rounds from local history: one per round and launch, with outcome per order.
pub fn finiti_da_storico(storico: &[Value], adesso_ms: i64, ore_massime: i64) -> Vec<Value> {
    struct Gruppo {
        giro: String,
        macchina: &'static str,
        genitore: Value,
        quando: i64,
        ordini: Vec<Value>,
    }
    let mut gruppi: Vec<(String, Gruppo)> = Vec::new();
    for l in storico {
        let quando = l
            .get("data")
            .and_then(Value::as_str)
            .and_then(crate::provider::parse_iso_ms);
        let Some(quando) = quando else {
            continue;
        };
        if adesso_ms - quando > ore_massime * 3_600_000 {
            continue;
        }
        let chiave = l
            .get("cartella")
            .and_then(Value::as_str)
            .or_else(|| l.get("giro").and_then(Value::as_str))
            .unwrap_or("");
        if chiave.is_empty() {
            continue;
        }
        let idx = match gruppi.iter().position(|(k, _)| k == chiave) {
            Some(i) => i,
            None => {
                gruppi.push((
                    chiave.to_string(),
                    Gruppo {
                        giro: l
                            .get("giro")
                            .and_then(Value::as_str)
                            .unwrap_or(chiave)
                            .to_string(),
                        macchina: "questo PC",
                        genitore: Value::Null,
                        quando,
                        ordini: Vec::new(),
                    },
                ));
                gruppi.len() - 1
            }
        };
        let g = &mut gruppi[idx].1;
        g.quando = g.quando.max(quando);
        let applicato = l.get("applicato").and_then(Value::as_bool).unwrap_or(false);
        let minuti = l
            .get("minuti")
            .and_then(|v| match v {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.parse::<f64>().ok(),
                _ => None,
            })
            .filter(|x| x.is_finite());
        let motivo = if applicato {
            None
        } else {
            spiega_esito(l.get("esito"))
        };
        g.ordini.push(json!({
            "ordine": l.get("lavoro").cloned().unwrap_or(Value::Null),
            "esito": if applicato { "applicato" } else { "rifiutato" },
            "minuti": minuti.map(|m| json!(m)).unwrap_or(Value::Null),
            "motivo": motivo,
        }));
    }
    gruppi.sort_by_key(|a| std::cmp::Reverse(a.1.quando));
    gruppi
        .into_iter()
        .map(|(_, g)| {
            let applicati = g
                .ordini
                .iter()
                .filter(|o| o.get("esito").and_then(Value::as_str) == Some("applicato"))
                .count();
            let rifiutati = g
                .ordini
                .iter()
                .filter(|o| o.get("esito").and_then(Value::as_str) == Some("rifiutato"))
                .count();
            json!({
                "giro": g.giro,
                "macchina": g.macchina,
                "genitore": g.genitore,
                "ordini": g.ordini,
                "finito": true,
                "finitoAlle": iso_ms(g.quando),
                "applicati": applicati,
                "rifiutati": rifiutati,
            })
        })
        .collect()
}

/// History outcome codes in plain words.
pub fn spiega_esito(esito: Option<&Value>) -> Option<String> {
    let code = match esito {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => return Some("motivo non registrato".into()),
        Some(other) => other.to_string(),
    };
    match code.as_str() {
        "non_applicato" => Some("il lavoro non ha superato i controlli".into()),
        "scaduto" => Some("il tempo è finito prima della consegna".into()),
        "quota_giornaliera" => Some("il modello ha finito la quota del giorno".into()),
        "limite_frequenza" => Some("il modello era al limite di richieste".into()),
        "errore_modello" => Some("il modello non ha risposto".into()),
        "ok" => None,
        _ => Some(code),
    }
}

/// Local history jobs; empty when missing or broken.
pub fn leggi_lavori_storico(percorso: &Path) -> Vec<Value> {
    let Ok(testo) = std::fs::read_to_string(percorso) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&testo) else {
        return Vec::new();
    };
    v.get("lavori")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub fn leggi_operai_registrati(percorso: &Path) -> Value {
    let Ok(testo) = std::fs::read_to_string(percorso) else {
        return json!({});
    };
    match serde_json::from_str::<Value>(&testo) {
        Ok(v) if v.is_object() => v,
        _ => json!({}),
    }
}

/// Text lines for the terminal panel: same information as the page.
pub fn righe_vivo(vivo: &Value) -> Vec<String> {
    if !vivo
        .get("disponibile")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return vec![
            vivo.get("errore")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            "Riprovo tra poco.".to_string(),
        ];
    }
    let mut fuori: Vec<String> = Vec::new();
    let lavorano = vivo
        .get("lavorano")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let ora = lavorano
        .iter()
        .filter(|l| l.get("attivo").and_then(Value::as_bool).unwrap_or(false))
        .count();
    fuori.push(if ora > 0 {
        format!("Al lavoro adesso: {ora}")
    } else {
        "Nessun operaio al lavoro adesso.".to_string()
    });
    for l in &lavorano {
        let attivo = l.get("attivo").and_then(Value::as_bool).unwrap_or(false);
        let ordine = l.get("ordine").and_then(Value::as_str).unwrap_or("");
        let macchina = l.get("macchina").and_then(Value::as_str).unwrap_or("");
        let indirizzo = l.get("indirizzo").and_then(Value::as_str).unwrap_or("");
        fuori.push(String::new());
        fuori.push(format!(
            "{} {ordine}  su {macchina} ({indirizzo})",
            if attivo { "▶" } else { "·" }
        ));
        let modello = l
            .get("modello")
            .and_then(Value::as_str)
            .unwrap_or("non letto");
        let perche = l.get("perche").and_then(Value::as_str);
        let perche_str = perche.map(|p| format!(", perché: {p}")).unwrap_or_default();
        fuori.push(format!("   modello: {modello}{perche_str}"));
        let minuti = l
            .get("minuti")
            .and_then(Value::as_i64)
            .map(|m| m.to_string())
            .unwrap_or_else(|| "?".into());
        let massimi = l.get("minutiMassimi").and_then(Value::as_i64).unwrap_or(0);
        let in_ritardo = l.get("inRitardo").and_then(Value::as_bool).unwrap_or(false);
        fuori.push(format!(
            "   da {minuti} min su {massimi} concessi{}",
            if in_ritardo { " (OLTRE IL TEMPO)" } else { "" }
        ));
        if let Some(goal) = l.get("goal").and_then(Value::as_str)
            && !goal.is_empty()
        {
            fuori.push(format!("   obiettivo: {goal}"));
        }
        let passo_testo = l
            .pointer("/passo/testo")
            .and_then(Value::as_str)
            .unwrap_or("");
        fuori.push(format!("   passo: {passo_testo}"));
        if let Some(righe) = l.get("righe").and_then(Value::as_array) {
            for r in righe {
                fuori.push(format!("     │ {}", r.as_str().unwrap_or("")));
            }
        }
    }
    let finiti = vivo
        .get("finiti")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !finiti.is_empty() {
        fuori.push(String::new());
        fuori.push("Giri finiti:".to_string());
        for g in &finiti {
            let giro = g.get("giro").and_then(Value::as_str).unwrap_or("");
            let macchina = g.get("macchina").and_then(Value::as_str).unwrap_or("");
            let applicati = g.get("applicati").and_then(Value::as_i64).unwrap_or(0);
            let rifiutati = g.get("rifiutati").and_then(Value::as_i64).unwrap_or(0);
            let mut riga =
                format!("  {giro} ({macchina}): {applicati} applicati, {rifiutati} rifiutati");
            if let Some(ordini) = g.get("ordini").and_then(Value::as_array) {
                for o in ordini {
                    if let Some(m) = o.get("motivo").and_then(Value::as_str)
                        && !m.is_empty()
                    {
                        riga.push_str(&format!(
                            "\n     {}: {m}",
                            o.get("ordine").and_then(Value::as_str).unwrap_or("")
                        ));
                    }
                }
            }
            fuori.push(riga);
        }
    }
    if let Some(errori) = vivo.get("errori").and_then(Value::as_array) {
        for e in errori {
            fuori.push(String::new());
            fuori.push(format!("! {}", e.as_str().unwrap_or("")));
        }
    }
    fuori
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utili_cornice_modello_e_passo() {
        let schermo = "┃ Squadra-Piano-390 auto · DeepSeek V4.1 Flash Free OpenCode Zen (rotator) · max\n\
                       • Read src/main.rs\n\
                       21 thoughts, 22 reads, 25 tools\n\
                       74.2K (37%) · 1% used\n\
                       Time limit 25 minutes\n";
        assert!(
            righe_utili(schermo, 5)
                .iter()
                .any(|r| r.contains("Read src/main.rs"))
        );
        let mr = modello_da_riga(schermo);
        assert_eq!(mr.agente.as_deref(), Some("Squadra-Piano-390"));
        assert_eq!(mr.modello.as_deref(), Some("DeepSeek V4.1 Flash Free"));
        assert_eq!(contesto_da_schermo(schermo), Some(37));
        assert_eq!(minuti_massimi_da_schermo(schermo), Some(25));
        let c = contatori_da_schermo(schermo).unwrap();
        assert_eq!((c.pensieri, c.letture, c.strumenti), (21, 22, 25));
    }

    #[test]
    fn registro_giro_ricostruisce_ordini_e_passo() {
        let log = "revisore: auto: «openrouter/a» è il migliore [x]\n\
                   revisore: auto: dati ancora pochi per «sistemi», uso «openrouter/a» (qualità 8.00, 12 s).\n\
                   revisore: openrouter/a: src/a.ts, src/b.ts [sistemi]\n\
                   avvio revisore\n\
                   cancello revisore: clippy rosso, rimando gli errori all’agente\n\
                   fine revisore: APPLICATO\n";
        let reg = leggi_registro_giro(log);
        let r = reg.get("revisore").unwrap();
        assert_eq!(r["avviato"], json!(true));
        assert!(r["perche"].as_str().unwrap().contains("openrouter/a"));
        assert_eq!(r["file"], json!(["src/a.ts", "src/b.ts"]));
        // "APPLICATO" is not the exact status word, so fine stays null
        assert!(r["fine"].is_null());
        let log2 = "revisore: auto: uso «openrouter/a» per «sistemi»\n\
                    avvio revisore\n\
                    cancello revisore: clippy rosso, rimando gli errori all’agente\n\
                    fine revisore: applicato, 3 min\n";
        let reg2 = leggi_registro_giro(log2);
        let r2 = reg2.get("revisore").unwrap();
        assert_eq!(r2["fine"]["applicato"], json!(true));
        assert_eq!(r2["fine"]["minuti"], json!(3));
        let p = passo_di(Some(r2), "", true);
        assert_eq!(p["codice"], json!("applicato"));
        let log3 = "revisore: auto: uso «openrouter/a» per «sistemi»\n\
                    avvio revisore\n\
                    cancello revisore: clippy rosso, rimando gli errori all’agente\n\
                    fine revisore: NON applicato, 4 min\n";
        let reg3 = leggi_registro_giro(log3);
        let p3 = passo_di(reg3.get("revisore"), "", true);
        assert_eq!(p3["codice"], json!("rifiutato"));
        assert!(p3["testo"].as_str().unwrap().contains("clippy"));
    }

    #[test]
    fn the_english_lines_of_the_launcher_are_read_too() {
        let sent_back = leggi_registro_giro(
            "prices: auto: «nim/a» is the best for «file» (score 8.00 over 3 jobs).\n\
             start prices\n\
             gate prices: tests red, sending the errors back to the worker\n",
        );
        assert_eq!(sent_back["prices"]["avviato"], json!(true));
        assert_eq!(sent_back["prices"]["cancello"]["passo"], json!("tests"));
        assert_eq!(sent_back["prices"]["cancello"]["rimandato"], json!(true));
        let ended = leggi_registro_giro(
            "gate prices: tests red\ndone prices: NOT applied, 4 min\ndone stock: applied, 1 min\n",
        );
        assert_eq!(ended["prices"]["cancello"]["rimandato"], json!(false));
        assert_eq!(ended["prices"]["fine"]["applicato"], json!(false));
        assert_eq!(
            ended["stock"]["fine"],
            json!({"applicato": true, "minuti": 1, "motivo": null})
        );
    }

    #[test]
    fn finiti_da_storico_e_righe_vivo() {
        let adesso = crate::provider::parse_iso_ms("2026-12-19T10:00:00Z").unwrap();
        let storico = vec![json!({
            "data": "2026-12-19T09:00:00Z",
            "giro": "g1",
            "cartella": "g1-1",
            "lavoro": "uno",
            "applicato": false,
            "esito": "scaduto",
            "minuti": 20
        })];
        let finiti = finiti_da_storico(&storico, adesso, 48);
        assert_eq!(finiti.len(), 1);
        assert_eq!(finiti[0]["rifiutati"], json!(1));
        assert_eq!(
            finiti[0]["ordini"][0]["motivo"],
            json!("il tempo è finito prima della consegna")
        );
        let vivo = json!({
            "disponibile": false,
            "errore": "hc non risponde"
        });
        assert_eq!(
            righe_vivo(&vivo),
            vec!["hc non risponde", "Riprovo tra poco."]
        );
    }
}
