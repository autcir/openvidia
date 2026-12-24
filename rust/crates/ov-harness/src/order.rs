//! Native port of the TeamSwarm order format:
//! `.teamswarm/config.json` + `docs/squadra/giro-N/<role>.md`.
//!
//! Front matter carries `modello`, `tipo`, `file`, `leggi`, `base`, `voce` and
//! `skills`; the body carries the numbered steps and the CHECK list. Orders
//! that leave a worker a choice are refused before they reach any agent.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const FRASE_CANCELLO: &str = "the checks of this project";

pub const REGOLE_DI_INGAGGIO: &[&str] = &[
    "You are a WORKER. You do not think, plan, design or decide. The commander has already decided everything.",
    "Execute the numbered STEPS of the ORDER in the order given, literally. Nothing more, nothing less.",
    "A name does not exist unless it is written in this order, in FILES or in CONTEXT. Never guess a function, type, import path, field, constant or file name.",
    "If a step needs a name or a fact that is not given: write `NEEDS-COMMANDER: <what>` in the report and skip that step. Never invent it.",
    "Copy the code blocks of the order exactly. Change only what the step says to change.",
    "Create or edit ONLY the files listed in FILES. Everything else is discarded. Never delete a file. Never add a dependency. Never weaken an existing test.",
    "No refactoring, renaming, reformatting, extra features or \"improvements\". Do not explain your reasoning inside the code.",
    "The FILES and CONTEXT below are already loaded in this message: do not open them again, do not search the repository.",
    "You have no terminal. Never run or claim to run tests, typecheck or build, and never say that something compiles, passes or works. After you, a gate runs the checks of this project and sends you the real errors.",
    "New player-facing texts are in Italian only. Never touch src/i18n. Only real game data on screen. In tests there is no jest-dom (no toHaveValue, no toBeInTheDocument); call cleanup() between two renders in the same test.",
    "If a step is impossible or contradicts another: write `BLOCKED: step N, <one sentence>` and go on with the next step. Do not improvise.",
    "When the last step is done, print the REPORT including its LEARNED section and stop. Do not re-read or re-edit finished files.",
];

pub const FORMATO_RESOCONTO: &str = "REPORT FORMAT (exact, nothing else): one line per step: `STEP n: DONE` or `STEP n: BLOCKED <reason>` or `STEP n: NEEDS-COMMANDER <what>`. Then at the bottom print a LEARNED section: `LEARNED:` followed by one line per thing learned, in the form `- <what you learned> | prova: <file, check or error that proves it>` (write `- none` if you learned nothing). No other prose, no summary.";

pub const PROMPT_ORDINE: &str = "ORDER: open .opencode/mandato.md, read it fully, then execute its STEPS in order. Do nothing else. Do not ask questions. Print the REPORT and stop.";

pub const TIPI: &[&str] = &["file", "agente", "revisione", "testo", "3d", "scena"];

const MAI: &[&str] = &[
    ".git/",
    ".opencode/",
    ".env",
    "package.json",
    "bun.lock",
    "deploy/",
];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Order {
    pub role: String,
    pub model: String,
    pub kind: String,
    pub files: Vec<String>,
    pub reads: Vec<String>,
    pub base: Option<String>,
    #[serde(default)]
    pub voce: Option<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub persona: Option<String>,
    pub goal: String,
    pub steps: Vec<String>,
    pub checks: Vec<String>,
    pub source_path: String,
    #[serde(default)]
    pub body: String,
}

/// TeamSwarm role names are short slugs: lowercase letters, digits and hyphens.
pub fn valid_role_name(role: &str) -> bool {
    !role.is_empty()
        && role.len() <= 20
        && role
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !role.starts_with('-')
        && !role.ends_with('-')
}

