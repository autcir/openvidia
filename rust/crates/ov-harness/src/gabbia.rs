//! Sandbox for worker checks: tests written by a worker run without network,
//! without the home directory and without secrets. The system is read-only,
//! the worker's copy is writable, and writes to dependencies are thrown away.
//! Ported from `gabbia.mjs`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const SPENTA: &str = "no";

pub const BWRAP_MANCANTE: &str = "manca bwrap (pacchetto bubblewrap): senza sandbox il controllo non parte. Per farne a meno: SQUADRA_SANDBOX=no.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Esito {
    pub stato: i32,
    pub uscita: String,
}

pub type Esegui<'a> = dyn Fn(&Path, &[String], u64) -> Result<Esito, String> + 'a;

pub fn bwrap_disponibile() -> bool {
    Command::new("bwrap")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn dentro(percorso: &str, base: &str) -> bool {
    percorso == base
        || percorso
            .strip_prefix(base)
            .map(|resto| resto.starts_with('/'))
            .unwrap_or(false)
}

pub struct OpzioniGabbia<'a> {
    pub copia: &'a Path,
    pub repo: &'a Path,
    pub casa: &'a Path,
    pub env: &'a BTreeMap<String, String>,
    pub node: &'a Path,
    pub lettura: &'a [PathBuf],
}

/// The command to run in place of `comando`, enclosed in the sandbox.
pub fn argomenti_gabbia(comando: &[String], o: &OpzioniGabbia<'_>) -> Result<Vec<String>, String> {
    let nodo = std::fs::canonicalize(o.node).map_err(|e| e.to_string())?;
    let nodo_str = nodo.to_string_lossy().to_string();
    let casa = o.casa.to_string_lossy().to_string();
    let repo = o.repo.to_string_lossy().to_string();
    let copia = o.copia.to_string_lossy().to_string();
    let dir_nodo = nodo
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/"));
    let attrezzi: Vec<String> = vec![
        dir_nodo
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default(),
        format!("{casa}/.rustup"),
        format!("{casa}/.cargo/bin"),
        format!("{casa}/.cargo/config.toml"),
        format!("{casa}/.bun/bin"),
        format!("{casa}/.local/bin/bun"),
    ];
    let nominati: Vec<String> = comando
        .iter()
        .filter(|p| dentro(p, &repo) && p.as_str() != repo)
        .cloned()
        .collect();
    let mut a: Vec<String> = vec![
        "--unshare-all".into(),
        "--die-with-parent".into(),
        "--ro-bind".into(),
        "/".into(),
        "/".into(),
        "--tmpfs".into(),
        "/home".into(),
        "--tmpfs".into(),
        "/root".into(),
        "--tmpfs".into(),
        "/run".into(),
        "--tmpfs".into(),
        "/tmp".into(),
        "--proc".into(),
        "/proc".into(),
        "--dev".into(),
        "/dev".into(),
    ];
    if !dentro(&casa, "/home") && !dentro(&casa, "/root") && !dentro(&casa, "/tmp") {
        a.push("--tmpfs".into());
        a.push(casa.clone());
    }
    let mut da_legare: Vec<String> = attrezzi.clone();
    da_legare.extend(nominati);
    da_legare.extend(o.lettura.iter().map(|p| p.to_string_lossy().to_string()));
    for p in &da_legare {
        a.push("--ro-bind-try".into());
        a.push(p.clone());
        a.push(p.clone());
    }
    let coppie_overlay = [
        (o.repo.join("node_modules"), format!("{repo}/node_modules")),
        (
            o.casa.join(".cargo/registry"),
            format!("{casa}/.cargo/registry"),
        ),
    ];
    for (vero, dove) in coppie_overlay {
        if vero.exists() {
            let vero_reale = std::fs::canonicalize(&vero).map_err(|e| e.to_string())?;
            a.push("--overlay-src".into());
            a.push(vero_reale.to_string_lossy().to_string());
            a.push("--tmp-overlay".into());
            a.push(dove);
        }
    }
    a.push("--bind".into());
    a.push(copia.clone());
    a.push(copia.clone());
    let git = o.copia.join(".git");
    if git.exists() {
        a.push("--ro-bind".into());
        a.push(git.to_string_lossy().to_string());
        a.push(git.to_string_lossy().to_string());
    }
    a.push("--clearenv".into());
    let percorsi = [
        dir_nodo.to_string_lossy().to_string(),
        format!("{casa}/.cargo/bin"),
        format!("{casa}/.local/bin"),
        "/usr/local/bin".into(),
        "/usr/bin".into(),
        "/bin".into(),
    ];
    let lang = o
        .env
        .get("LANG")
        .cloned()
        .unwrap_or_else(|| "C.UTF-8".into());
    let ambiente = [
        ("PATH", percorsi.join(":")),
        ("HOME", casa),
        ("LANG", lang),
        ("TERM", "dumb".into()),
        ("CI", "1".into()),
        ("CARGO_NET_OFFLINE", "true".into()),
    ];
    for (nome, valore) in ambiente {
        a.push("--setenv".into());
        a.push(nome.into());
        a.push(valore);
    }
    let mut fuori = vec!["bwrap".to_string()];
    fuori.extend(a);
    fuori.push("--chdir".into());
    fuori.push(copia);
    fuori.push("--".into());
    fuori.extend(comando.iter().cloned());
    let _ = nodo_str;
    Ok(fuori)
}

