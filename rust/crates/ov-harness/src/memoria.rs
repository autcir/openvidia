//! RAM protection: a worker OpenCode process can run away. Sum the PSS of
//! the processes in its folder and stop only those above the limit.

use std::path::Path;

use serde_json::{Value, json};

pub const LIMITE_RAM_OPERAIO: u64 = 3 * 1024 * 1024 * 1024;
pub const RAM_LIBERA_MINIMA: u64 = 4 * 1024 * 1024 * 1024;

fn byte_del_processo(directory: &Path) -> u64 {
    if let Ok(testo) = std::fs::read_to_string(directory.join("smaps_rollup"))
        && let Some(riga) = testo.split('\n').find(|r| r.starts_with("Pss:"))
    {
        let cifre: String = riga.chars().filter(|c| c.is_ascii_digit()).collect();
        let kb: u64 = cifre.parse().unwrap_or(0);
        return kb * 1024;
    }
    let Ok(testo) = std::fs::read_to_string(directory.join("status")) else {
        return 0;
    };
    let riga = testo
        .split('\n')
        .find(|r| r.starts_with("VmRSS:"))
        .unwrap_or("");
    let cifre: String = riga.chars().filter(|c| c.is_ascii_digit()).collect();
    cifre.parse::<u64>().unwrap_or(0) * 1024
}

/// Processes (pid, resident bytes) whose working directory is `cartella` or inside it.
pub fn processi_della_cartella(cartella: &Path, proc: &Path) -> Vec<(u32, u64)> {
    let mut trovati = Vec::new();
    let Ok(entries) = std::fs::read_dir(proc) else {
        return trovati;
    };
    let prefisso = format!("{}/", cartella.to_string_lossy());
    for e in entries.filter_map(Result::ok) {
        let nome = e.file_name();
        let nome = nome.to_string_lossy();
        if nome.is_empty() || !nome.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let dir = e.path();
        let Ok(cwd) = std::fs::read_link(dir.join("cwd")) else {
            continue;
        };
        let cwd_s = cwd.to_string_lossy();
        if cwd_s != cartella.to_string_lossy() && !cwd_s.starts_with(&prefisso) {
            continue;
        }
        let pid: u32 = nome.parse().unwrap_or(0);
        trovati.push((pid, byte_del_processo(&dir)));
    }
    trovati.sort_by_key(|(pid, _)| *pid);
    trovati
}

fn padre_di(proc: &Path, pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(proc.join(pid.to_string()).join("stat")).ok()?;
    let pos = stat.rfind(')')?;
    let campi: Vec<&str> = stat[pos + 1..].split_whitespace().collect();
    campi.get(1)?.parse().ok()
}

fn discendenti(trovati: &[(u32, u64)], radici: &[u32], proc: &Path) -> Vec<(u32, u64)> {
    let mut dentro: Vec<u32> = radici.to_vec();
    let mut cambiato = true;
    while cambiato {
        cambiato = false;
        for (pid, _) in trovati {
            if dentro.contains(pid) {
                continue;
            }
            if let Some(padre) = padre_di(proc, *pid)
                && dentro.contains(&padre)
            {
                dentro.push(*pid);
                cambiato = true;
            }
        }
    }
    trovati
        .iter()
        .filter(|(pid, _)| dentro.contains(pid))
        .cloned()
        .collect()
}

const DELL_UTENTE: [&str; 15] = [
    "bash", "zsh", "fish", "sh", "dash", "tmux", "herdr", "tail", "less", "man", "ssh", "vim",
    "nvim", "nano", "top",
];

fn dell_utente(pid: u32, proc: &Path) -> bool {
    let io = std::process::id();
    if pid == io {
        return true;
    }
    if let Ok(stat) = std::fs::read_to_string(proc.join(io.to_string()).join("stat"))
        && let Some(pos) = stat.rfind(')')
        && let Some(Ok(ppid)) = stat[pos + 1..]
            .split_whitespace()
            .nth(1)
            .map(str::parse::<u32>)
        && pid == ppid
    {
        return true;
    }
    if let Ok(comm) = std::fs::read_to_string(proc.join(pid.to_string()).join("comm")) {
        let c = comm.trim();
        return DELL_UTENTE.contains(&c) || c == "htop";
    }
    false
}

/// If the worker is over the limit, stop its processes (SIGTERM) and report
/// the bytes and pids. Returns null when under the limit.
pub fn ferma_se_troppa_ram<F>(
    cartella: &Path,
    limite: u64,
    proc: &Path,
    radici: Option<&[u32]>,
    mut uccidi: F,
) -> Option<Value>
where
    F: FnMut(u32),
{
    let tutti = processi_della_cartella(cartella, proc);
    let processi: Vec<(u32, u64)> = match radici {
        Some(r) => discendenti(&tutti, r, proc),
        None => tutti
            .into_iter()
            .filter(|(pid, _)| !dell_utente(*pid, proc))
            .collect(),
    };
    let byte: u64 = processi.iter().map(|(_, b)| *b).sum();
    if byte <= limite {
        return None;
    }
    let mut pids = Vec::new();
    for (pid, _) in &processi {
        uccidi(*pid);
        pids.push(*pid);
    }
    Some(json!({"byte": byte, "pid": pids}))
}