/// Free models accepted by TeamSwarm; `auto` is resolved before launch.
pub fn is_free_model(model: &str) -> bool {
    if model == "auto" || model == "openvidia" {
        return model == "auto";
    }
    let m = model;
    m.starts_with("openvidia/")
        || m.starts_with("tokenlab/")
        || (m.starts_with("opencode/") && (m.ends_with("-free") || m == "opencode/big-pickle"))
        || (m.starts_with("openrouter/") && m.ends_with(":free"))
        || (m.starts_with("openrouter-free/") && m.ends_with(":free"))
        || (m.starts_with("orcarouter/") && m.contains("free"))
        || (m.starts_with("tokenrouter/") && m.contains("free"))
        || ((m.starts_with("experiential/") || m.starts_with("experiential2/"))
            && m.ends_with(":free"))
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')))
    {
        value[1..value.len() - 1].to_string()
    } else {
        value.to_string()
    }
}

fn inline_list(value: &str) -> Option<Vec<String>> {
    let value = value.trim();
    if !(value.starts_with('[') && value.ends_with(']')) {
        return None;
    }
    let inner = &value[1..value.len() - 1];
    Some(
        inner
            .split(',')
            .map(unquote)
            .filter(|item| !item.is_empty())
            .collect(),
    )
}

fn comma_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(unquote)
        .filter(|item| !item.is_empty())
        .collect()
}

type OrderFront = (
    String,
    String,
    Vec<String>,
    Vec<String>,
    Option<String>,
    Option<String>,
    Vec<String>,
);

fn parse_front_matter(lines: &[&str]) -> Result<OrderFront, String> {
    let mut model: Option<String> = None;
    let mut kind = String::new();
    let mut files = Vec::new();
    let mut reads = Vec::new();
    let mut base = None;
    let mut voce = None;
    let mut skills = Vec::new();
    let mut current: Option<&str> = None;
    for raw in lines {
        let line = raw.trim_end();
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if let Some(item) = line.trim_start().strip_prefix("- ")
            && line.starts_with("  ")
        {
            match current {
                Some("file") => files.push(unquote(item)),
                Some("leggi") => reads.push(unquote(item)),
                Some("skills") => skills.push(unquote(item)),
                _ => {}
            }
            continue;
        }
        current = None;
        let Some((key, value)) = line.split_once(':') else {
            return Err(format!("front matter line without ':' : {line}"));
        };
        let key = match key.trim() {
            "files" => "file",
            "read" => "leggi",
            key => key,
        };
        let value = value.trim();
        match key {
            "modello" | "model" => model = Some(unquote(value)),
            "tipo" | "kind" => kind = unquote(value),
            "base" => {
                let value = unquote(value);
                base = (!value.is_empty()).then_some(value);
            }
            "voce" => {
                let value = unquote(value);
                voce = (!value.is_empty()).then_some(value);
            }
            "file" | "leggi" | "skills" => {
                if value.starts_with('[') {
                    let items = inline_list(value).unwrap_or_default();
                    match key {
                        "file" => files.extend(items),
                        "leggi" => reads.extend(items),
                        _ => skills.extend(items),
                    }
                } else if !value.is_empty() && key == "leggi" {
                    reads.extend(comma_list(value));
                } else if !value.is_empty() && key == "skills" {
                    skills.extend(comma_list(value));
                } else if !value.is_empty() && key == "file" {
                    files.extend(comma_list(value));
                }
                if value.is_empty() {
                    current = Some(match key {
                        "file" => "file",
                        "leggi" => "leggi",
                        _ => "skills",
                    });
                }
            }
            _ => {}
        }
    }
    Ok((
        model.unwrap_or_default(),
        kind,
        files,
        reads,
        base,
        voce,
        skills,
    ))
}

fn push_unique(target: &mut Vec<String>, item: String) {
    if !target.contains(&item) {
        target.push(item);
    }
}