#[derive(Clone)]
pub struct Gabbia {
    pub repo: PathBuf,
    pub lettura: Vec<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub node: PathBuf,
    pub disponibile: bool,
    pub spenta: bool,
}

impl Gabbia {
    pub fn nuova(
        repo: impl Into<PathBuf>,
        lettura: Vec<PathBuf>,
        env: BTreeMap<String, String>,
    ) -> Self {
        let spenta = env.get("SQUADRA_SANDBOX").map(String::as_str) == Some(SPENTA);
        let node = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("node"));
        Gabbia {
            repo: repo.into(),
            lettura,
            env,
            node,
            disponibile: bwrap_disponibile(),
            spenta,
        }
    }

    pub fn con_disponibilita(mut self, disponibile: bool) -> Self {
        self.disponibile = disponibile;
        self
    }

    /// Run the check executor inside the sandbox. A step the project declares
    /// `fuori` needs network and keys, so it runs directly.
    pub fn esegui(
        &self,
        esegui: &Esegui<'_>,
        copia: &Path,
        comando: &[String],
        secondi: u64,
        fuori: bool,
    ) -> Result<Esito, String> {
        if self.spenta || fuori {
            return esegui(copia, comando, secondi);
        }
        if !self.disponibile {
            return Ok(Esito {
                stato: 126,
                uscita: BWRAP_MANCANTE.to_string(),
            });
        }
        let casa = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/home"));
        let args = argomenti_gabbia(
            comando,
            &OpzioniGabbia {
                copia,
                repo: &self.repo,
                casa: &casa,
                env: &self.env,
                node: &self.node,
                lettura: &self.lettura,
            },
        )?;
        esegui(copia, &args, secondi)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_vuoto() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    #[test]
    fn senza_bwrap_il_controllo_non_parte_e_si_spegne_solo_a_mano() {
        let mut env = BTreeMap::new();
        env.insert("SQUADRA_SANDBOX".into(), "no".into());
        let g = Gabbia::nuova("/r", Vec::new(), env);
        assert!(g.spenta);
        let chiamato = std::cell::Cell::new(false);
        let esegui = |_c: &Path, _cmd: &[String], _s: u64| {
            chiamato.set(true);
            Ok(Esito {
                stato: 0,
                uscita: String::new(),
            })
        };
        let r = g
            .esegui(&esegui, Path::new("/c"), &["node".into()], 1, false)
            .unwrap();
        assert_eq!(r.stato, 0);
        assert!(chiamato.get());

        let g = Gabbia::nuova("/r", Vec::new(), env_vuoto()).con_disponibilita(false);
        let chiamato = std::cell::Cell::new(false);
        let esegui = |_c: &Path, _cmd: &[String], _s: u64| {
            chiamato.set(true);
            Ok(Esito {
                stato: 0,
                uscita: String::new(),
            })
        };
        let r = g
            .esegui(&esegui, Path::new("/c"), &["node".into()], 1, false)
            .unwrap();
        assert_eq!(r.stato, 126);
        assert!(r.uscita.contains("manca bwrap"));
        assert!(!chiamato.get());
    }

    #[test]
    fn ambiente_non_porta_variabili_di_chi_lancia() {
        let mut env = BTreeMap::new();
        env.insert("TOKEN_SEGRETO".into(), "x".into());
        let casa = PathBuf::from("/home/prova");
        let node = std::env::current_exe().unwrap();
        let args = argomenti_gabbia(
            &["node".to_string()],
            &OpzioniGabbia {
                copia: Path::new("/c"),
                repo: Path::new("/r"),
                casa: &casa,
                env: &env,
                node: &node,
                lettura: &[],
            },
        )
        .unwrap();
        assert!(args.iter().any(|a| a == "--clearenv"));
        assert!(!args.join(" ").contains("TOKEN_SEGRETO"));
        assert_eq!(&args[args.len() - 2..], &["--", "node"]);
    }

    #[test]
    fn sandbox_vera_isola_home_e_dipendenze() {
        if !bwrap_disponibile() {
            return;
        }
        let base_home = PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache");
        let _ = std::fs::create_dir_all(&base_home);
        let base = tempfile::Builder::new()
            .prefix("ts-gabbia-")
            .tempdir_in(&base_home)
            .unwrap();
        let copia = base.path().join("copia");
        let repo = base.path().join("repo");
        std::fs::create_dir_all(&copia).unwrap();
        std::fs::create_dir_all(repo.join("node_modules")).unwrap();
        let dato = repo.join("node_modules/dato.txt");
        std::fs::write(&dato, "originale").unwrap();
        let segreto = base.path().join("segreto.txt");
        std::fs::write(&segreto, "non leggermi").unwrap();

        let node = PathBuf::from(
            String::from_utf8(
                Command::new("node")
                    .args(["-p", "process.execPath"])
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
            .trim(),
        );
        let env = env_vuoto();
        let casa = PathBuf::from(std::env::var_os("HOME").unwrap());
        let prova = |codice: &str| -> String {
            let comando = vec![
                node.to_string_lossy().to_string(),
                "-e".to_string(),
                codice.to_string(),
            ];
            let args = argomenti_gabbia(
                &comando,
                &OpzioniGabbia {
                    copia: &copia,
                    repo: &repo,
                    casa: &casa,
                    env: &env,
                    node: &node,
                    lettura: &[],
                },
            )
            .unwrap();
            let out = Command::new(&args[0]).args(&args[1..]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let codice = format!(
            "console.log(require('fs').existsSync({}))",
            serde_json::to_string(&segreto.to_string_lossy()).unwrap()
        );
        assert_eq!(prova(&codice), "false");

        let dato_str = serde_json::to_string(&dato.to_string_lossy()).unwrap();
        prova(&format!(
            "const fs=require('fs');fs.writeFileSync('esito.txt','ok');fs.writeFileSync({dato_str},'cambiato')"
        ));
        assert_eq!(
            std::fs::read_to_string(copia.join("esito.txt")).unwrap(),
            "ok"
        );
        assert_eq!(std::fs::read_to_string(&dato).unwrap(), "originale");

        let rete = "console.log(Object.keys(require('os').networkInterfaces()).filter(n=>n!=='lo').length)";
        assert_eq!(prova(rete), "0");
    }
}
