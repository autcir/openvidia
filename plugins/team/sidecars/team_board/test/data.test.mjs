import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { readBench, readProviders, readBrain, fetchLiveIds, fetchTraffic } from '../lib/data.mjs';

function withTemp(fn) {
  const dir = mkdtempSync(join(tmpdir(), 'team-data-'));
  try {
    return fn(dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test('readBench merges banco and ranking, sorts by quality desc', () => {
  withTemp((dir) => {
    const banco = join(dir, 'banco.json');
    const ranking = join(dir, 'ranking.json');
    writeFileSync(banco, JSON.stringify({
      modelli: {
        'openvidia/a/model-a': { punteggio: 0.5, secondi: 10, dettaglio: { euro: '1/2' }, quando: '2026-01-01T00:00:00Z' },
        'openvidia/b/model-b': { punteggio: 0.9, secondi: 5, dettaglio: { euro: '2/2' }, quando: '2026-01-02T00:00:00Z' },
      },
    }));
    writeFileSync(ranking, JSON.stringify({
      generated_at: '2026-01-03T00:00:00Z',
      ranking: [
        { opencode: 'openvidia/c/model-c', score: 0.7, avg_seconds: 3, bench: 0.7, review: null, probe: 'ok' },
        { opencode: 'openvidia/b/model-b', score: 0.1, avg_seconds: 99 },
      ],
    }));

    const res = readBench(banco, ranking);
    assert.equal(res.error, '');
    assert.equal(res.rows.length, 3);
    // The openvidia/ prefix is dropped so bench and live traffic share a row.
    assert.deepEqual(res.rows.map((r) => r.id), [
      'b/model-b',
      'c/model-c',
      'a/model-a',
    ]);
    assert.equal(res.rows[0].score, null); // no live traffic yet
    assert.equal(res.rows[0].quality, 0.9); // banco wins
    assert.equal(res.rows[0].quality, 0.9);
    assert.equal(res.rows[0].provider, 'b');
    assert.equal(res.rows[0].source, 'bench+ranking');
    assert.equal(res.rows[1].seconds, 3);
    assert.equal(res.rows[1].qualitySource, 'ranking');
    assert.match(res.rows[1].detail, /bench=0.7/);
  });
});

test('readBench ignores cached models from other providers', () => {
  withTemp((dir) => {
    const banco = join(dir, 'banco.json');
    const ranking = join(dir, 'ranking.json');
    writeFileSync(banco, JSON.stringify({
      modelli: {
        'openvidia/nvidia/served': { punteggio: 0.8, secondi: 20 },
        'experiential/gpt-6-luna:free': { punteggio: 1, secondi: 500 },
      },
    }));
    writeFileSync(ranking, JSON.stringify({
      generated_at: '2026-12-12T01:00:00Z',
      ranking: [
        { opencode: 'openvidia/nvidia/served', score: 0.7 },
        { opencode: 'opencode/free-model', score: 0.95 },
      ],
    }));
    const res = readBench(banco, ranking);
    assert.deepEqual(res.rows.map((r) => r.id), ['nvidia/served']);
    assert.equal(res.rows[0].quality, 0.8);
    assert.equal(res.rows[0].qualitySource, 'bench');
  });
});

test('readBench joins an openvidia bench row with its served traffic row', () => {
  withTemp((dir) => {
    const banco = join(dir, 'banco.json');
    writeFileSync(banco, JSON.stringify({
      modelli: {
        'openvidia/nvidia/model-a': { punteggio: 0.82, secondi: 40, quando: '2026-12-10T07:00:00Z' },
      },
    }));
    const traffic = {
      order_min_samples: 5,
      models: [{
        model: 'nvidia/model-a',
        samples: 30,
        reliability: 0.97,
        total_p50_s: 2.4,
        tokens_per_s: 30,
        ttft_p95_s: 1.1,
        recent: { samples: 20, reliability: 1, total_p50_s: 2, tokens_per_s: 35, ttft_p95_s: 0.9 },
      }],
    };
    const now = Date.parse('2026-12-12T07:00:00Z');
    const res = readBench(banco, join(dir, 'none.json'), traffic, now);
    assert.equal(res.rows.length, 1);
    const row = res.rows[0];
    assert.equal(row.id, 'nvidia/model-a');
    assert.equal(row.quality, 0.82);
    assert.equal(row.qualityStale, true);
    assert.equal(row.score, 1);
    assert.equal(row.seconds, 2);
    assert.equal(row.tokensPerS, 35);
    assert.equal(row.source, 'bench+traffic');
    assert.match(row.detail, /quality 0\.82/);
  });
});

test('readBench handles missing and corrupt files', () => {
  withTemp((dir) => {
    const missing = join(dir, 'nope.json');
    const corrupt = join(dir, 'bad.json');
    writeFileSync(corrupt, '{not json');

    // A missing bench cache is normal: the live traffic fills the tab.
    const missingRes = readBench(missing, missing);
    assert.equal(missingRes.rows.length, 0);
    assert.equal(missingRes.error, '');

    const corruptRes = readBench(corrupt, corrupt);
    assert.equal(corruptRes.rows.length, 0);
    assert.match(corruptRes.error, /banco:/);
  });
});

test('readBench prefers the recent traffic window once it has enough samples', () => {
  withTemp((dir) => {
    const missing = join(dir, 'none.json');
    const traffic = {
      order_min_samples: 5,
      models: [{
        model: 'nvidia/fast',
        samples: 200,
        reliability: 0.5,
        total_p50_s: 12,
        tokens_per_s: 2,
        ttft_p95_s: 9,
        recent: { samples: 20, reliability: 1, total_p50_s: 3, tokens_per_s: 30, ttft_p95_s: 1.2 },
      }],
    };
    const res = readBench(missing, missing, traffic);
    assert.equal(res.error, '');
    assert.equal(res.rows.length, 1);
    assert.equal(res.rows[0].score, 1);
    assert.equal(res.rows[0].seconds, 3);
    assert.equal(res.rows[0].tokensPerS, 30);
    assert.match(res.rows[0].detail, /200 samples, last 20/);

    // Below the routing minimum the full window still wins.
    const full = readBench(missing, missing, {
      order_min_samples: 5,
      models: [{
        model: 'nvidia/fast',
        samples: 3,
        reliability: 0.9,
        total_p50_s: 7,
        tokens_per_s: 5,
        ttft_p95_s: 4,
        recent: { samples: 3, reliability: 0.9, total_p50_s: 7, tokens_per_s: 5, ttft_p95_s: 4 },
      }],
    });
    assert.equal(full.rows[0].seconds, 7);
    assert.doesNotMatch(full.rows[0].detail, /last 3/);
  });
});

test('readProviders strips ANSI/box chars, computes minutesLeft, marks live', () => {
  const now = Date.parse('2026-12-10T12:00:00Z');
  withTemp((dir) => {
    const stato = join(dir, 'stato.json');
    const sonda = join(dir, 'sonda.json');
    writeFileSync(stato, JSON.stringify({
      modelli: {
        'openvidia/nvidia/model-a': {
          tentativi: 3,
          riusciti: 1,
          quotaFinita: true,
          ripartiAlle: '2026-12-10T12:30:00Z',
          ultimoMotivo: '\u001b[31m┃  Rate limit hit  ┃\u001b[0m',
          errori: 2,
          minuti: 0,
        },
        'orcarouter/deepseek/model-b': {
          tentativi: 1,
          riusciti: 0,
          quotaFinita: false,
          ripartiAlle: null,
          ultimoMotivo: 'plain error',
          errori: 1,
          minuti: 0,
        },
      },
    }));
    writeFileSync(sonda, JSON.stringify({
      modelli: {
        'openvidia/nvidia/model-a': { ok: false, errore: 'bad', quando: '2026-12-10T00:00:00Z' },
        'orcarouter/deepseek/model-b': { ok: true, errore: '', quando: '2026-12-10T00:00:00Z' },
      },
    }));

    const res = readProviders(stato, sonda, ['openvidia/nvidia/model-a'], now);
    assert.equal(res.error, '');
    assert.equal(res.rows.length, 2);
    const a = res.rows.find((r) => r.id === 'openvidia/nvidia/model-a');
    const b = res.rows.find((r) => r.id === 'orcarouter/deepseek/model-b');
    assert.equal(a.quotaFinita, true);
    assert.equal(a.minutesLeft, 30);
    assert.equal(a.live, true);
    assert.equal(a.lastReason, 'Rate limit hit');
    assert.doesNotMatch(a.lastReason, /[\u2500-\u257F]/);
    assert.doesNotMatch(a.lastReason, /\u001b/);
    assert.equal(b.probeOk, true);
    assert.equal(b.provider, 'orcarouter');

    const summary = res.providers.find((p) => p.name === 'openvidia');
    assert.equal(summary.models, 1);
    assert.equal(summary.exhausted, 1);
  });
});

test('readProviders minutesLeft never negative and missing files are safe', () => {
  const now = Date.parse('2026-12-10T12:00:00Z');
  withTemp((dir) => {
    const stato = join(dir, 'stato.json');
    writeFileSync(stato, JSON.stringify({
      modelli: {
        'p/m': { quotaFinita: true, ripartiAlle: '2026-12-10T11:00:00Z', ultimoMotivo: '' },
      },
    }));
    const res = readProviders(stato, join(dir, 'missing.json'), [], now);
    assert.equal(res.rows[0].minutesLeft, 0);
    assert.equal(res.error, '');

    const missing = readProviders(join(dir, 'no1.json'), join(dir, 'no2.json'), [], now);
    assert.deepEqual(missing.rows, []);
    assert.equal(missing.error, '');
  });
});

test('readBrain matches two words, caps lines, and handles missing source', () => {
  withTemp((dir) => {
    const md = join(dir, 'notes.md');
    const lines = ['# Title', ''];
    for (let i = 0; i < 250; i += 1) {
      lines.push(`- entry ${i} alpha beta`);
    }
    lines.push('- entry special gamma delta');
    lines.push('- entry gamma only');
    writeFileSync(md, lines.join('\n'));

    const all = readBrain([md], '', new Date('2026-01-01T00:00:00Z'));
    assert.equal(all.sources.length, 1);
    assert.ok(all.total <= 200);
    assert.equal(all.sources[0].lines.length, 40); // most recent 40 bullet/heading lines
    // Should be from the tail of the file (late entries), not the beginning.
    assert.match(all.sources[0].lines[0].text, /entry \d+ alpha beta/);
    assert.match(all.sources[0].lines[39].text, /entry gamma only/);

    const filtered = readBrain([md], 'gamma delta', new Date('2026-01-01T00:00:00Z'));
    assert.equal(filtered.total, 1);
    assert.match(filtered.sources[0].lines[0].text, /special gamma delta/);

    const missing = readBrain([join(dir, 'missing.md')], 'x', new Date('2026-01-01T00:00:00Z'));
    // missing file is ignored by collectSources, so no source entry; verify no throw
    assert.equal(missing.sources.length, 0);
    assert.equal(missing.total, 0);
  });
});

test('readBrain ignores missing paths but reads existing directory md files', () => {
  withTemp((dir) => {
    const a = join(dir, 'a.md');
    const b = join(dir, 'b.txt');
    writeFileSync(a, '## Hello\n- world\n');
    writeFileSync(b, '- ignore\n');
    const res = readBrain([dir, join(dir, 'nope')], 'hello', new Date('2026-01-01T00:00:00Z'));
    assert.equal(res.sources.length, 1);
    assert.equal(res.sources[0].lines.length, 1);
    assert.match(res.sources[0].lines[0].text, /Hello/);
  });
});

test('readBench live traffic wins over cached scores and adds tokens/s', () => {
  withTemp((dir) => {
    const banco = join(dir, 'banco.json');
    const ranking = join(dir, 'ranking.json');
    writeFileSync(banco, JSON.stringify({
      modelli: { 'nvidia/model-a': { punteggio: 0.9, secondi: 30, quando: '2026-12-01T00:00:00Z' } },
    }));
    writeFileSync(ranking, JSON.stringify({ ranking: [] }));

    const res = readBench(banco, ranking, {
      models: [
        { model: 'nvidia/model-a', samples: 12, reliability: 0.75, total_p50_s: 1.2, tokens_per_s: 21.4, ttft_p95_s: 0.8 },
        { model: 'vendor/model-b', samples: 6, reliability: 1, total_p50_s: 0.9, tokens_per_s: 30, ttft_p95_s: null },
      ],
      error: '',
    });
    assert.equal(res.rows.length, 2);
    const a = res.rows.find((r) => r.id === 'nvidia/model-a');
    assert.equal(a.score, 0.75);
    assert.equal(a.seconds, 1.2);
    assert.equal(a.tokensPerS, 21.4);
    assert.match(a.detail, /12 samples/);
    assert.match(a.detail, /21\.4 tok\/s/);
    assert.equal(a.quality, 0.9);
    assert.equal(a.source, 'bench+traffic');
    const b = res.rows.find((r) => r.id === 'vendor/model-b');
    assert.equal(b.score, 1);
    assert.equal(b.when, '');
    assert.equal(res.live.models, 2);
    assert.equal(res.live.error, '');
  });
});

test('a missing traffic endpoint leaves cached rows untouched', () => {
  withTemp((dir) => {
    const banco = join(dir, 'banco.json');
    writeFileSync(banco, JSON.stringify({ modelli: { 'openvidia/nvidia/model-a': { punteggio: 0.9, secondi: 30 } } }));
    const res = readBench(banco, join(dir, 'none.json'), { models: [], error: 'traffic HTTP 401' });
    assert.equal(res.rows.length, 1);
    assert.equal(res.rows[0].quality, 0.9);
    assert.equal(res.live.models, 0);
    assert.equal(res.live.error, 'traffic HTTP 401');
  });
});

test('fetchTraffic sends the control token and never leaks it in errors', async () => {
  withTemp((dir) => {
    const tokenPath = join(dir, 'control_token');
    writeFileSync(tokenPath, 'secret-token-value\n');
    const seen = [];
    const okFetch = async (url, opts) => {
      seen.push(opts.headers['x-openvidia-token']);
      return { ok: true, json: async () => ({ models: [{ model: 'a/b', samples: 5 }] }) };
    };
    return fetchTraffic(okFetch, 'http://127.0.0.1:1919/ops/traffic', tokenPath).then((out) => {
      assert.deepEqual(seen, ['secret-token-value']);
      assert.equal(out.models.length, 1);
      assert.equal(out.error, '');

      const badFetch = async () => ({ ok: false, status: 401 });
      return fetchTraffic(badFetch, 'http://127.0.0.1:1919/ops/traffic', tokenPath).then((failed) => {
        assert.equal(failed.models.length, 0);
        assert.match(failed.error, /401/);
        assert.doesNotMatch(failed.error, /secret-token-value/);
      });
    });
  });
});

test('fetchLiveIds returns [] on failure and ids on success', async () => {
  const okFetch = async () => ({
    ok: true,
    json: async () => ({ data: [{ id: 'm1' }, { id: 'm2' }, { nope: true }] }),
  });
  const badFetch = async () => { throw new Error('boom'); };
  const notOk = async () => ({ ok: false });

  const ids = await fetchLiveIds(okFetch, 'http://example.test/v1/models');
  assert.deepEqual(ids, ['m1', 'm2']);
  assert.deepEqual(await fetchLiveIds(badFetch, 'http://example.test/v1/models'), []);
  assert.deepEqual(await fetchLiveIds(notOk, 'http://example.test/v1/models'), []);
});