/// Parse one order file. The filename stem is the role (`provider-keys.md` ->
/// `provider-keys`) and must satisfy [`valid_role_name`].
pub fn parse_order(source_path: &str, text: &str) -> Result<Order, String> {
    let role = Path::new(source_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    if !valid_role_name(&role) {
        return Err(format!(
            "{source_path}: role must be 1 to 20 lowercase letters, digits or hyphens"
        ));
    }
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return Err(format!("{source_path}: empty order"));
    };
    if first.trim() != "---" {
        return Err(format!("{source_path}: missing front matter"));
    }
    let mut front = Vec::new();
    let mut body_started = false;
    let mut body: Vec<&str> = Vec::new();
    for line in lines {
        if !body_started && line.trim() == "---" {
            body_started = true;
            continue;
        }
        if body_started {
            body.push(line);
        } else {
            front.push(line);
        }
    }
    if !body_started {
        return Err(format!("{source_path}: front matter is not closed"));
    }
    let (model, kind, files, reads, base, voce, skills) =
        parse_front_matter(&front).map_err(|error| format!("{source_path}: {error}"))?;
    let mut goal = String::new();
    let mut steps = Vec::new();
    let mut checks = Vec::new();
    let mut in_checks = false;
    for line in &body {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("GOAL:") {
            goal = rest.trim().to_string();
            continue;
        }
        if trimmed == "CHECK:" || trimmed.starts_with("CHECK:") || trimmed.starts_with("VERIFICA") {
            in_checks = true;
            continue;
        }
        if in_checks {
            if let Some(item) = trimmed.strip_prefix("- ") {
                checks.push(item.trim().to_string());
            } else if !trimmed.is_empty() && checks.is_empty() {
                checks.push(trimmed.to_string());
            }
            continue;
        }
        if let Some((number, rest)) = trimmed.split_once('.')
            && !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
        {
            let step = rest.trim();
            if !step.is_empty() {
                steps.push(step.to_string());
            }
        }
    }
    let mut problems = Vec::new();
    if model.is_empty() {
        problems.push("«model» is missing".to_string());
    }
    if kind.is_empty() {
        problems.push("«type» is missing".to_string());
    } else if !TIPI.contains(&kind.as_str()) {
        problems.push(format!("unknown type «{kind}» ({})", TIPI.join(", ")));
    }
    if files.is_empty() {
        problems.push("no file given to the worker".to_string());
    }
    for file in &files {
        if file.starts_with('/')
            || file.contains("..")
            || file.starts_with('*')
            || MAI.iter().any(|prefix| file.starts_with(prefix))
        {
            problems.push(format!("«{file}» cannot be given to a worker"));
        }
    }
    for read in &reads {
        if read.starts_with('/')
            || read.contains("..")
            || read.contains('*')
            || read.contains(".env")
        {
            problems.push(format!("«{read}» cannot be read"));
        }
    }
    if model != "auto" && !is_free_model(&model) {
        problems.push(format!("{model} is not a free model"));
    }
    if let Some(v) = &voce
        && (v.len() < 2
            || !v.as_bytes()[0].is_ascii_uppercase()
            || !v[1..].bytes().all(|b| b.is_ascii_digit()))
    {
        problems.push(format!("«{v}» is not a roadmap item"));
    }
    if body.iter().all(|line| line.trim().is_empty()) {
        problems.push("the order is empty".to_string());
    }
    if goal.is_empty() {
        problems.push("GOAL must not be empty".to_string());
    }
    if steps.is_empty() {
        problems.push("the order needs numbered steps".to_string());
    }
    if checks.is_empty() {
        problems.push("CHECK needs at least one bullet".to_string());
    }
    if !problems.is_empty() {
        return Err(format!("{source_path}: {}", problems.join("; ")));
    }
    Ok(Order {
        role,
        model,
        kind,
        files,
        reads,
        base,
        voce,
        skills,
        persona: None,
        goal,
        steps,
        checks,
        source_path: source_path.to_string(),
        body: body.join("\n").trim().to_string(),
    })
}

