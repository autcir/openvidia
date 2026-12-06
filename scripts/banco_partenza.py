# Starting benchmark of the OpenVidia proxy: every chat model on six machine-checked tasks, then a
# concurrency probe. Standard library only. Model code runs in a throwaway dir with a timeout.
import concurrent.futures as cf
import json
import re
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request

BASE = "http://localhost:1919/v1/chat/completions"
MODELS = [
    "nvidia/nemotron-3-ultra-550b-a55b",
    "thinkingmachines/inkling-2-small",
    "moonshotai/kimi-k3.1-pro",
    "stepfun-ai/step-5-preview",
    "minimaxai/minimax-m3.1-flash",
    "nvidia/nemotron-3.5-super-vl-120b-a12b",
    "nvidia/nemotron-3.5-lightning-30b-a3b",
    "nvidia/nemotron-3-nano-omni-30b-a3b-reasoning",
    "nvidia/nemotron-3.5-bolt-e4b",
    "mistralai/mistral-large-4-1t-a52b",
    "z-ai/glm-5.3-flash",
    "poolside/laguna-xs-2.1",
    "google/gemma-3-12b-it",
    "nvidia/cosmos-reason2-8b",
]
TIMEOUT = 150


def call(model, messages, tools=None, max_tokens=2000):
    body = {"model": model, "messages": messages, "max_tokens": max_tokens, "temperature": 0}
    if tools:
        body["tools"] = tools
    req = urllib.request.Request(BASE, json.dumps(body).encode(), {"content-type": "application/json"})
    t0 = time.time()
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT) as r:
            d = json.load(r)
        msg = d["choices"][0]["message"]
        return {"ok": True, "s": time.time() - t0, "msg": msg, "usage": d.get("usage") or {}}
    except Exception as e:  # noqa: BLE001 - the benchmark records any failure as a result
        return {"ok": False, "s": time.time() - t0, "err": str(e)[:160]}


def text(res):
    c = res["msg"].get("content") or ""
    return re.sub(r"<think>.*?</think>", "", c, flags=re.S).strip()


def code_block(s, lang):
    m = re.search(r"```(?:" + lang + r")?\s*\n(.*?)```", s, re.S)
    return (m.group(1) if m else s).strip()


def t_python(model):
    q = ("Scrivi in Python la funzione `normalizza_piva(s: str) -> str | None`: toglie spazi e il prefisso "
         "IT (maiuscolo o minuscolo), restituisce le 11 cifre se sono esattamente 11 cifre e la cifra di "
         "controllo della partita IVA italiana è corretta (algoritmo di Luhn sulle 11 cifre), altrimenti None. "
         "Solo il codice in un blocco ```python.")
    r = call(model, [{"role": "user", "content": q}])
    if not r["ok"]:
        return r, False
    code = code_block(text(r), "python")
    tests = ("\nassert normalizza_piva('IT 01234567897')=='01234567897'\n"
             "assert normalizza_piva('it01234567897')=='01234567897'\n"
             "assert normalizza_piva('01234567890') is None\n"
             "assert normalizza_piva('1234567897') is None\n"
             "assert normalizza_piva('0123456789A') is None\nprint('PASS')\n")
    with tempfile.TemporaryDirectory() as d:
        try:
            out = subprocess.run([sys.executable, "-I", "-c", code + tests], cwd=d, capture_output=True,
                                 text=True, timeout=10)
            return r, "PASS" in out.stdout
        except subprocess.TimeoutExpired:
            return r, False


def t_sql(model):
    q = ("Tabelle SQLite: clienti(id integer, nome text, archiviato integer) e fatture(id integer, cliente_id "
         "integer, importo_cent integer, pagata integer). Scrivi UNA query che restituisce, per ogni cliente non "
         "archiviato, id e totale delle fatture NON pagate in centesimi (0 se non ne ha), ordinata per totale "
         "decrescente e poi id crescente. Solo la query in un blocco ```sql.")
    r = call(model, [{"role": "user", "content": q}])
    if not r["ok"]:
        return r, False
    db = sqlite3.connect(":memory:")
    db.executescript("create table clienti(id integer, nome text, archiviato integer);"
                     "create table fatture(id integer, cliente_id integer, importo_cent integer, pagata integer);"
                     "insert into clienti values (1,'a',0),(2,'b',0),(3,'c',1),(4,'d',0);"
                     "insert into fatture values (1,1,1000,0),(2,1,500,1),(3,2,3000,0),(4,3,9999,0),(5,2,200,0);")
    try:
        rows = db.execute(code_block(text(r), "sql").rstrip(";")).fetchall()
    except Exception:  # noqa: BLE001
        return r, False
    return r, [tuple(x) for x in rows] == [(2, 3200), (1, 1000), (4, 0)]


