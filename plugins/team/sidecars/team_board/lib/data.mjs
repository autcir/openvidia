import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, basename } from 'node:path';

function readJsonFile(path) {
  if (!path) return { data: null, error: 'missing path' };
  try {
    const raw = readFileSync(path, 'utf-8');
    return { data: JSON.parse(raw), error: null };
  } catch (err) {
    return { data: null, error: String(err && err.message ? err.message : err).slice(0, 120) };
  }
}

function cacheWarning(label, error) {
  // A missing bench cache is normal on a machine that never ran the Squadra
  // bench: the live traffic from the proxy already fills the tab.
  if (!error || error.includes('ENOENT')) return '';
  return `${label}: ${error}`;
}

function asObject(value) {
  if (value && typeof value === 'object' && !Array.isArray(value)) return value;
  return {};
}

function stripAnsiAndBox(text) {
  return String(text || '')
    .replace(/\x1B\[[0-?]*[ -/]*[@-~]/g, '')
    .replace(/[\u2500-\u257F]/g, '')
    .trim();
}

function shortReason(text) {
  const clean = stripAnsiAndBox(text).replace(/\s+/g, ' ').trim();
  return clean.slice(0, 160);
}

function toNumber(value) {
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

function providerOf(id) {
  const s = String(id || '');
  const idx = s.indexOf('/');
  return idx > 0 ? s.slice(0, idx) : s;
}

function minutesLeftFrom(resumeAt, nowMs) {
  if (!resumeAt) return 0;
  const t = Date.parse(resumeAt);
  if (!Number.isFinite(t)) return 0;
  const diff = Math.ceil((t - nowMs) / 60000);
  return diff > 0 ? diff : 0;
}

// The bench and the daily ranking list an OpenVidia model as
// `openvidia/<id>`; the proxy traffic records `<id>`. One row per served model.
function servedId(id) {
  const s = String(id || '');
  return s.startsWith('openvidia/') ? s.slice('openvidia/'.length) : s;
}

function checksText(detail) {
  const checks = asObject(detail);
  const parts = Object.entries(checks)
    .filter(([, value]) => typeof value === 'string' && value.includes('/'))
    .map(([name, value]) => `${name} ${value}`);
  if (parts.length) return parts.slice(0, 3).join(', ');
  return typeof detail === 'object' && detail !== null ? JSON.stringify(detail) : String(detail || '');
}

const BENCH_FRESH_MS = 24 * 60 * 60 * 1000;

function isFresh(when, nowMs) {
  const t = Date.parse(when);
  return Number.isFinite(t) && nowMs - t < BENCH_FRESH_MS && nowMs >= t - 60_000;
}

export function readBench(bancoPath, rankingPath, traffic = null, nowMs = Date.now()) {
  const banco = readJsonFile(bancoPath);
  const ranking = readJsonFile(rankingPath);
  const bancoModels = asObject(asObject(banco.data).modelli);
  const rankingItems = Array.isArray(asObject(ranking.data).ranking) ? ranking.data.ranking : [];
  const trafficModels = Array.isArray(traffic?.models) ? traffic.models : [];
  // The Team cache also holds models from other providers (OpenCode free,
  // OpenRouter, ...). OpenVidia only shows the models it serves: a cache row is
  // kept when it carries the openvidia/ prefix or appears in live traffic.
  const trafficIds = new Set(trafficModels.map((row) => servedId(asObject(row).model)).filter(Boolean));
  const isOpenvidiaModel = (rawId) => String(rawId).startsWith('openvidia/') || trafficIds.has(servedId(rawId));
  const rowsById = new Map();

  for (const [model, infoRaw] of Object.entries(bancoModels)) {
    if (!isOpenvidiaModel(model)) continue;
    const info = asObject(infoRaw);
    const id = servedId(model);
    const when = typeof info.quando === 'string' ? info.quando : '';
    rowsById.set(id, {
      id,
      provider: providerOf(id),
      // Score is live reliability; quality is the bench result. Keep them apart
      // so a model with no traffic does not look 90% reliable.
      score: null,
      seconds: toNumber(info.secondi),
      quality: toNumber(info.punteggio),
      qualityWhen: when,
      qualitySource: 'bench',
      qualityFresh: when ? isFresh(when, nowMs) : null,
      detail: checksText(info.dettaglio),
      when,
      source: 'bench',
    });
  }

  const rankingWhen = typeof ranking.data?.generated_at === 'string' ? ranking.data.generated_at : '';
  for (const itemRaw of rankingItems) {
    const item = asObject(itemRaw);
    const rawId = typeof item.opencode === 'string' ? item.opencode : '';
    if (!rawId || !isOpenvidiaModel(rawId)) continue;
    const id = servedId(rawId);
    const existing = rowsById.get(id) || {
      id,
      provider: providerOf(id),
      score: null,
      seconds: null,
      quality: null,
      qualityWhen: '',
      qualitySource: '',
      qualityFresh: null,
      detail: '',
      when: '',
      source: 'ranking',
    };
    const score = toNumber(item.score);
    if (existing.quality == null && score != null) {
      existing.quality = score;
      existing.qualitySource = 'ranking';
      existing.qualityWhen = rankingWhen;
      existing.qualityFresh = rankingWhen ? isFresh(rankingWhen, nowMs) : null;
    }
    existing.rankingScore = score;
    if (existing.seconds == null && toNumber(item.avg_seconds) != null) existing.seconds = toNumber(item.avg_seconds);
    if (!existing.detail) {
      const parts = [];
      if (toNumber(item.bench) != null) parts.push(`bench=${item.bench}`);
      if (toNumber(item.review) != null) parts.push(`review=${item.review}`);
      if (typeof item.probe === 'string') parts.push(`probe=${item.probe}`);
      existing.detail = parts.join(', ');
    }
    if (!existing.when) existing.when = rankingWhen;
    if (existing.source === 'bench') existing.source = 'bench+ranking';
    else if (existing.source !== 'bench+ranking') existing.source = 'ranking';
    rowsById.set(id, existing);
  }

  // OpenVidia's own completed traffic is the freshest evidence: it replaces the
  // cached score and seconds for the same model and adds tokens/s, which no cache
  // file carries. Once the recent window has enough samples, the tab shows that
  // window instead of the full history, so a policy change shows up quickly.
  const recentMin = toNumber(traffic?.order_min_samples) ?? 5;
  for (const rowRaw of trafficModels) {
    const t = asObject(rowRaw);
    const rawId = typeof t.model === 'string' ? t.model : '';
    if (!rawId) continue;
    const id = servedId(rawId);
    const samples = toNumber(t.samples);
    const recent = asObject(t.recent);
    const recentSamples = toNumber(recent.samples);
    const useRecent = recentSamples != null && recentSamples >= recentMin;
    const reliability = toNumber(useRecent ? recent.reliability : t.reliability);
    const total = toNumber(useRecent ? recent.total_p50_s : t.total_p50_s);
    const tps = toNumber(useRecent ? recent.tokens_per_s : t.tokens_per_s);
    const p95 = toNumber(useRecent ? recent.ttft_p95_s : t.ttft_p95_s);
    const existing = rowsById.get(id) || {
      id,
      provider: providerOf(id),
      score: null,
      seconds: null,
      quality: null,
      qualityWhen: '',
      qualitySource: '',
      qualityFresh: null,
      detail: '',
      when: '',
      source: 'traffic',
    };
    if (reliability != null) existing.score = reliability;
    if (total != null) existing.seconds = total;
    const parts = [];
    if (samples != null) parts.push(`${samples} samples`);
    if (useRecent) parts.push(`last ${recentSamples}`);
    if (existing.quality != null) parts.push(`quality ${existing.quality.toFixed(2)}`);
    if (tps != null) parts.push(`${tps.toFixed(1)} tok/s`);
    if (p95 != null) parts.push(`p95 ${p95.toFixed(2)}s`);
    existing.detail = parts.join(', ');
    existing.tokensPerS = tps;
    if (existing.source === 'bench' || existing.source === 'ranking' || existing.source === 'bench+ranking') {
      existing.source += '+traffic';
    } else {
      existing.source = 'traffic';
    }
    rowsById.set(id, existing);
  }

  for (const row of rowsById.values()) {
    row.qualityStale = row.quality != null && row.qualityFresh === false;
  }

  const rows = Array.from(rowsById.values()).sort((a, b) => {
    const sa = a.quality != null ? a.quality : a.score == null ? -1 : a.score;
    const sb = b.quality != null ? b.quality : b.score == null ? -1 : b.score;
    if (sb !== sa) return sb - sa;
    return a.id.localeCompare(b.id);
  });

  const errors = [];
  const bancoWarning = cacheWarning('banco', banco.error);
  const rankingWarning = cacheWarning('ranking', ranking.error);
  if (bancoWarning) errors.push(bancoWarning);
  if (rankingWarning) errors.push(rankingWarning);
  return {
    rows,
    error: errors.length ? errors.join('; ') : '',
    live: {
      models: trafficModels.length,
      error: typeof traffic?.error === 'string' ? traffic.error : '',
    },
  };
}

export function readProviders(statoPath, sondaPath, liveIds, nowMs = Date.now()) {
  const stato = readJsonFile(statoPath);
  const sonda = readJsonFile(sondaPath);
  const statoModels = asObject(asObject(stato.data).modelli);
  const sondaModels = asObject(asObject(sonda.data).modelli);
  const liveSet = new Set(Array.isArray(liveIds) ? liveIds.map(String) : []);

  const ids = new Set([...Object.keys(statoModels), ...Object.keys(sondaModels), ...liveSet]);
  const rows = [];
  for (const id of ids) {
    const st = asObject(statoModels[id]);
    const so = asObject(sondaModels[id]);
    const resumeAt = typeof st.ripartiAlle === 'string' ? st.ripartiAlle : null;
    rows.push({
      id,
      provider: providerOf(id),
      quotaFinita: st.quotaFinita === true,
      resumeAt,
      minutesLeft: minutesLeftFrom(resumeAt, nowMs),
      lastReason: shortReason(st.ultimoMotivo),
      attempts: toNumber(st.tentativi) ?? 0,
      ok: toNumber(st.riusciti) ?? 0,
      probeOk: typeof so.ok === 'boolean' ? so.ok : null,
      probeError: shortReason(so.errore),
      live: liveSet.has(id),
    });
  }
  rows.sort((a, b) => {
    if (a.provider !== b.provider) return a.provider.localeCompare(b.provider);
    return a.id.localeCompare(b.id);
  });

  const byProvider = new Map();
  for (const row of rows) {
    const p = byProvider.get(row.provider) || { name: row.provider, models: 0, exhausted: 0, alive: 0 };
    p.models += 1;
    if (row.quotaFinita) p.exhausted += 1;
    const isAlive = row.live || row.probeOk === true || (row.ok > 0 && !row.quotaFinita);
    if (isAlive) p.alive += 1;
    byProvider.set(row.provider, p);
  }

  const errors = [];
  const statoWarning = cacheWarning('stato', stato.error);
  const sondaWarning = cacheWarning('sonda', sonda.error);
  if (statoWarning) errors.push(statoWarning);
  if (sondaWarning) errors.push(sondaWarning);
  return {
    rows,
    providers: Array.from(byProvider.values()).sort((a, b) => a.name.localeCompare(b.name)),
    error: errors.length ? errors.join('; ') : '',
  };
}

function isMarkdownFile(name) {
  return typeof name === 'string' && name.toLowerCase().endsWith('.md');
}

function collectSources(paths) {
  const out = [];
  for (const p of Array.isArray(paths) ? paths : []) {
    if (!p || typeof p !== 'string') continue;
    try {
      const st = statSync(p);
      if (st.isFile() && isMarkdownFile(p)) {
        out.push(p);
      } else if (st.isDirectory()) {
        const names = readdirSync(p).filter(isMarkdownFile).sort();
        for (const name of names) out.push(join(p, name));
      }
    } catch {
      // ignore missing source
    }
  }
  return out;
}

function lineMatchesQuery(line, words) {
  if (words.length === 0) return true;
  const lower = line.toLowerCase();
  return words.every((w) => lower.includes(w));
}

export function readBrain(paths, query, now = new Date()) {
  const words = String(query || '')
    .toLowerCase()
    .split(/\s+/)
    .map((w) => w.trim())
    .filter(Boolean);
  const sources = collectSources(paths);
  const result = [];
  let total = 0;

  for (const source of sources) {
    let raw = '';
    let mtime = null;
    try {
      raw = readFileSync(source, 'utf-8');
      mtime = statSync(source).mtime.toISOString();
    } catch (err) {
      result.push({
        source,
        title: basename(source),
        updated: mtime,
        error: String(err && err.message ? err.message : err).slice(0, 120),
        lines: [],
      });
      continue;
    }

    const allLines = raw.split(/\r?\n/);
    const picked = [];
    if (words.length === 0) {
      for (let i = 0; i < allLines.length; i += 1) {
        const text = allLines[i].trimEnd();
        const trimmed = text.trim();
        if (!trimmed) continue;
        if (trimmed.startsWith('- ') || trimmed.startsWith('## ')) {
          picked.push({ n: i + 1, text: text.slice(0, 500) });
        }
      }
      // keep most recent (last) 40
      const tail = picked.slice(-40);
      picked.length = 0;
      picked.push(...tail);
    } else {
      for (let i = 0; i < allLines.length; i += 1) {
        const text = allLines[i].trimEnd();
        if (!text.trim()) continue;
        if (lineMatchesQuery(text, words)) {
          picked.push({ n: i + 1, text: text.slice(0, 500) });
        }
      }
    }

    const remaining = Math.max(0, 200 - total);
    const lines = picked.slice(0, remaining);
    total += lines.length;

    result.push({
      source,
      title: basename(source),
      updated: mtime || (now instanceof Date ? now.toISOString() : String(now)),
      lines,
    });
    if (total >= 200) break;
  }

  return { sources: result, total, query: String(query || '') };
}

export async function fetchLiveIds(fetchFn = fetch, url = 'http://127.0.0.1:1919/v1/models') {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 2000);
  try {
    const res = await fetchFn(url, { signal: controller.signal });
    if (!res || !res.ok) return [];
    const body = await res.json();
    const data = Array.isArray(body?.data) ? body.data : [];
    const ids = [];
    for (const item of data) {
      if (item && typeof item.id === 'string') ids.push(item.id);
    }
    return ids;
  } catch {
    return [];
  } finally {
    clearTimeout(timer);
  }
}

// `GET /ops/traffic` needs the control token; it is read from the private config
// file and only sent on loopback. Errors never echo it.
export async function fetchTraffic(
  fetchFn = fetch,
  url = 'http://127.0.0.1:1919/ops/traffic',
  tokenPath = '',
) {
  let token = '';
  if (tokenPath) {
    try {
      token = readFileSync(tokenPath, 'utf-8').trim();
    } catch {
      token = '';
    }
  }
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 2000);
  try {
    const headers = token ? { 'x-openvidia-token': token } : {};
    const res = await fetchFn(url, { signal: controller.signal, headers });
    if (!res || !res.ok) {
      return { models: [], error: `traffic HTTP ${res ? res.status : 'no response'}` };
    }
    const body = await res.json();
    const models = Array.isArray(body?.models) ? body.models : [];
    return { models, error: '' };
  } catch {
    return { models: [], error: 'traffic unavailable' };
  } finally {
    clearTimeout(timer);
  }
}