/// Mask code blocks, inline code and quoted text so words inside them are data.
fn solo_ordini(body: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in body.lines() {
        if line.trim().starts_with("```") {
            in_fence = !in_fence;
            out.push(' ');
            continue;
        }
        if in_fence {
            out.push(' ');
            continue;
        }
        let mut rest = line.to_string();
        while let Some(start) = rest.find('`') {
            if let Some(end) = rest[start + 1..].find('`') {
                let cut = start + 1 + end + 1;
                rest.replace_range(start..cut, " ");
            } else {
                break;
            }
        }
        for (open, close) in [('«', '»'), ('"', '"')] {
            while let Some(start) = rest.find(open) {
                let Some(end) = rest[start..]
                    .find(close)
                    .map(|v| start + v + close.len_utf8())
                else {
                    break;
                };
                if end > start + 1 {
                    rest.replace_range(start..end, " ");
                } else {
                    break;
                }
            }
        }
        out.push_str(&rest);
        out.push('\n');
    }
    out
}

pub fn line_is_step(line: &str) -> bool {
    let text = line.trim().trim_start_matches('#').trim();
    if let Some((number, rest)) = text.split_once(['.', ')'])
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && rest.starts_with(char::is_whitespace)
        && !rest.trim().is_empty()
    {
        return true;
    }
    if let Some((number, rest)) = text.split_once(' ')
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && rest.trim_start().starts_with(['-', '–'])
        && !rest.trim().trim_start_matches(['-', '–']).trim().is_empty()
    {
        return true;
    }
    let lower = text.to_lowercase();
    for prefix in ["step ", "passo "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return true;
            }
        }
    }
    false
}

fn has_check_heading(body: &str) -> bool {
    for line in body.lines() {
        let trimmed = line.trim().trim_start_matches('#').trim();
        if trimmed.starts_with("CHECK") || trimmed.starts_with("VERIFICA") {
            return true;
        }
    }
    false
}

const DISCREZIONE_WORDS: &[&str] = &[
    "valuta",
    "decidi",
    "scegli",
    "considera",
    "pensa",
    "eventualmente",
    "preferibilmente",
    "decide",
    "consider",
    "optionally",
];