/// Available RAM in bytes from `/proc/meminfo` (MemAvailable).
pub fn ram_disponibile(meminfo: &Path) -> u64 {
    let Ok(testo) = std::fs::read_to_string(meminfo) else {
        return 0;
    };
    let riga = testo
        .split('\n')
        .find(|r| r.starts_with("MemAvailable:"))
        .unwrap_or("");
    let cifre: String = riga.chars().filter(|c| c.is_ascii_digit()).collect();
    cifre.parse::<u64>().unwrap_or(0) * 1024
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    type VoceProc<'a> = (u32, u32, u64, Option<u64>, &'a str, &'a Path);

    fn finto_proc(radice: &Path, voci: &[VoceProc<'_>]) {
        for (pid, ppid, kb, pss, comm, cartella) in voci {
            let dir = radice.join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            if !cartella.as_os_str().is_empty() {
                symlink(cartella, dir.join("cwd")).unwrap();
            }
            std::fs::write(
                dir.join("stat"),
                format!("{pid} (prova) S {ppid} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n"),
            )
            .unwrap();
            std::fs::write(
                dir.join("status"),
                format!("Name:\tprova\nVmRSS:\t{kb} kB\n"),
            )
            .unwrap();
            if !comm.is_empty() {
                std::fs::write(dir.join("comm"), format!("{comm}\n")).unwrap();
            }
            if let Some(p) = pss {
                std::fs::write(dir.join("smaps_rollup"), format!("Pss:\t{p} kB\n")).unwrap();
            }
        }
    }

    #[test]
    fn legge_pss_da_smaps_rollup_e_ripiega_su_rss() {
        let radice = tempfile::tempdir().unwrap();
        let dentro = tempfile::tempdir().unwrap();
        finto_proc(
            radice.path(),
            &[
                (100, 1, 90000, Some(5000), "", dentro.path()),
                (200, 1, 7000, None, "", dentro.path()),
            ],
        );
        let trovati = processi_della_cartella(dentro.path(), radice.path());
        assert_eq!(
            trovati.iter().find(|(p, _)| *p == 100).unwrap().1,
            5000 * 1024
        );
        assert_eq!(
            trovati.iter().find(|(p, _)| *p == 200).unwrap().1,
            7000 * 1024
        );
    }

    #[test]
    fn sotto_il_limite_non_ferma_niente() {
        let radice = tempfile::tempdir().unwrap();
        let dentro = tempfile::tempdir().unwrap();
        finto_proc(
            radice.path(),
            &[(100, 1, 100, None, "opencode", dentro.path())],
        );
        let mut uccisi = Vec::new();
        let r = ferma_se_troppa_ram(dentro.path(), 1_000_000_000_000, radice.path(), None, |p| {
            uccisi.push(p);
        });
        assert!(r.is_none());
        assert!(uccisi.is_empty());
    }

    #[test]
    fn ferma_i_processi_della_cartella_ma_mai_shell_o_tail_dell_utente() {
        let radice = tempfile::tempdir().unwrap();
        let dentro = tempfile::tempdir().unwrap();
        finto_proc(
            radice.path(),
            &[
                (10, 1, 100000, None, "opencode", dentro.path()),
                (11, 1, 100000, None, "node", dentro.path()),
                (20, 1, 100000, None, "bash", dentro.path()),
                (21, 1, 100000, None, "tail", dentro.path()),
            ],
        );
        let uccisi = std::cell::RefCell::new(Vec::new());
        let r = ferma_se_troppa_ram(dentro.path(), 1, radice.path(), None, |p| {
            uccisi.borrow_mut().push(p)
        })
        .unwrap();
        let mut pids: Vec<u64> = r["pid"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        pids.sort();
        assert_eq!(pids, vec![10, 11]);
        let mut u = uccisi.into_inner();
        u.sort();
        assert_eq!(u, vec![10, 11]);
    }

    #[test]
    fn ferma_solo_i_discendenti_di_un_pid_avviato_dal_plugin() {
        let radice = tempfile::tempdir().unwrap();
        let dentro = tempfile::tempdir().unwrap();
        finto_proc(
            radice.path(),
            &[
                (10, 1, 100, None, "", dentro.path()),
                (11, 10, 100, None, "", dentro.path()),
                (20, 1, 100000, None, "", dentro.path()),
            ],
        );
        let uccisi = std::cell::RefCell::new(Vec::new());
        let r = ferma_se_troppa_ram(dentro.path(), 1, radice.path(), Some(&[10]), |p| {
            uccisi.borrow_mut().push(p)
        })
        .unwrap();
        let mut pids: Vec<u64> = r["pid"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        pids.sort();
        assert_eq!(pids, vec![10, 11]);
        let mut u = uccisi.into_inner();
        u.sort();
        assert_eq!(u, vec![10, 11]);
        assert_eq!(r["byte"], json!(200 * 1024));
    }

    #[test]
    fn legge_la_ram_disponibile_del_pc() {
        assert!(ram_disponibile(Path::new("/proc/meminfo")) > 0);
    }
}
