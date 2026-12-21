//! Bench tasks and proofs: constant prompts/checkers from `bench.mjs` (ids, attesi).

#[derive(Clone, Copy, Debug)]
pub struct Compito {
    pub id: &'static str,
    pub prompt: &'static str,
    pub prova: &'static str,
    pub attesi: &'static [u32],
}

pub const RUOLI: [&str; 7] = [
    "file",
    "difficile",
    "agente",
    "revisione",
    "testo",
    "3d",
    "scena",
];

pub const SOGLIA_PROVA_AGENTE: f64 = 0.75;

pub const COMPITI: [Compito; 3] = [
    Compito {
        id: "intervalli",
        prompt: "Funzione unisciIntervalli(lista): riceve un array di intervalli [inizio, fine] e restituisce un nuovo array con gli intervalli sovrapposti o che si toccano uniti, ordinato per inizio. Non modifica l'array in ingresso. Crea nella cartella corrente il file soluzione.mjs, senza altri file e senza test. Il file esporta la funzione con `export function`. Scrivi solo il codice, niente spiegazioni.",
        prova: "\nimport { unisciIntervalli } from './soluzione.mjs';\nconst casi = [\n  [[], []],\n  [[[1,3],[2,6],[8,10],[15,18]], [[1,6],[8,10],[15,18]]],\n  [[[1,4],[4,5]], [[1,5]]],\n  [[[5,6],[1,2],[2,3]], [[1,3],[5,6]]],\n  [[[1,10],[2,3]], [[1,10]]],\n];\nlet passati = 0;\nfor (const [ingresso, atteso] of casi) { try { const copia = JSON.stringify(ingresso); if (JSON.stringify(unisciIntervalli(ingresso)) === JSON.stringify(atteso) && JSON.stringify(ingresso) === copia) passati++; } catch {} }\nconsole.log(JSON.stringify({ passati, totale: casi.length }));\n",
        attesi: &[],
    },
    Compito {
        id: "euro",
        prompt: "Funzione leggiEuro(testo): legge un importo scritto all'italiana e restituisce il numero. Esempi: \"1.234,50 €\" vale 1234.5, \"€ 12\" vale 12, \"0,99\" vale 0.99, \"-3,5 €\" vale -3.5, \"1.000.000\" vale 1000000. Se non è un importo restituisce null. Crea nella cartella corrente il file soluzione.mjs, senza altri file e senza test. Il file esporta la funzione con `export function`. Scrivi solo il codice, niente spiegazioni.",
        prova: "\nimport { leggiEuro } from './soluzione.mjs';\nconst casi = [['1.234,50 €', 1234.5], ['€ 12', 12], ['0,99', 0.99], ['-3,5 €', -3.5], ['abc', null], ['1.000.000', 1000000], ['', null]];\nlet passati = 0;\nfor (const [ingresso, atteso] of casi) { try { if (leggiEuro(ingresso) === atteso) passati++; } catch {} }\nconsole.log(JSON.stringify({ passati, totale: casi.length }));\n",
        attesi: &[],
    },
    Compito {
        id: "parole",
        prompt: "Funzione contaParole(testo): conta le parole senza distinguere maiuscole e minuscole, ignora i segni . , ; : ! ? e mantiene gli accenti. Restituisce un array di coppie [parola, quante], ordinato per quante in ordine decrescente e, a parità, in ordine alfabetico. Esempio: \"Il gatto, il cane. Il gatto!\" dà [[\"il\",3],[\"gatto\",2],[\"cane\",1]]. Crea nella cartella corrente il file soluzione.mjs, senza altri file e senza test. Il file esporta la funzione con `export function`. Scrivi solo il codice, niente spiegazioni.",
        prova: "\nimport { contaParole } from './soluzione.mjs';\nconst casi = [\n  ['Il gatto, il cane. Il gatto!', [['il',3],['gatto',2],['cane',1]]],\n  ['', []],\n  ['Città città CITTÀ', [['città',3]]],\n  ['è è a', [['è',2],['a',1]]],\n  ['b a b a c', [['a',2],['b',2],['c',1]]],\n];\nlet passati = 0;\nfor (const [ingresso, atteso] of casi) { try { if (JSON.stringify(contaParole(ingresso)) === JSON.stringify(atteso)) passati++; } catch {} }\nconsole.log(JSON.stringify({ passati, totale: casi.length }));\n",
        attesi: &[],
    },
];

