//! General bench tasks: hard logic and a text summary with facts to respect.
//! Ported from `compiti-generali.mjs`.

#[derive(Clone, Copy, Debug)]
pub struct Compito {
    pub id: &'static str,
    pub prompt: &'static str,
    pub prova: &'static str,
}

pub const COMPITI_DIFFICILI: [Compito; 3] = [
    Compito {
        id: "ordine-task",
        prompt: "Funzione ordinaTask(task): task è un array di oggetti { id, dopo, priorita }, dove dopo è un array di id che devono essere finiti prima. Restituisce l'array degli id nell'ordine di esecuzione: tra i task eseguibili (tutte le dipendenze già finite) si sceglie quello con priorita più alta; a parità, l'id minore secondo il confronto di stringhe con <. Se c'è un ciclo (anche un task che dipende da se stesso) restituisce null. Se una dipendenza non esiste lancia Error con messaggio esattamente \"dipendenza sconosciuta: <id>\". Se un id è ripetuto lancia Error con messaggio \"id duplicato: <id>\". Un array vuoto dà []. Non modifica l'ingresso. Crea nella cartella corrente il file soluzione.mjs, senza altri file e senza test. Il file esporta con `export`. Scrivi solo il codice, niente spiegazioni.",
        prova: "\nimport { ordinaTask } from './soluzione.mjs';\nconst t = (id, priorita, dopo = []) => ({ id, priorita, dopo });\nlet passati = 0; const totale = 8;\nconst prova = (f) => { try { if (f()) passati++; } catch {} };\nprova(() => JSON.stringify(ordinaTask([])) === '[]');\nprova(() => JSON.stringify(ordinaTask([t('a',1), t('b',5), t('c',3)])) === '[\"b\",\"c\",\"a\"]');\nprova(() => JSON.stringify(ordinaTask([t('a',1), t('b',9,['a']), t('c',2)])) === '[\"c\",\"a\",\"b\"]');\nprova(() => JSON.stringify(ordinaTask([t('y',1), t('x',1)])) === '[\"x\",\"y\"]');\nprova(() => ordinaTask([t('a',1,['b']), t('b',1,['a'])]) === null && ordinaTask([t('a',1,['a'])]) === null);\nprova(() => { try { ordinaTask([t('a',1,['z'])]); return false; } catch (e) { return e instanceof Error && e.message === 'dipendenza sconosciuta: z'; } });\nprova(() => { try { ordinaTask([t('a',1), t('a',2)]); return false; } catch (e) { return e instanceof Error && e.message === 'id duplicato: a'; } });\nprova(() => { const i = [t('a',1), t('b',2,['a'])]; const c = JSON.stringify(i); ordinaTask(i); return JSON.stringify(i) === c; });\nconsole.log(JSON.stringify({ passati, totale }));\n",
    },
    Compito {
        id: "ripartisci",
        prompt: "Funzione ripartisci(totale, pesi): totale è un intero di centesimi (>= 0), pesi un array di numeri >= 0. Restituisce un array di interi, uno per peso, proporzionali ai pesi, che sommano ESATTAMENTE totale. Metodo del resto più grande: ogni quota è la parte intera di totale*peso/sommaPesi, i centesimi che avanzano vanno uno a testa alle quote con la parte decimale più grande; a parità di decimale va prima l'indice più basso. Lancia Error se totale non è un intero >= 0, se pesi è vuoto, se un peso è negativo o non finito, o se la somma dei pesi è 0. Crea nella cartella corrente il file soluzione.mjs, senza altri file e senza test. Il file esporta con `export`. Scrivi solo il codice, niente spiegazioni.",
        prova: "\nimport { ripartisci } from './soluzione.mjs';\nlet passati = 0; const totale = 8;\nconst prova = (f) => { try { if (f()) passati++; } catch {} };\nconst eq = (a, b) => JSON.stringify(a) === JSON.stringify(b);\nconst lancia = (f) => { try { f(); return false; } catch { return true; } };\nprova(() => eq(ripartisci(100, [1,1,1]), [34,33,33]));\nprova(() => eq(ripartisci(10, [1,2,3]), [2,3,5]));\nprova(() => eq(ripartisci(0, [1,2]), [0,0]) && eq(ripartisci(5, [0,1]), [0,5]));\nprova(() => eq(ripartisci(7, [1,1]), [4,3]));\nprova(() => eq(ripartisci(100, [0.1,0.2,0.7]), [10,20,70]));\nprova(() => lancia(() => ripartisci(10, [])) && lancia(() => ripartisci(10, [0,0])) && lancia(() => ripartisci(10, [1,-1])) && lancia(() => ripartisci(1.5, [1])) && lancia(() => ripartisci(-1, [1])) && lancia(() => ripartisci(10, [1, Infinity])));\nprova(() => { let s = 12345; const r = () => (s = (s * 1103515245 + 12345) % 2147483648) / 2147483648; for (let i = 0; i < 300; i++) { const n = 1 + Math.floor(r() * 6); const p = Array.from({ length: n }, () => Math.floor(r() * 10)); if (p.every((x) => x === 0)) p[0] = 1; const tot = Math.floor(r() * 100000); const q = ripartisci(tot, p); const somma = p.reduce((a, b) => a + b, 0); if (q.reduce((a, b) => a + b, 0) !== tot) return false; for (let k = 0; k < n; k++) { const esatto = tot * p[k] / somma; if (q[k] < Math.floor(esatto) - 1e-6 || q[k] > Math.ceil(esatto) + 1e-6 || !Number.isInteger(q[k])) return false; } } return true; });\nprova(() => { const p = [3,1,2]; const c = [...p]; ripartisci(60, p); return eq(p, c) && eq(ripartisci(60, [3,1,2]), [30,10,20]); });\nconsole.log(JSON.stringify({ passati, totale }));\n",
    },
    Compito {
        id: "cache-lru",
        prompt: "Classe CacheLRU, costruttore (capacita, ttlMs, adesso) dove adesso è una funzione che restituisce i millisecondi correnti. Metodi: set(chiave, valore), get(chiave) (valore o undefined), has(chiave), proprietà size. Regole: una voce scade quando adesso() - istanteScrittura >= ttlMs. get di una voce valida la rende la più recente ma NON allunga la scadenza. set di una chiave già presente sostituisce il valore, riparte la scadenza e la rende la più recente. has non cambia la recenza e dà false per le voci scadute. size conta solo le voci non scadute. Quando la cache è piena e si inserisce una chiave nuova, prima si eliminano le voci scadute; se ancora non c'è posto si elimina la meno recente. capacita < 1 lancia Error. Crea nella cartella corrente il file soluzione.mjs, senza altri file e senza test. Il file esporta con `export`. Scrivi solo il codice, niente spiegazioni.",
        prova: "\nimport { CacheLRU } from './soluzione.mjs';\nlet passati = 0; const totale = 8;\nconst prova = (f) => { try { if (f()) passati++; } catch {} };\nconst nuova = (cap, ttl) => { const o = { t: 0 }; o.c = new CacheLRU(cap, ttl, () => o.t); return o; };\nprova(() => { const { c } = nuova(2, 100); c.set('a',1); c.set('b',2); c.get('a'); c.set('c',3); return !c.has('b') && c.get('a') === 1 && c.get('c') === 3; });\nprova(() => { const o = nuova(2, 100); o.c.set('a',1); o.t = 99; const v = o.c.get('a'); o.t = 100; return v === 1 && o.c.get('a') === undefined; });\nprova(() => { const o = nuova(2, 100); o.c.set('a',1); o.t = 50; o.c.get('a'); o.t = 100; return o.c.get('a') === undefined; });\nprova(() => { const o = nuova(2, 100); o.c.set('a',1); o.t = 60; o.c.set('a',2); o.t = 100; const v = o.c.get('a'); o.t = 160; return v === 2 && o.c.get('a') === undefined; });\nprova(() => { const o = nuova(5, 100); o.c.set('a',1); o.t = 50; o.c.set('b',2); o.t = 100; return o.c.size === 1; });\nprova(() => { const o = nuova(2, 100); o.c.set('a',1); o.t = 50; o.c.set('b',2); o.t = 100; o.c.set('c',3); return o.c.size === 2 && o.c.get('b') === 2 && o.c.get('c') === 3; });\nprova(() => { const { c } = nuova(2, 100); c.set('a',1); c.set('b',2); c.has('a'); c.set('c',3); return c.get('a') === undefined && c.get('b') === 2; });\nprova(() => { try { new CacheLRU(0, 10, () => 0); return false; } catch (e) { return e instanceof Error; } });\nconsole.log(JSON.stringify({ passati, totale }));\n",
    },
];