fn contains_word(text: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(index) = text[start..].find(word) {
        let absolute = start + index;
        let before_ok = absolute == 0
            || !text[..absolute]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        let after = absolute + word.len();
        let after_ok = after >= text.len()
            || !text[after..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
        if before_ok && after_ok {
            return true;
        }
        start = absolute + word.len();
    }
    false
}

/// Defects of an order written for a free model worker. Empty = good.
pub fn validate_worker_order(body: &str) -> Vec<String> {
    let mut problems = Vec::new();
    if !body.lines().any(line_is_step) {
        problems.push("numbered steps are missing («1. …», «2. …»)".to_string());
    }
    if !has_check_heading(body) {
        problems
            .push("the «CHECK» line is missing: how to tell that the work is right".to_string());
    }
    let masked = solo_ordini(body);
    let lower = masked.to_lowercase();
    for word in DISCREZIONE_WORDS {
        if contains_word(&lower, word) {
            problems.push(format!("leaves a choice to the worker: «{}»", word));
            break;
        }
    }
    let phrases = [
        "se vuoi",
        "se preferisci",
        "se ritieni",
        "se pensi",
        "se serve",
        "a tua discrezione",
        "come preferisci",
        "puoi anche",
        "feel free",
        "if you think",
        "if you want",
        "if you prefer",
        "if you like",
        "your judgment",
        "your judgement",
        "your choice",
    ];
    for phrase in phrases {
        if lower.contains(phrase) {
            problems.push(format!("leaves a choice to the worker: «{phrase}»"));
            break;
        }
    }
    problems
}

fn leggi_sicuro(copia: &Path, percorso: &str) -> Option<String> {
    let full = copia.join(percorso);
    if !full.exists() {
        return None;
    }
    std::fs::read_to_string(full).ok()
}

fn blocco(percorso: &str, testo: &str, massimo: usize) -> String {
    let righe: Vec<&str> = testo.lines().collect();
    let estensione = percorso.rsplit('.').next().unwrap_or("");
    let visibili = righe
        .iter()
        .take(massimo)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let nota = if righe.len() > massimo {
        format!(
            "\n(TRUNCATED: {} lines in total, {massimo} shown. Change this file only with exact, small edits.)",
            righe.len()
        )
    } else {
        String::new()
    };
    format!(
        "### {percorso} ({} lines)\n```{estensione}\n{visibili}\n```{nota}",
        righe.len()
    )
}

/// Files already loaded in the worker order (own files and read-only context).
pub fn contesto_del_lavoro(copia: &Path, file: &[String], leggi: &[String]) -> String {
    const PER_FILE: usize = 600;
    const PER_RIF: usize = 300;
    let mut budget: usize = 2000;
    let mut propri = Vec::new();
    let mut elenco = Vec::new();
    for f in file.iter().filter(|f| !f.contains('*')) {
        match leggi_sicuro(copia, f) {
            None => elenco.push(format!("- {f}  (NEW: does not exist yet, create it)")),
            Some(testo) => {
                let lines = testo.lines().count();
                elenco.push(format!(
                    "- {f}  (EXISTS, {lines} lines: current content below)"
                ));
                let massimo = PER_FILE.min(budget);
                if massimo > 0 {
                    propri.push(blocco(f, &testo, massimo));
                    budget = budget.saturating_sub(lines.min(massimo));
                }
            }
        }
    }
    for f in file.iter().filter(|f| f.contains('*')) {
        elenco.push(format!("- {f}  (pattern: any file that matches)"));
    }
    let mut letti = Vec::new();
    for f in leggi {
        match leggi_sicuro(copia, f) {
            None => letti.push(format!(
                "### {f}\n(does not exist: do not use anything from it)"
            )),
            Some(testo) => {
                let massimo = PER_RIF.min(budget);
                if massimo == 0 {
                    letti.push(format!(
                        "### {f}\n(not loaded: budget finished, do not use anything from it)"
                    ));
                    continue;
                }
                letti.push(blocco(f, &testo, massimo));
                budget = budget.saturating_sub(testo.lines().count().min(massimo));
            }
        }
    }
    let mut parts = vec![
        "## FILES (the only ones you may create or edit)".to_string(),
        elenco.join("\n"),
    ];
    if !propri.is_empty() {
        parts.push(format!(
            "\n## CURRENT CONTENT OF YOUR FILES\n\n{}",
            propri.join("\n\n")
        ));
    }
    if !letti.is_empty() {
        parts.push(format!(
            "\n## CONTEXT (read-only, already loaded, do not open again)\n\n{}",
            letti.join("\n\n")
        ));
    }
    parts.join("\n")
}

pub struct OrderError<'a> {
    pub passo: &'a str,
    pub tentativo: usize,
    pub testo: &'a str,
}

/// The full worker prompt: rules, project rules, files, context, steps and report format.
pub fn build_order(
    copia: &Path,
    order: &Order,
    regole_progetto: &str,
    errore: Option<OrderError<'_>>,
) -> String {
    let mut parts = vec![
        "# ORDER OF THE DAY\n".to_string(),
        "## RULES OF ENGAGEMENT".to_string(),
        REGOLE_DI_INGAGGIO
            .iter()
            .enumerate()
            .map(|(index, rule)| format!("{}. {}", index + 1, rule))
            .collect::<Vec<_>>()
            .join("\n"),
        String::new(),
    ];
    if !regole_progetto.trim().is_empty() {
        parts.push("## PROJECT RULES (binding)\n".to_string());
        parts.push(
            regole_progetto
                .lines()
                .take(120)
                .collect::<Vec<_>>()
                .join("\n"),
        );
        parts.push(String::new());
    }
    if let Some(persona) = order.persona.as_ref().filter(|p| !p.trim().is_empty()) {
        parts.push(format!(
            "## YOUR ROLE: {}\n",
            order.base.clone().unwrap_or_else(|| order.role.clone())
        ));
        parts.push(persona.trim().to_string());
        parts.push(String::new());
    }
    parts.push(contesto_del_lavoro(copia, &order.files, &order.reads));
    parts.push(String::new());
    if let Some(error) = errore {
        parts.push(format!(
            "## ERRORS FOUND BY THE GATE (check \"{}\", attempt {})\n",
            error.passo, error.tentativo
        ));
        parts.push("Your files are already in the folder, with the content shown above. Fix ONLY these errors. Change nothing else. For each error: open the exact line, apply the smallest edit that removes it.\n".to_string());
        parts.push(format!("```\n{}\n```\n", error.testo));
        parts.push("ORDER FOR THIS ATTEMPT: 1. Fix the errors above, one by one. 2. Print the REPORT and stop. The original order below is only for reference.\n".to_string());
    }
    parts.push("## ORDER (from the commander)\n".to_string());
    parts.push(order.body.clone());
    parts.push(format!("\n## {FORMATO_RESOCONTO}"));
    parts.join("\n")
}

