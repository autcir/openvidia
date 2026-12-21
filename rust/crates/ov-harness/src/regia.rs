//! Regia panel (`regia.mjs`): rounds, workers, models, roles, bench, graph
//! and checks. Read-only; tests drive the pure drawing functions.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const SEZIONI: [&str; 9] = [
    "Adesso",
    "Agenti",
    "Giri",
    "Operai",
    "Modelli",
    "Ruoli",
    "Banco",
    "Grafo",
    "Controlli",
];

fn mtime_ms(percorso: &Path) -> i64 {
    std::fs::metadata(percorso)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn radice_di(cartella: &Path) -> Option<String> {
    crate::paths::run_git(cartella, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn pid_del_giro(percorso: &Path) -> Option<i64> {
    let testo = std::fs::read_to_string(percorso).ok()?;
    let pid: i64 = testo.trim().parse().ok()?;
    if pid <= 0 {
        return None;
    }
    if Path::new(&format!("/proc/{pid}")).exists() {
        Some(pid)
    } else {
        None
    }
}

fn esegui_con_timeout(cmd: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut child = std::process::Command::new(cmd)
        .args(args)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let output = child.wait_with_output().ok()?;
                return Some(String::from_utf8_lossy(&output.stdout).into_owned());
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return None,
        }
    }
}

/// Herdr tabs of round workers (`sq-*`), or `None` when herdr does not answer.
pub fn operai() -> Option<Vec<Value>> {
    let bin = std::env::var("HERDR_BIN_PATH").unwrap_or_else(|_| "herdr".to_string());
    let testo = esegui_con_timeout(&bin, &["tab", "list"], Duration::from_millis(5000))?;
    let v: Value = serde_json::from_str(&testo).ok()?;
    let tabs = v.pointer("/result/tabs")?.as_array()?;
    Some(
        tabs.iter()
            .filter(|t| {
                t.get("label")
                    .and_then(Value::as_str)
                    .map(|l| l.starts_with("sq-"))
                    .unwrap_or(false)
            })
            .map(|t| {
                json!({
                    "nome": t.get("label").cloned().unwrap_or(Value::Null),
                    "stato": t.get("agent_status").cloned().unwrap_or(Value::Null),
                })
            })
            .collect(),
    )
}

/// Round folders under `repo/<config.giri>/<name>` with order count and report.
pub fn giri(repo: &Path) -> Vec<Value> {
    let config = crate::nomi::leggi_config(repo);
    let giri_rel = config
        .get("giri")
        .and_then(Value::as_str)
        .unwrap_or("docs/squadra");
    let base = repo.join(giri_rel);
    let Ok(entries) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in entries.filter_map(Result::ok) {
        if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let nome = e.file_name().to_string_lossy().to_string();
        let dir = base.join(&nome);
        let rapporto = dir.join("RAPPORTO.md");
        let finito = rapporto.exists();
        let ordini = std::fs::read_dir(&dir)
            .ok()
            .map(|it| {
                it.filter_map(Result::ok)
                    .filter(|f| {
                        let n = f.file_name().to_string_lossy().to_string();
                        n.ends_with(".md") && n != "RAPPORTO.md"
                    })
                    .count()
            })
            .unwrap_or(0);
        let quando = mtime_ms(if finito { &rapporto } else { &dir });
        out.push(json!({
            "nome": nome,
            "ordini": ordini,
            "finito": finito,
            "rapporto": if finito { json!(rapporto.to_string_lossy()) } else { Value::Null },
            "quando": quando,
        }));
    }
    out.sort_by(|a, b| {
        let qa = a.get("quando").and_then(Value::as_i64).unwrap_or(0);
        let qb = b.get("quando").and_then(Value::as_i64).unwrap_or(0);
        qb.cmp(&qa)
    });
    out
}

/// Models with public vote, probe/availability state and bench entry.
pub fn modelli(adesso_ms: i64) -> Vec<Value> {
    let cache = crate::paths::cache_dir();
    let sonda = crate::sonda::leggi_sonda(&cache.join("sonda.json"));
    let banco = crate::bench::leggi_banco(&crate::bench::percorso_banco());
    let stato = crate::provider::leggi_stato(&crate::provider::percorso_stato(), adesso_ms);
    let pubblici = {
        let p = crate::pubblici::percorso_pubblici();
        crate::pubblici::leggi_pubblici(&p)
    };
    let mut nomi: BTreeSet<String> = BTreeSet::new();
    if let Some(m) = sonda.get("modelli").and_then(Value::as_object) {
        nomi.extend(m.keys().cloned());
    }
    if let Some(m) = banco.get("modelli").and_then(Value::as_object) {
        nomi.extend(m.keys().cloned());
    }
    let mut out: Vec<Value> = nomi
        .into_iter()
        .map(|nome| {
            let attesa = crate::provider::disponibilita(Some(&stato), &nome, adesso_ms);
            let prova = crate::sonda::stato_sonda(&sonda, &nome, adesso_ms);
            let voto = crate::pubblici::voto_pubblico(&nome, pubblici.as_ref(), "file", adesso_ms);
            let stato_txt = if !attesa.libero {
                let ora = attesa
                    .riparti_alle
                    .map(crate::provider::ora_utc)
                    .unwrap_or_else(|| "--:--".into());
                format!("fermo fino alle {ora} UTC")
            } else {
                match prova {
                    "buono" => "risponde",
                    "rotto" => "non risponde",
                    "occupato" => "occupato",
                    _ => "da provare",
                }
                .to_string()
            };
            let banco_voce = banco
                .get("modelli")
                .and_then(|m| m.get(&nome))
                .cloned()
                .unwrap_or(Value::Null);
            json!({
                "nome": nome,
                "voto": voto,
                "stato": stato_txt,
                "banco": banco_voce,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        let va = a.get("voto").and_then(Value::as_f64).unwrap_or(-1.0);
        let vb = b.get("voto").and_then(Value::as_f64).unwrap_or(-1.0);
        let ord = vb.partial_cmp(&va).unwrap_or(std::cmp::Ordering::Equal);
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
        let na = a.get("nome").and_then(Value::as_str).unwrap_or("");
        let nb = b.get("nome").and_then(Value::as_str).unwrap_or("");
        na.cmp(nb)
    });
    out
}

/// Everything the panel (and the MCP server) shows. `repo` may be absent.
pub fn raccogli(repo: Option<&Path>, con_grafo: bool, adesso_ms: i64) -> Value {
    let pid = std::env::var_os("SQUADRA_BLOCCO")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| crate::paths::cache_dir().join("giro.pid"));
    let operai_v = operai().map(Value::Array).unwrap_or(Value::Null);
    let (giri_v, ruoli_v, grafo_v) = match repo {
        Some(r) => {
            let giri_list = giri(r);
            let progetto = crate::progetto::leggi_progetto(r, &crate::paths::home_dir());
            let ruoli: Vec<Value> = progetto
                .ruoli
                .values()
                .map(|x| json!({"nome": x.nome, "modello": x.modello, "tipo": x.tipo}))
                .collect();
            let grafo = if con_grafo {
                let g = crate::grafo::grafo_di_progetto(r);
                crate::grafo::piu_usati(&g, 15)
                    .into_iter()
                    .map(|(f, n)| json!([f, n]))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            (giri_list, ruoli, grafo)
        }
        None => (Vec::new(), Vec::new(), Vec::new()),
    };
    json!({
        "repo": repo.map(|r| r.to_string_lossy().to_string()),
        "pid": pid_del_giro(&pid),
        "operai": operai_v,
        "modelli": modelli(adesso_ms),
        "giri": giri_v,
        "ruoli": ruoli_v,
        "grafo": grafo_v,
    })
}

fn voto_txt(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:.2}"),
        _ => " n/d".to_string(),
    }
}

fn pad_start(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len >= width {
        s.to_string()
    } else {
        format!("{}{s}", " ".repeat(width - len))
    }
}

fn pad_end(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len >= width {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(width - len))
    }
}