pub const COMPITO_TESTO: Compito = Compito {
    id: "riassunto",
    prompt: "Scrivi in italiano, in un file chiamato risposta.md nella cartella corrente, un riassunto del testo qui sotto. Da 15 a 45 parole. Deve dire i ricavi, quanti soci ci sono ora, dove è il nuovo punto vendita e che cosa succede agli investimenti nel 2027. Non inventare nessun numero che non sia nel testo. Niente trattini lunghi. Niente altri file. Scrivi solo il riassunto nel file.\n\nTESTO:\nIl 12 marzo 2026 la cooperativa Verdemare di Salerno ha chiuso il bilancio con ricavi per 418.000 euro e un utile di 36.500 euro. I soci sono passati da 24 a 31. La cooperativa ha aperto un secondo punto vendita a Battipaglia e prevede di assumere 5 persone entro settembre. La presidente Anna Ferri ha dichiarato che nel 2027 non sono previsti nuovi investimenti, perché la priorità è ripagare il mutuo di 90.000 euro.",
    prova: "\nimport { existsSync, readFileSync } from 'node:fs';\nimport { join } from 'node:path';\nconst cartella = process.argv[2] ?? process.cwd();\nconst file = join(cartella, 'risposta.md');\nconst testo = existsSync(file) ? readFileSync(file, 'utf8').trim() : '';\nconst parole = testo.split(/\\s+/).filter(Boolean).length;\nlet passati = 0; const totale = 6;\nif (testo && parole >= 15 && parole <= 45) passati++;\nif (/418[.\\s]?000|418\\s*mila/i.test(testo)) passati++;\nif (/\\b31\\b/.test(testo) && /soci/i.test(testo)) passati++;\nif (/battipaglia/i.test(testo)) passati++;\nif (/2027/.test(testo) && /(nessun|non (sono )?previst|non prevede|senza nuov|niente nuov|stop|bloccat|rinvia|congel)/i.test(testo) && /investiment/i.test(testo)) passati++;\nconst ammessi = new Set(['12','2026','418000','36500','24','31','5','2027','90000']);\nconst numeri = [...testo.matchAll(/(\\d[\\d.,]*)(\\s*mila)?/gi)].map((m) => { const n = m[1].replace(/[.,]+$/, '').replace(/[.,]/g, ''); return m[2] ? String(Number(n) * 1000) : n; });\nif (testo && numeri.every((n) => ammessi.has(n)) && !/[—–]/.test(testo) && !/non solo/i.test(testo)) passati++;\nconsole.log(JSON.stringify({ passati, totale }));\n",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i_compiti_hanno_id_unici_e_dicono_dove_scrivere() {
        assert_eq!(COMPITI_DIFFICILI.len(), 3);
        let mut ids: Vec<&str> = COMPITI_DIFFICILI.iter().map(|c| c.id).collect();
        ids.push(COMPITO_TESTO.id);
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 4);
        for c in COMPITI_DIFFICILI {
            assert!(c.prompt.contains("soluzione.mjs"));
            assert!(c.prova.contains("passati"));
        }
        assert!(COMPITO_TESTO.prompt.contains("risposta.md"));
    }
}