/// OpenCode agent profile: permissions only on the assigned files, worker prompt.
pub fn profile(order: &Order, descrizione: &str, skills: &[String]) -> String {
    let mut rules = Vec::new();
    let mut rule = |action: &str, resource: &str, effect: &str| {
        rules.push(format!(
            "  - action: \"{}\"\n    resource: \"{}\"\n    effect: {effect}",
            action.replace('"', "\\\""),
            resource.replace('"', "\\\"")
        ));
    };
    rule("*", "*", "deny");
    rule("read", "*", "allow");
    rule("read", "*.env*", "deny");
    rule("glob", "*", "allow");
    rule("grep", "*", "allow");
    for file in &order.files {
        rule("edit", &file.replace("**", "*"), "allow");
    }
    let home = crate::paths::home_dir();
    let sue: Vec<&String> = skills
        .iter()
        .filter(|s| {
            !s.is_empty()
                && s.chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && s.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
        .collect();
    for skill in &sue {
        rule("skill", skill, "allow");
        rule(
            "external_directory",
            &format!("{}/.agents/skills/{skill}/*", home.display()),
            "allow",
        );
    }
    if !sue.is_empty() {
        for dir in ["knowledge", "laya-engineering"] {
            rule(
                "external_directory",
                &format!("{}/.agents/{dir}/*", home.display()),
                "allow",
            );
        }
    }
    let mut out = vec![
        "---".to_string(),
        format!("description: Squadra, ruolo {}", order.role),
        "mode: primary".to_string(),
        format!("model: {}", order.model),
        "permissions:".to_string(),
        rules.join("\n"),
        "---".to_string(),
        format!(
            "You are a WORKER of a squad on {descrizione}. Work only in the current folder."
        ),
        format!(
            "You may create or edit only these files: {}. Everything else is discarded.",
            order.files.join(", ")
        ),
        "The ORDER below is complete and already contains the rules, your files and the context. Execute it literally. You do not decide anything.".to_string(),
    ];
    if !sue.is_empty() {
        out.push(format!(
            "Skills you can load with the skill tool: {}. Before writing, load only the ones this order needs, at most two. The order wins over a skill. You cannot run commands: skip any step of a skill that needs a terminal.",
            sue.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
        ));
    }
    out.push("\n## Mandato\n".to_string());
    out.push(order.body.clone());
    out.join("\n")
}

pub fn prompt_with_time(minutes: u64) -> String {
    format!(
        "{PROMPT_ORDINE} Time limit: {minutes} minutes, hard stop. If you cannot finish every step in time, stop and mark each unfinished step `STEP n: BLOCKED out of time` in the REPORT."
    )
}

/// TeamSwarm gate steps whose `quando` matches one of the touched files.
pub fn matching_gate_steps<'a>(
    config: &'a crate::config::SwarmConfig,
    files: &[String],
) -> Vec<&'a crate::config::GateStep> {
    config
        .cancello
        .iter()
        .filter(|step| files.iter().any(|file| quando_matches(&step.quando, file)))
        .collect()
}