/// Text lines for one panel section.
pub fn righe_sezione(dati: &Value, sezione: &str) -> Vec<String> {
    match sezione {
        "Adesso" => {
            let vivo = dati.get("vivo");
            match vivo {
                None | Some(Value::Null) => vec!["Sto leggendo i terminali…".to_string()],
                Some(v) => {
                    if !v
                        .get("disponibile")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        vec![
                            v.get("errore")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        ]
                    } else {
                        crate::vivo::righe_vivo(v)
                    }
                }
            }
        }
        "Agenti" => {
            let mut out = vec![
                "Voto 0-10 sugli ultimi lavori: premi e penalità dal cancello, dai file toccati, dal tempo e dalla fusione."
                    .to_string(),
                String::new(),
            ];
            let agenti = dati
                .get("agenti")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            out.extend(crate::premi::formatta_classifica(&agenti));
            out
        }
        "Giri" => {
            let pid = dati.get("pid").and_then(|p| {
                if p.is_null() {
                    None
                } else if let Some(n) = p.as_i64() {
                    Some(n.to_string())
                } else {
                    p.as_str().map(str::to_string)
                }
            });
            let testa = match pid {
                Some(p) => format!("In corso un giro (PID {p})."),
                None => "Nessun giro in corso.".to_string(),
            };
            let mut out = vec![testa, String::new()];
            let giri = dati
                .get("giri")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for g in giri.iter().take(15) {
                let finito = g.get("finito").and_then(Value::as_bool).unwrap_or(false);
                out.push(format!(
                    "{} {}  ({} ordini)",
                    if finito { "finito " } else { "aperto " },
                    g.get("nome").and_then(Value::as_str).unwrap_or(""),
                    g.get("ordini").and_then(Value::as_i64).unwrap_or(0)
                ));
            }
            out
        }
        "Operai" => match dati.get("operai") {
            None | Some(Value::Null) => vec!["Herdr non risponde.".to_string()],
            Some(v) => {
                let arr = v.as_array().cloned().unwrap_or_default();
                if arr.is_empty() {
                    vec![
                        "Nessuna scheda herdr di operai: quelli in hc (anche su soliso) sono nella sezione «Adesso»."
                            .to_string(),
                    ]
                } else {
                    arr.iter()
                        .map(|o| {
                            let stato = o
                                .get("stato")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            format!(
                                "{} {}",
                                pad_end(&stato, 8),
                                o.get("nome").and_then(Value::as_str).unwrap_or("")
                            )
                        })
                        .collect()
                }
            }
        },
        "Modelli" => {
            let lista = dati
                .get("modelli")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            lista
                .iter()
                .map(|m| {
                    format!(
                        "{}  {}  [{}]",
                        voto_txt(m.get("voto").and_then(Value::as_f64)),
                        m.get("nome").and_then(Value::as_str).unwrap_or(""),
                        m.get("stato").and_then(Value::as_str).unwrap_or("")
                    )
                })
                .collect()
        }
        "Ruoli" => {
            let lista = dati
                .get("ruoli")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if lista.is_empty() {
                return vec!["Nessun ruolo.".to_string()];
            }
            lista
                .iter()
                .map(|r| {
                    let nome = r.get("nome").and_then(Value::as_str).unwrap_or("");
                    let modello = r.get("modello").and_then(Value::as_str).unwrap_or("auto");
                    let tipo = r.get("tipo").and_then(Value::as_str).unwrap_or("");
                    if tipo.is_empty() {
                        format!("{nome}  {modello}")
                    } else {
                        format!("{nome}  {modello}  {tipo}")
                    }
                })
                .collect()
        }
        "Banco" => {
            let ruoli = crate::bench_dati::RUOLI;
            let mut out = vec![
                ruoli
                    .iter()
                    .map(|r| pad_start(&r.chars().take(6).collect::<String>(), 6))
                    .collect::<Vec<_>>()
                    .join(" "),
            ];
            let modelli = dati
                .get("modelli")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            for m in modelli {
                let banco = m.get("banco");
                if banco.is_none() || banco == Some(&Value::Null) {
                    continue;
                }
                let banco = banco.unwrap_or(&Value::Null);
                let voti = ruoli
                    .iter()
                    .map(|r| {
                        let p = banco
                            .pointer(&format!("/ruoli/{r}/punteggio"))
                            .and_then(Value::as_f64);
                        pad_start(&voto_txt(p), 6)
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                out.push(format!(
                    "{voti}  {}",
                    m.get("nome").and_then(Value::as_str).unwrap_or("")
                ));
            }
            out
        }
        "Grafo" => {
            let grafo = dati
                .get("grafo")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if grafo.is_empty() {
                vec!["Nessun grafo per questa cartella.".to_string()]
            } else {
                let mut out = vec!["Quanti file usano ciascuno:".to_string()];
                for g in grafo {
                    let arr = g.as_array().cloned().unwrap_or_default();
                    let f = arr.first().and_then(Value::as_str).unwrap_or("");
                    let n = arr.get(1).and_then(Value::as_i64).unwrap_or(0);
                    out.push(format!("{}  {f}", pad_start(&n.to_string(), 4)));
                }
                out
            }
        }
        _ => {
            let giri = dati
                .get("giri")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let ultimo = giri
                .iter()
                .find(|g| g.get("rapporto").and_then(Value::as_str).is_some());
            let Some(ultimo) = ultimo else {
                return vec!["Nessun rapporto.".to_string()];
            };
            let nome = ultimo.get("nome").and_then(Value::as_str).unwrap_or("");
            let percorso = ultimo.get("rapporto").and_then(Value::as_str).unwrap_or("");
            let testo = std::fs::read_to_string(percorso).unwrap_or_default();
            let mut out = vec![format!("Rapporto di {nome}:"), String::new()];
            out.extend(testo.split('\n').map(str::to_string));
            out
        }
    }
}

/// The screen, clipped to the panel size.
pub fn disegna(dati: &Value, sezione: &str, righe: usize, colonne: usize) -> String {
    let barra = SEZIONI
        .iter()
        .enumerate()
        .map(|(i, s)| {
            if *s == sezione {
                format!("[{} {s}]", i + 1)
            } else {
                format!(" {} {s} ", i + 1)
            }
        })
        .collect::<Vec<_>>()
        .join("");
    let mut corpo = righe_sezione(dati, sezione);
    let limite = righe.saturating_sub(4).max(1);
    corpo.truncate(limite);
    let repo = dati
        .get("repo")
        .and_then(Value::as_str)
        .unwrap_or("(apri dall’azione per vedere un progetto)");
    let mut linee = vec![format!("TeamSwarm  {repo}"), barra, String::new()];
    linee.extend(corpo);
    linee.push(String::new());
    linee.push("numeri: sezione   q: chiudi".to_string());
    linee
        .iter()
        .map(|r| r.chars().take(colonne).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dati() -> Value {
        json!({
            "repo": "/p",
            "pid": 42,
            "operai": [{"nome": "sq-200-uno-0", "stato": "working"}],
            "modelli": [
                {"nome": "a/forte", "voto": 0.7, "stato": "risponde", "banco": {"ruoli": {"file": {"punteggio": 1}}}},
                {"nome": "a/nuovo", "voto": null, "stato": "da provare", "banco": null}
            ],
            "giri": [{"nome": "giro-1", "ordini": 2, "finito": false, "rapporto": null}],
            "ruoli": [{"nome": "revisore", "tipo": "agente"}],
            "grafo": [["src/a.ts", 3]]
        })
    }

    #[test]
    fn ogni_sezione_si_disegna() {
        let d = dati();
        for s in SEZIONI {
            assert!(!righe_sezione(&d, s).is_empty());
        }
        assert!(righe_sezione(&d, "Giri")[0].contains("PID 42"));
        assert_eq!(
            righe_sezione(&d, "Modelli")[1],
            " n/d  a/nuovo  [da provare]"
        );
        let banco = righe_sezione(&d, "Banco").join("\n");
        assert!(banco.contains("a/forte"));
    }

    #[test]
    fn sta_nella_misura_del_riquadro() {
        let schermo = disegna(&dati(), "Modelli", 6, 30);
        let righe: Vec<&str> = schermo.split('\n').collect();
        assert!(righe.len() <= 7);
        assert!(righe.iter().all(|r| r.chars().count() <= 30));
    }

    #[test]
    fn senza_herdr_lo_dice_non_resta_vuoto() {
        let mut d = dati();
        d["operai"] = Value::Null;
        assert_eq!(righe_sezione(&d, "Operai"), vec!["Herdr non risponde."]);
    }

    #[test]
    fn adesso_mostra_errore_hc_o_righe_vive_e_agenti_classifica() {
        let d = json!({"vivo": null});
        assert_eq!(
            righe_sezione(&d, "Adesso"),
            vec!["Sto leggendo i terminali…"]
        );
        let d2 = json!({"vivo": {"disponibile": false, "errore": "hc non risponde"}});
        assert_eq!(righe_sezione(&d2, "Adesso"), vec!["hc non risponde"]);
        let vivo = json!({"disponibile": true, "lavorano": [], "giri": [], "finiti": [], "errori": [], "macchine": []});
        assert!(!righe_sezione(&json!({"vivo": vivo}), "Adesso").is_empty());
        let agenti = crate::premi::classifica_agenti(
            &[
                json!({"agente": "a", "applicato": true, "correzioni": 0, "esito": "ok", "data": "2026-12-20"}),
            ],
            5,
        );
        let testo = righe_sezione(&json!({"agenti": agenti}), "Agenti").join("\n");
        assert!(testo.contains('a'));
    }
}
