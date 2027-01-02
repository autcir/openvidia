// Tests for scripts/check-skills.mjs: one good fixture and two bad ones, each
// written to its own temporary directory, each run through the real CLI.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const script = join(dirname(fileURLToPath(import.meta.url)), 'check-skills.mjs');

const GOOD_SKILL = `---
name: good-skill
description: >-
  A skill that does one thing.
  Use when a test needs a frontmatter that follows the spec.
license: MIT
metadata:
  author: test
  tags: [test]
---

# Good skill

Body text.
`;

function fixture(files) {
  const root = mkdtempSync(join(tmpdir(), 'check-skills-'));
  for (const [path, content] of Object.entries(files)) {
    const target = join(root, path);
    mkdirSync(dirname(target), { recursive: true });
    writeFileSync(target, content);
  }
  return root;
}

function run(root) {
  const result = spawnSync(process.execPath, [script, root], { encoding: 'utf8' });
  return { status: result.status, out: result.stdout, err: result.stderr };
}

function marketplace(source) {
  return JSON.stringify(
    {
      name: 'fixtures',
      owner: { name: 'test', url: 'https://example.invalid' },
      metadata: { description: 'fixtures', version: '1.0.0' },
      plugins: [{ name: 'good-plugin', source, description: 'a plugin' }],
    },
    null,
    2,
  );
}

test('a skill that follows the spec passes', () => {
  const root = fixture({
    '.claude-plugin/marketplace.json': marketplace('./plugins/good'),
    'plugins/good/skills/good-skill/SKILL.md': GOOD_SKILL,
  });
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.err);
    assert.equal(result.err.trim(), '');
    assert.match(result.out, /^ok: 1 SKILL\.md files/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a wrong name, no description and an empty body are reported', () => {
  const root = fixture({
    '.claude-plugin/marketplace.json': marketplace('./plugins/good'),
    'plugins/good/skills/good-skill/SKILL.md': '---\nname: Wrong_Name\n---\n',
  });
  try {
    const result = run(root);
    assert.equal(result.status, 1);
    assert.match(result.err, /name "Wrong_Name" must use only lowercase letters, digits and hyphens/);
    assert.match(result.err, /frontmatter has no description/);
    assert.match(result.err, /the body after the frontmatter is empty/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a long description, a name that differs from the folder and a missing source are reported', () => {
  const root = fixture({
    '.claude-plugin/marketplace.json': marketplace('./plugins/absent'),
    'plugins/good/skills/good-skill/SKILL.md': `---\nname: other-skill\ndescription: ${'x'.repeat(1030)}\n---\n\nBody.\n`,
  });
  try {
    const result = run(root);
    assert.equal(result.status, 1);
    assert.match(result.err, /name "other-skill" must equal the folder name "good-skill"/);
    assert.match(result.err, /description is 1030 characters, the maximum is 1024/);
    assert.match(result.err, /source \.\/plugins\/absent does not exist/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// Antigravity reads `plugin.json` at the root, Claude Code and Codex read
// `.claude-plugin/plugin.json`. A field that only reaches one of them is lost on the
// other host, which is how the TeamSwarm Board manifest drifted apart.
test('a plugin whose two manifests disagree is reported', () => {
  const manifest = JSON.stringify({ name: 'good-plugin', skills: ['./skills/'] }, null, 2);
  const drifted = JSON.stringify({ name: 'good-plugin' }, null, 2);
  const root = fixture({
    '.claude-plugin/marketplace.json': marketplace('./plugins/good'),
    'plugins/good/plugin.json': manifest,
    'plugins/good/.claude-plugin/plugin.json': drifted,
    'plugins/good/skills/good-skill/SKILL.md': GOOD_SKILL,
  });
  try {
    const result = run(root);
    assert.equal(result.status, 1);
    assert.match(result.err, /the two plugin manifests disagree/);
    assert.match(result.err, /only in plugin\.json: skills/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a plugin with only the Claude Code manifest is not reported', () => {
  const manifest = JSON.stringify({ name: 'good-plugin', skills: ['./skills/'] }, null, 2);
  const root = fixture({
    '.claude-plugin/marketplace.json': marketplace('./plugins/good'),
    'plugins/good/.claude-plugin/plugin.json': manifest,
    'plugins/good/skills/good-skill/SKILL.md': GOOD_SKILL,
  });
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.err);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('a root manifest without the Claude Code one is reported', () => {
  const manifest = JSON.stringify({ name: 'good-plugin', skills: ['./skills/'] }, null, 2);
  const root = fixture({
    '.claude-plugin/marketplace.json': marketplace('./plugins/good'),
    'plugins/good/plugin.json': manifest,
    'plugins/good/skills/good-skill/SKILL.md': GOOD_SKILL,
  });
  try {
    const result = run(root);
    assert.equal(result.status, 1);
    assert.match(result.err, /plugin\.json exists, \.claude-plugin\/plugin\.json is missing/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