def t_rust_read(model):
    q = ("Cosa stampa questo programma Rust? Rispondi solo con l'output, una riga.\n```rust\nfn main() {\n"
         "    let v: Vec<i32> = vec![3, 1, 4, 1, 5, 9, 2, 6];\n"
         "    let s: i32 = v.iter().filter(|x| **x % 2 == 1).map(|x| x * x).sum();\n"
         "    let m = v.iter().rev().skip(2).max().unwrap();\n    println!(\"{}-{}\", s, m);\n}\n```")
    r = call(model, [{"role": "user", "content": q}], max_tokens=1500)
    return r, r["ok"] and "117-9" in text(r).replace(" ", "")


def t_review(model):
    q = ("Trova il difetto di sicurezza in questa funzione Rust di un servizio web e rispondi con il numero di "
         "riga e una frase.\n```rust\n1 async fn documento(pool: &Pool, org: &str, id: &str) -> Result<Row> {\n"
         "2     let conn = pool.get().await?;\n3     let q = format!(\"select * from documents where id = '{id}'\");\n"
         "4     let row = conn.query_one(&q, &[]).await?;\n5     Ok(row)\n6 }\n```")
    r = call(model, [{"role": "user", "content": q}], max_tokens=1500)
    t = text(r).lower() if r["ok"] else ""
    return r, r["ok"] and re.search(r"\b3\b", t) is not None and ("inject" in t or "iniez" in t)


def t_italiano(model):
    q = ("Riscrivi per un titolare non tecnico, in italiano semplice, al massimo 3 frasi brevi, senza trattino "
         "lungo, senza parole inglesi: 'Il deploy del release candidate è fallito per un timeout del gateway "
         "upstream durante il rollout sul nodo; abbiamo fatto rollback e rilanceremo alle 21.'")
    r = call(model, [{"role": "user", "content": q}], max_tokens=1500)
    if not r["ok"]:
        return r, False
    t = text(r)
    bad = re.search(r"\b(deploy|release|candidate|timeout|gateway|upstream|rollout|rollback)\b", t, re.I)
    frasi = [x for x in re.split(r"[.!?]+", t) if x.strip()]
    return r, (not bad) and "—" not in t and len(frasi) <= 3 and "21" in t


def t_tool(model):
    tools = [{"type": "function", "function": {"name": "crea_compito", "description": "Crea un compito per un ruolo",
              "parameters": {"type": "object", "properties": {"titolo": {"type": "string"},
                             "ruolo": {"type": "string", "enum": ["ceo", "cfo", "cmo"]},
                             "scadenza": {"type": "string", "description": "AAAA-MM-GG"}},
                             "required": ["titolo", "ruolo", "scadenza"]}}}]
    q = "Crea un compito per il responsabile finanziario: 'Abbina i movimenti di novembre', scadenza 15 dicembre 2026."
    r = call(model, [{"role": "user", "content": q}], tools=tools, max_tokens=1500)
    if not r["ok"]:
        return r, False
    tc = r["msg"].get("tool_calls") or []
    try:
        a = json.loads(tc[0]["function"]["arguments"])
        return r, tc[0]["function"]["name"] == "crea_compito" and a.get("ruolo") == "cfo" and a.get("scadenza") == "2026-12-15"
    except Exception:  # noqa: BLE001
        return r, False


TASKS = [("python", t_python), ("sql", t_sql), ("rust", t_rust_read), ("revisione", t_review),
         ("italiano", t_italiano), ("strumenti", t_tool)]


def bench_model(model):
    out = {"model": model, "tasks": {}}
    for name, fn in TASKS:
        r, passed = fn(model)
        out["tasks"][name] = {"pass": bool(passed), "ok": r["ok"], "s": round(r["s"], 1),
                              "tok": (r.get("usage") or {}).get("completion_tokens"), "err": r.get("err")}
    return out


def concurrency(model, n):
    with cf.ThreadPoolExecutor(n) as ex:
        res = list(ex.map(lambda _: call(model, [{"role": "user", "content": "Rispondi solo: ok"}], max_tokens=20),
                          range(n)))
    return {"n": n, "ok": sum(r["ok"] for r in res), "p50_s": round(sorted(r["s"] for r in res)[n // 2], 1)}


if __name__ == "__main__":
    t0 = time.time()
    with cf.ThreadPoolExecutor(len(MODELS)) as ex:
        results = list(ex.map(bench_model, MODELS))
    conc = {m: [concurrency(m, n) for n in (10, 30, 60)] for m in MODELS[:2]}
    json.dump({"started": t0, "minutes": round((time.time() - t0) / 60, 1), "results": results, "concurrency": conc},
              open(sys.argv[1], "w"), indent=1, ensure_ascii=False)
    print("FINE", round((time.time() - t0) / 60, 1), "min")