/// Small matcher for the regex forms used by TeamSwarm `quando` fields:
/// `\.rs$`, `^crates/.*\.rs$`, `\.(ts|tsx)$`, plain substrings, and `.*`.
pub fn quando_matches(pattern: &str, path: &str) -> bool {
    let anchored_start = pattern.starts_with('^');
    let anchored_end = pattern.ends_with('$');
    let core = pattern
        .trim_start_matches('^')
        .trim_end_matches('$')
        .replace("\\.", ".")
        .replace(".*", "*");
    if core.is_empty() {
        return true;
    }
    if let Some(open) = core.find('(')
        && let Some(close) = core[open..].find(')')
        && core[open..].contains('|')
    {
        let prefix = &core[..open];
        let alternatives = &core[open + 1..open + close];
        let suffix = &core[open + close + 1..];
        return alternatives.split('|').any(|alt| {
            let mut candidate = format!("{prefix}{alt}{suffix}");
            if !anchored_start {
                candidate = format!("*{candidate}");
            }
            if !anchored_end {
                candidate = format!("{candidate}*");
            }
            glob_match(&candidate, path)
        });
    }
    let mut candidate = core;
    if !anchored_start {
        candidate = format!("*{candidate}");
    }
    if !anchored_end {
        candidate = format!("{candidate}*");
    }
    glob_match(&candidate, path)
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Expand `{files}`, `{copia}` and `{repo}` in one gate command.
pub fn expand_gate_command(
    command: &[String],
    files: &[String],
    copy: &str,
    repo: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for part in command {
        if part == "{files}" {
            out.extend(files.iter().cloned());
        } else {
            out.push(part.replace("{copia}", copy).replace("{repo}", repo));
        }
    }
    out
}

pub fn push_unique_file(files: &mut Vec<String>, file: String) {
    push_unique(files, file);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{GateStep, SwarmConfig};

    const ORDER: &str = "---\nmodello: auto\ntipo: file\nfile:\n  - src/a.rs\n  - src/a.test.rs\nleggi:\n  - src/b.rs\n---\nGOAL: add a test.\n\n1. Create `src/a.rs`.\n2. Add a test.\n\nCHECK:\n- only those files changed\n- no unwrap\n";

    #[test]
    fn parses_front_matter_goal_steps_and_checks() {
        let order = parse_order("docs/squadra/giro-1/my-role.md", ORDER).unwrap();
        assert_eq!(order.role, "my-role");
        assert_eq!(order.model, "auto");
        assert_eq!(order.kind, "file");
        assert_eq!(order.files, vec!["src/a.rs", "src/a.test.rs"]);
        assert_eq!(order.reads, vec!["src/b.rs"]);
        assert_eq!(order.goal, "add a test.");
        assert_eq!(order.steps.len(), 2);
        assert_eq!(order.checks.len(), 2);
    }

    /// The guide is what a newcomer copies: its order and its configuration must keep parsing.
    #[test]
    fn the_example_in_the_guide_is_a_valid_order() {
        let guide = include_str!("../../../../docs/rust/ORDERS.md");
        let block = |language: &str| {
            let start = guide.find(&format!("```{language}\n")).unwrap() + language.len() + 4;
            &guide[start..start + guide[start..].find("\n```").unwrap() + 1]
        };
        let config: SwarmConfig = serde_json::from_str(block("json")).unwrap();
        assert_eq!(config.giri, "rounds");
        assert_eq!(config.cancello.len(), 1);
        assert_eq!(
            config.cancello[0].comando,
            vec!["python3", "test_prices.py"]
        );
        assert_eq!(config.cancello[0].quando, "^prices\\.py$");
        assert_eq!(config.cancello[0].secondi, Some(20));
        let order = parse_order("rounds/giro-1/prices.md", block("markdown")).unwrap();
        assert_eq!(order.model, "auto");
        assert_eq!(order.kind, "file");
        assert_eq!(order.files, vec!["prices.py"]);
        assert_eq!(order.reads, vec!["test_prices.py"]);
        assert_eq!(order.steps.len(), 2);
        assert_eq!(order.checks.len(), 1);
    }

    #[test]
    fn role_names_follow_teamswarm_rules() {
        assert!(valid_role_name("provider-keys"));
        assert!(valid_role_name("r1"));
        assert!(!valid_role_name("Provider_Keys"));
        assert!(!valid_role_name("-bad"));
        assert!(!valid_role_name(&"a".repeat(21)));
        assert!(parse_order("docs/squadra/giro-1/MyRole.md", ORDER).is_err());
    }

    #[test]
    fn vague_or_incomplete_orders_are_refused() {
        let no_goal = ORDER.replace("GOAL: add a test.", "");
        assert!(parse_order("r.md", &no_goal).is_err());
        let no_steps = ORDER.replace("1. Create `src/a.rs`.\n2. Add a test.\n", "");
        assert!(parse_order("r.md", &no_steps).is_err());
        let no_checks = ORDER.replace("- only those files changed\n- no unwrap\n", "");
        assert!(parse_order("r.md", &no_checks).is_err());
        let no_files = ORDER.replace("file:\n  - src/a.rs\n  - src/a.test.rs\n", "file: []\n");
        assert!(parse_order("r.md", &no_files).is_err());
    }

    #[test]
    fn free_models_and_worker_order_checks() {
        assert!(is_free_model("auto"));
        assert!(is_free_model("opencode/deepseek-v4.1-flash-free"));
        assert!(!is_free_model("openai/gpt-5"));
        assert!(validate_worker_order(ORDER).is_empty());
        let vague = format!("{ORDER}\nIf you want, also rename the file.");
        assert!(!validate_worker_order(&vague).is_empty());
        let code = format!("{ORDER}\n1. Use `scegli` in the code.\n");
        assert!(
            !validate_worker_order(&code)
                .iter()
                .any(|p| p.contains("scegli"))
        );
    }

    #[test]
    fn worker_prompt_contains_rules_files_and_errors() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/a.rs"), "fn a() {}\n").unwrap();
        let order = parse_order("r.md", ORDER).unwrap();
        let text = build_order(
            dir.path(),
            &order,
            "project rules here",
            Some(OrderError {
                passo: "rustfmt",
                tentativo: 1,
                testo: "error line",
            }),
        );
        assert!(text.contains("RULES OF ENGAGEMENT"));
        assert!(text.contains("CURRENT CONTENT OF YOUR FILES"));
        assert!(text.contains("ERRORS FOUND BY THE GATE"));
        assert!(text.contains("error line"));
        assert!(profile(&order, "demo", &[]).contains("permissions:"));
    }

    #[test]
    fn gate_expansion_and_common_quando_forms() {
        assert!(quando_matches("\\.rs$", "src/a.rs"));
        assert!(!quando_matches("\\.rs$", "src/a.ts"));
        assert!(quando_matches("^crates/.*\\.rs$", "crates/a/b.rs"));
        assert!(quando_matches("\\.(ts|tsx)$", "ui/a.tsx"));
        assert!(!quando_matches("\\.(ts|tsx)$", "ui/a.rs"));
        let config = SwarmConfig {
            cancello: vec![GateStep {
                nome: "rustfmt".into(),
                quando: "\\.rs$".into(),
                comando: vec!["rustfmt".into(), "--check".into(), "{files}".into()],
                secondi: Some(60),
                fuori: false,
            }],
            ..SwarmConfig::default()
        };
        let steps = matching_gate_steps(&config, &["src/a.rs".to_string()]);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].nome, "rustfmt");
        let expanded = expand_gate_command(
            &steps[0].comando,
            &["src/a.rs".to_string()],
            "/copy",
            "/repo",
        );
        assert_eq!(expanded, vec!["rustfmt", "--check", "src/a.rs"]);
    }
}