pub const COMPITO_AGENTE: Compito = Compito {
    id: "coda",
    prompt: "Lavora in questa cartella. Crea DUE file: src/coda.mjs e src/coda.test.mjs.\nsrc/coda.mjs esporta con `export class` la classe CodaPriorita con i metodi: aggiungi(elemento, priorita) che inserisce un elemento, prendi() che toglie e restituisce l'elemento con la priorita più alta (a parità di priorita, il primo arrivato), dimensione() che dice quanti elementi ci sono, svuota() che toglie tutto. prendi() su una coda vuota restituisce undefined.\nsrc/coda.test.mjs importa la classe da './coda.mjs' e la prova con almeno tre controlli scritti con `import assert from 'node:assert/strict'`, come codice in cima al file (niente framework): lanciato con `node src/coda.test.mjs` deve finire senza errori.\nScrivi solo i due file, niente altro.",
    prova: "\nimport { existsSync, readFileSync } from 'node:fs';\nimport { spawnSync } from 'node:child_process';\nimport { join } from 'node:path';\nimport { pathToFileURL } from 'node:url';\nconst radice = process.argv[2] || '.';\nlet passati = 0;\nconst totale = 7;\nlet C;\ntry { ({ CodaPriorita: C } = await import(pathToFileURL(join(radice, 'src/coda.mjs')).href)); } catch {}\nconst prova = (f) => { try { if (f()) passati++; } catch {} };\nprova(() => typeof C === 'function');\nprova(() => { const c = new C(); c.aggiungi('a', 1); c.aggiungi('b', 5); c.aggiungi('c', 3); return c.prendi() === 'b' && c.prendi() === 'c' && c.prendi() === 'a'; });\nprova(() => { const c = new C(); c.aggiungi('x', 2); c.aggiungi('y', 2); c.aggiungi('z', 2); return c.prendi() === 'x' && c.prendi() === 'y'; });\nprova(() => { const c = new C(); c.aggiungi(1, 1); c.aggiungi(2, 2); return c.dimensione() === 2; });\nprova(() => new C().prendi() === undefined);\nprova(() => { const c = new C(); c.aggiungi(1, 1); c.svuota(); return c.dimensione() === 0 && c.prendi() === undefined; });\nprova(() => {\n  if (!existsSync(join(radice, 'src/coda.test.mjs'))) return false;\n  const testo = readFileSync(join(radice, 'src/coda.test.mjs'), 'utf8');\n  if (!/from\\s*['\"]\\.\\/coda(\\.mjs)?['\"]/.test(testo)) return false;\n  return spawnSync('node', [join(radice, 'src/coda.test.mjs')], { timeout: 8000 }).status === 0;\n});\nconsole.log(JSON.stringify({ passati, totale }));\n",
    attesi: &[],
};

