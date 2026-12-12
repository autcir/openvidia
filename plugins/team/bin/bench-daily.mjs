#!/usr/bin/env node
// Nightly quality bench on the models OpenVidia actually serves.
//
// The Team Bench tab and the dashboard read the files the bench writes:
//   ~/.cache/teamswarm/banco.json            quality on real coding tasks
//   ~/.cache/modelli-migliori-oggi.json      the daily ranking (written elsewhere)
//
// This job only picks the models from live traffic and calls the teamswarm
// bench. It never writes a score itself, and it never touches client config.
import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

const HOME = homedir();
const URL = process.env.OPENVIDIA_URL || 'http://127.0.0.1:1919';
const TEAMSWARM = process.env.TEAMSWARM_DIR || join(HOME, 'Projects', 'teamswarm');
const MAX_MODELS = Number(process.env.BENCH_MAX_MODELS || 8);
const TOKEN_PATH = join(HOME, '.config', 'openvidia', 'control_token');
const BANCO_PATH = join(HOME, '.cache', 'teamswarm', 'banco.json');

const log = (...args) => console.log(new Date().toISOString(), ...args);

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function waitForProxy(attempts = 10) {
  for (let i = 0; i < attempts; i += 1) {
    try {
      const res = await fetch(`${URL}/health`);
      if (res.ok) return;
    } catch {
      // The service may still be starting after a boot.
    }
    if (i < attempts - 1) await wait(30_000);
  }
  throw new Error(`proxy not ready at ${URL}`);
}

function controlToken() {
  try {
    return readFileSync(TOKEN_PATH, 'utf-8').trim();
  } catch {
    return '';
  }
}

function openvidiaModel(id) {
  return id.startsWith('openvidia/') ? id : `openvidia/${id}`;
}

async function liveModels() {
  const res = await fetch(`${URL}/ops/traffic`, {
    headers: { 'x-openvidia-token': controlToken() },
  });
  if (!res.ok) throw new Error(`traffic HTTP ${res.status}`);
  const data = await res.json();
  const models = Array.isArray(data.models) ? data.models : [];
  return models
    .filter((row) => typeof row.model === 'string' && row.model)
    .filter((row) => !/embed|rerank/i.test(row.model))
    .filter((row) => Number(row.samples) >= 5)
    .sort((a, b) => Number(b.samples) - Number(a.samples))
    .map((row) => openvidiaModel(row.model))
    .slice(0, MAX_MODELS);
}

function cachedModels() {
  try {
    const banco = JSON.parse(readFileSync(BANCO_PATH, 'utf-8'));
    return Object.keys(banco.modelli || {})
      .filter((model) => model.startsWith('openvidia/'))
      .slice(0, MAX_MODELS);
  } catch {
    return [];
  }
}

function runBench(models) {
  return new Promise((resolve, reject) => {
    log(`bench on ${models.length} models: ${models.join(', ')}`);
    const child = spawn(process.execPath, ['teamswarm.mjs', '--banco', '--forza', ...models], {
      cwd: TEAMSWARM,
      stdio: 'inherit',
      env: process.env,
    });
    const timer = setTimeout(() => {
      child.kill('SIGTERM');
      reject(new Error('bench timed out'));
    }, 3 * 60 * 60 * 1000);
    child.on('error', (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.on('exit', (code, signal) => {
      clearTimeout(timer);
      if (code === 0) resolve();
      else reject(new Error(`bench exited with ${code ?? signal}`));
    });
  });
}

try {
  await waitForProxy();
  let models = await liveModels();
  if (models.length === 0) {
    log('no live traffic, falling back to the models already in the bench');
    models = cachedModels();
  }
  if (models.length === 0) {
    log('no model to bench: nothing to do');
    process.exit(0);
  }
  if (process.env.BENCH_DRY_RUN) {
    log('dry run: ' + models.join(', '));
    process.exit(0);
  }
  await runBench(models);
  log('bench written to ' + BANCO_PATH);
} catch (error) {
  log('FAILED: ' + (error && error.message ? error.message : error));
  process.exit(1);
}
