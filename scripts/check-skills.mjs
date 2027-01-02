#!/usr/bin/env node
// Checks the Agent Skills spec (agentskills.io) for this repository:
// every **/SKILL.md under plugins/ and every plugin source listed in
// .claude-plugin/marketplace.json.
//
// Usage: node scripts/check-skills.mjs [root]
// Prints one line per problem and exits 1 when there is any problem.

import { readFileSync, readdirSync, statSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const NAME_PATTERN = /^[a-z0-9-]+$/;
const NAME_MAX = 64;
const DESCRIPTION_MAX = 1024;

function stripQuotes(value) {
  const text = value.trim();
  if (text.length >= 2) {
    const first = text[0];
    const last = text[text.length - 1];
    if ((first === '"' && last === '"') || (first === "'" && last === "'")) {
      return text.slice(1, -1);
    }
  }
  return text;
}

function fold(lines) {
  return lines
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
    .join(' ')
    .replace(/\s+/g, ' ')
    .trim();
}

/**
 * Reads the YAML frontmatter of a SKILL.md. Only the shapes the spec needs are
 * understood: plain and quoted scalars, folded and literal block scalars, and
 * nested mappings. No dependency, no full YAML.
 */
export function parseFrontmatter(text) {
  const lines = text.replace(/\r\n?/g, '\n').split('\n');
  if ((lines[0] ?? '').trim() !== '---') {
    return { error: 'missing frontmatter: the file must start with ---' };
  }
  let end = -1;
  for (let index = 1; index < lines.length; index += 1) {
    if (lines[index].trim() === '---') {
      end = index;
      break;
    }
  }
  if (end === -1) {
    return { error: 'frontmatter is not closed with ---' };
  }

  const head = lines.slice(1, end);
  const body = lines.slice(end + 1).join('\n');
  const fields = {};
  let index = 0;
  while (index < head.length) {
    const line = head[index];
    index += 1;
    if (line.trim() === '' || line.trim().startsWith('#')) continue;
    if (/^\s/.test(line)) continue;
    const match = /^([A-Za-z0-9_.-]+):(.*)$/.exec(line);
    if (!match) {
      return { error: `frontmatter line is not "key: value": ${line.trim()}` };
    }
    const key = match[1];
    const value = match[2].replace(/\s+$/, '');
    const continuation = [];
    while (index < head.length && (head[index].trim() === '' || /^\s/.test(head[index]))) {
      continuation.push(head[index]);
      index += 1;
    }

    if (value === '') {
      fields[key] = {
        kind: 'nested',
        lines: continuation.map((entry) => entry.trim()).filter((entry) => entry.length > 0),
      };
    } else if (/^[>|][+-]?$/.test(value)) {
      fields[key] = {
        kind: 'scalar',
        value: value.startsWith('>') ? fold(continuation) : continuation.join('\n').trim(),
      };
    } else if (/^["']/.test(value)) {
      fields[key] = { kind: 'scalar', value: stripQuotes(value) };
    } else {
      const extra = continuation.map((entry) => entry.trim()).filter((entry) => entry.length > 0);
      fields[key] = { kind: 'scalar', value: fold([value, ...extra]) };
    }
  }

  return { fields, body };
}

function scalarOf(fields, key) {
  const field = fields[key];
  if (!field) return null;
  return field.kind === 'scalar' ? field.value : null;
}

function skillFiles(directory, found) {
  let entries;
  try {
    entries = readdirSync(directory, { withFileTypes: true });
  } catch {
    return found;
  }
  entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  for (const entry of entries) {
    const full = join(directory, entry.name);
    if (entry.isDirectory()) {
      skillFiles(full, found);
    } else if (entry.isFile() && entry.name === 'SKILL.md') {
      found.push(full);
    }
  }
  return found;
}

function checkSkill(file, root) {
  const relative = file.slice(root.length + 1);
  let text;
  try {
    text = readFileSync(file, 'utf8');
  } catch (error) {
    return [`${relative}: cannot be read (${error.message})`];
  }
  const parsed = parseFrontmatter(text);
  if (parsed.error) return [`${relative}: ${parsed.error}`];

  const problems = [];
  const folder = basename(dirname(file));
  const name = scalarOf(parsed.fields, 'name');
  const description = scalarOf(parsed.fields, 'description');

  if (!name) {
    problems.push(`${relative}: frontmatter has no name`);
  } else if (!NAME_PATTERN.test(name)) {
    problems.push(`${relative}: name "${name}" must use only lowercase letters, digits and hyphens`);
  } else {
    if (name.length > NAME_MAX) {
      problems.push(`${relative}: name "${name}" is ${name.length} characters, the maximum is ${NAME_MAX}`);
    }
    if (name !== folder) {
      problems.push(`${relative}: name "${name}" must equal the folder name "${folder}"`);
    }
  }

  if (!description) {
    problems.push(`${relative}: frontmatter has no description`);
  } else if (description.length > DESCRIPTION_MAX) {
    problems.push(
      `${relative}: description is ${description.length} characters, the maximum is ${DESCRIPTION_MAX}`,
    );
  }

  if (parsed.body.trim() === '') {
    problems.push(`${relative}: the body after the frontmatter is empty`);
  }

  return problems;
}

function checkMarketplace(root) {
  const relative = '.claude-plugin/marketplace.json';
  const file = join(root, relative);
  let stat;
  try {
    stat = statSync(file);
  } catch {
    return [`${relative}: missing, the marketplace index is required`];
  }
  if (!stat.isFile()) return [`${relative}: is not a file`];

  let index;
  try {
    index = JSON.parse(readFileSync(file, 'utf8'));
  } catch (error) {
    return [`${relative}: invalid JSON (${error.message})`];
  }

  const problems = [];
  if (typeof index.name !== 'string' || index.name.trim() === '') {
    problems.push(`${relative}: no marketplace name`);
  }
  if (!index.owner || typeof index.owner !== 'object') {
    problems.push(`${relative}: no owner`);
  }
  if (!Array.isArray(index.plugins)) {
    problems.push(`${relative}: no plugins array`);
    return problems;
  }

  index.plugins.forEach((plugin, position) => {
    const label = `${relative}: plugins[${position}]`;
    if (!plugin || typeof plugin !== 'object') {
      problems.push(`${label} is not an object`);
      return;
    }
    if (typeof plugin.name !== 'string' || plugin.name.trim() === '') {
      problems.push(`${label} has no name`);
    }
    if (typeof plugin.source !== 'string' || plugin.source.trim() === '') {
      problems.push(`${label} has no source`);
      return;
    }
    const target = resolve(root, plugin.source);
    let found = null;
    try {
      found = statSync(target);
    } catch {
      found = null;
    }
    if (!found || !(found.isDirectory() || found.isFile())) {
      problems.push(`${label} source ${plugin.source} does not exist`);
      return;
    }
    problems.push(...checkManifestsAgree(target));
  });

  return problems;
}

/**
 * Every host reads a different manifest: Antigravity reads `plugin.json` at the
 * plugin root, Claude Code and Codex read `.claude-plugin/plugin.json`. A plugin
 * with only the second one is fine (both of those hosts find it). A plugin with
 * a root manifest, as the one Antigravity installs, must keep both and say the
 * same thing: otherwise a field added to one is silently lost on the other host,
 * which is exactly how the TeamSwarm Board manifest drifted.
 */
function checkManifestsAgree(pluginRoot) {
  const root_ = join(pluginRoot, 'plugin.json');
  const dot = join(pluginRoot, '.claude-plugin/plugin.json');
  const exists = (file) => {
    try {
      statSync(file);
      return true;
    } catch {
      return false;
    }
  };
  if (!exists(root_)) return [];
  if (!exists(dot)) {
    return [`${pluginRoot}: plugin.json exists, .claude-plugin/plugin.json is missing`];
  }
  const read = (file, label) => {
    try {
      return JSON.parse(readFileSync(file, 'utf8'));
    } catch (error) {
      return `${label}: invalid JSON (${error.message})`;
    }
  };
  const a = read(root_, 'plugin.json');
  const b = read(dot, '.claude-plugin/plugin.json');
  if (typeof a === 'string') return [a];
  if (typeof b === 'string') return [b];
  const key = (value) => JSON.stringify(value, Object.keys(value).sort());
  if (key(a) === key(b)) return [];
  const onlyA = Object.keys(a).filter((k) => !(k in b));
  const onlyB = Object.keys(b).filter((k) => !(k in a));
  const differs = Object.keys(a).filter((k) => k in b && key(a[k]) !== key(b[k]));
  const detail = [
    onlyA.length ? `only in plugin.json: ${onlyA.join(', ')}` : '',
    onlyB.length ? `only in .claude-plugin/plugin.json: ${onlyB.join(', ')}` : '',
    differs.length ? `different values: ${differs.join(', ')}` : '',
  ]
    .filter(Boolean)
    .join('; ');
  return [`${pluginRoot}: the two plugin manifests disagree (${detail})`];
}

/**
 * Checks a tree that has plugins/ and .claude-plugin/marketplace.json.
 * Returns the problems found, each one a printable line.
 */
export function checkTree(root) {
  const base = resolve(root);
  const plugins = join(base, 'plugins');
  let stat = null;
  try {
    stat = statSync(plugins);
  } catch {
    stat = null;
  }
  if (!stat || !stat.isDirectory()) {
    return { problems: ['plugins/: missing, nothing to check'], skills: 0 };
  }

  const files = skillFiles(plugins, []);
  const problems = [];
  if (files.length === 0) {
    problems.push('plugins/: no SKILL.md found');
  }
  for (const file of files) {
    problems.push(...checkSkill(file, base));
  }
  problems.push(...checkMarketplace(base));
  return { problems, skills: files.length };
}

function main() {
  const root = process.argv[2] ? resolve(process.argv[2]) : join(dirname(fileURLToPath(import.meta.url)), '..');
  const result = checkTree(root);
  for (const problem of result.problems) console.error(problem);
  if (result.problems.length > 0) {
    process.exitCode = 1;
    return;
  }
  console.log(`ok: ${result.skills} SKILL.md files and the marketplace sources of ${root}`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main();
}