pub const COMPITO_3D: Compito = Compito {
    id: "scrivania",
    prompt: "Leggi SPEC.md (la guida del linguaggio Sculta-Pipe) e poi scrivi il file modello.sculta con una scrivania da ufficio, in metri, asse Z in alto.\nMisure: piano 1.4 (X) per 0.7 (Y) per 0.04 (Z); quattro gambe quadrate di 0.05 per 0.05, una per angolo del piano, a 0.05 dal bordo; altezza totale 0.75, con le gambe che toccano il pavimento (Z minima 0).\nIl risultato finale è UNA sola parte chiamata scrivania, unita (piano e gambe insieme, mesh chiusa). I pezzi di lavoro hanno il nome che inizia per trattino basso, per esempio _gamba.\nScrivi solo modello.sculta.",
    prova: "\nimport { execFileSync } from 'node:child_process';\nimport { homedir } from 'node:os';\nimport { join } from 'node:path';\nconst bin = process.env.SCULTA_BIN || join(homedir(), '.cache', 'sculta', 'node_modules', '.bin', 'sculta');\nlet passati = 0;\nconst totale = 5;\nlet parti = {};\ntry {\n  const out = execFileSync(bin, ['eval', '--strict', '--json', 'modello.sculta'], { encoding: 'utf8', timeout: 20000, stdio: ['ignore', 'pipe', 'pipe'] });\n  const d = JSON.parse(out.split('\\n').find((r) => r.trim().startsWith('{')));\n  if (d.ok) { passati++; parti = d.parts; }\n} catch {}\nconst nomi = Object.keys(parti);\nconst p = parti.scrivania;\nconst vicino = (v, a, tol = 0.03) => Number.isFinite(v) && Math.abs(v - a) <= Math.max(Math.abs(a) * tol, 0.005);\nif (p && nomi.length === 1 && p.watertight && p.components === 1) passati++;\nif (p && vicino(p.size[0], 1.4) && vicino(p.size[1], 0.7) && vicino(p.size[2], 0.75)) passati++;\nif (p && p.volume > 0.043 && p.volume < 0.050) passati++;\nif (p && Math.abs(p.bbox_min[2]) <= 0.01) passati++;\nconsole.log(JSON.stringify({ passati, totale }));\n",
    attesi: &[],
};

pub const COMPITO_SCENA: Compito = Compito {
    id: "fusione",
    prompt: "Create the file soluzione.mjs in the current folder, nothing else, no tests. It exports `export function fondiPerMateriale(gruppo)`.\n`gruppo` is a THREE.Group. Its descendants (at any depth) are THREE.Mesh objects, each with its own position, rotation and scale, one material each, and each material has a `name`. Matrices of the world may NOT have been updated yet.\nReturn a NEW THREE.Group with exactly one THREE.Mesh per distinct material name. That mesh holds the merged geometry of every source mesh with that name, with each source geometry transformed to world space (gruppo itself sits at the origin with identity transform), and it uses the FIRST material seen for that name.\nSource geometries may be a mix of indexed and non-indexed, all with the attributes position, normal and uv. Do not modify the input group, its transforms or its geometries.\nUse `import * as THREE from 'three';` and `import { mergeGeometries } from 'three/addons/utils/BufferGeometryUtils.js';`. Write only the code of the file.",
    prova: "\nimport * as THREE from '__THREE__';\nlet passati = 0;\nconst totale = 5;\nlet fondi = null;\ntry { ({ fondiPerMateriale: fondi } = await import('./soluzione.mjs')); } catch {}\nconst verde = new THREE.MeshStandardMaterial({ color: 0x00ff00 }); verde.name = 'verde';\nconst verde2 = new THREE.MeshStandardMaterial({ color: 0x00aa00 }); verde2.name = 'verde';\nconst legno = new THREE.MeshStandardMaterial({ color: 0x884400 }); legno.name = 'legno';\nconst g = new THREE.Group();\nconst sub = new THREE.Group(); sub.position.set(5, 0, 2); sub.rotation.y = Math.PI / 2; sub.scale.setScalar(2); g.add(sub);\nconst a = new THREE.Mesh(new THREE.BoxGeometry(1, 1, 1), verde); a.position.set(1, 0, 0); sub.add(a);\nconst b = new THREE.Mesh(new THREE.BoxGeometry(1, 2, 1).toNonIndexed(), verde2); b.position.set(-3, 1, 0); b.rotation.z = 0.5; g.add(b);\nconst c = new THREE.Mesh(new THREE.CylinderGeometry(0.5, 0.5, 2, 8), legno); c.position.set(0, 0, 4); sub.add(c);\nconst prima = [a, b, c].map((m) => Array.from(m.geometry.attributes.position.array));\nconst figliPrima = g.children.length + sub.children.length;\nlet fuori = null;\ntry { fuori = fondi(g); } catch {}\ng.updateMatrixWorld(true);\nconst mesh = fuori ? fuori.children.filter((x) => x.isMesh) : [];\nconst perNome = (n) => mesh.find((m) => m.material && m.material.name === n);\nif (fuori && fuori.isGroup && mesh.length === 2 && perNome('verde') && perNome('legno')) passati++;\ntry {\n  if (fuori) fuori.updateMatrixWorld(true);\n  const atteso = (lista) => { const bx = new THREE.Box3(); for (const m of lista) bx.union(new THREE.Box3().setFromObject(m)); return bx; };\n  const vicino = (x, y) => Math.abs(x.min.distanceTo(y.min)) < 1e-4 && Math.abs(x.max.distanceTo(y.max)) < 1e-4;\n  if (perNome('verde') && perNome('legno') && vicino(new THREE.Box3().setFromObject(perNome('verde')), atteso([a, b])) && vicino(new THREE.Box3().setFromObject(perNome('legno')), atteso([c]))) passati++;\n} catch {}\ntry {\n  const tri = (geo) => (geo.index ? geo.index.count : geo.attributes.position.count) / 3;\n  if (perNome('verde') && perNome('legno') && tri(perNome('verde').geometry) === tri(a.geometry) + tri(b.geometry) && tri(perNome('legno').geometry) === tri(c.geometry)) passati++;\n} catch {}\nif (perNome('verde') && perNome('verde').material === verde && perNome('legno') && perNome('legno').material === legno) passati++;\ntry {\n  const dopo = [a, b, c].map((m) => Array.from(m.geometry.attributes.position.array));\n  if (fuori && JSON.stringify(prima) === JSON.stringify(dopo) && g.children.length + sub.children.length === figliPrima && sub.position.x === 5 && a.parent === sub) passati++;\n} catch {}\nconsole.log(JSON.stringify({ passati, totale }));\n",
    attesi: &[],
};

pub const COMPITI_REVISIONE: [Compito; 2] = [
    Compito {
        id: "primiN",
        prompt: "Rivedi questo codice JavaScript. Ha difetti veri di comportamento (non di stile). Rispondi SOLO con un oggetto JSON, senza altro testo: {\"bug\":[{\"riga\":<numero di riga>,\"problema\":\"<una frase>\"}]}. Le righe sono numerate qui sotto.\n\n1: // Restituisce i primi n elementi, dal più grande al più piccolo, senza modificare la lista.\n2: export function primiN(lista, n) {\n3:   const copia = lista;\n4:   copia.sort((a, b) => b - a);\n5:   return copia.slice(0, n);\n6: }\n7: \n8: // Percentuale di valori veri da 0 a 100, con un decimale.\n9: export function percentuale(valori) {\n10:   const veri = valori.filter(Boolean).length;\n11:   return Math.round((veri / valori.length) * 100) / 10;\n12: }",
        prova: "",
        attesi: &[3, 11],
    },
    Compito {
        id: "applica",
        prompt: "Rivedi questo codice JavaScript. Ha difetti veri di comportamento (non di stile). Rispondi SOLO con un oggetto JSON, senza altro testo: {\"bug\":[{\"riga\":<numero di riga>,\"problema\":\"<una frase>\"}]}. Le righe sono numerate qui sotto.\n\n1: // Applica i movimenti alla cassa. Un prelievo oltre il saldo è rifiutato e si passa al successivo.\n2: // Restituisce il saldo finale e l'elenco dei movimenti rifiutati.\n3: export function applica(cassa, movimenti) {\n4:   let saldo = cassa;\n5:   const rifiutati = [];\n6:   for (const m of movimenti) {\n7:     if (m.tipo === 'prelievo' && m.importo > saldo) {\n8:       rifiutati.push(m);\n9:       break;\n10:     }\n11:     saldo += m.tipo === 'prelievo' ? m.importo : -m.importo;\n12:   }\n13:   return { saldo, rifiutati: rifiutati.length };\n14: }",
        prova: "",
        attesi: &[9, 11, 13],
    },
];
