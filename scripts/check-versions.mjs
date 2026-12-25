#!/usr/bin/env node
// One version, one place. The binary version lives in rust/Cargo.toml, the site
// reads it from NEXT_PUBLIC_RELEASE at build time, and site/package.json and the
// fallback in the page carry a copy so a local build still says something. This
// check fails when those copies drift, which is how the published install
// snippet stayed on 3.0.1 while the binary was 3.0.2.
//
// Usage: node scripts/check-versions.mjs [--root <path>]

import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const USAGE = 'usage: node scripts/check-versions.mjs [--root <path>]';

/** Reads the workspace version out of rust/Cargo.toml. */
export function cargoVersion(text) {
  const match = text.match(/\[workspace\.package\][^[]*?^version = "([^"]+)"/ms);
  return match ? match[1] : null;
}

/** Reads the version site/package.json declares. */
export function packageVersion(text) {
  try {
    return JSON.parse(text).version ?? null;
  } catch {
    return null;
  }
}

/** Reads the fallback the page uses when NEXT_PUBLIC_RELEASE is not set. */
export function pageFallback(text) {
  const match = text.match(/process\.env\.NEXT_PUBLIC_RELEASE\s*\|\|\s*'([^']+)'/);
  return match ? match[1] : null;
}

/**
 * Compares the three copies and returns one line per disagreement.
 * Missing values are reported too: a file that cannot be read is a drift.
 */
export function compare({ cargo, sitePackage, fallback }) {
  const problems = [];
  if (!cargo) problems.push('rust/Cargo.toml: no version under [workspace.package]');
  if (!sitePackage) problems.push('site/package.json: no version');
  if (!fallback) problems.push('site/app/page.tsx: no NEXT_PUBLIC_RELEASE fallback');
  if (problems.length === 0) {
    if (sitePackage !== cargo) {
      problems.push(`site/package.json is ${sitePackage}, rust/Cargo.toml is ${cargo}`);
    }
    if (fallback !== cargo) {
      problems.push(`site/app/page.tsx falls back to ${fallback}, rust/Cargo.toml is ${cargo}`);
    }
  }
  return problems;
}

/**
 * The oldest Rust we promise is the pinned one, because it is the one the checks
 * build with. The README said 1.89 long after a dependency had stopped reading it.
 */
export function compareRust({ cargo, toolchain, readme, page }) {
  const pinned = toolchain?.match(/^channel = "([^"]+)"/m)?.[1];
  if (!pinned) return ['rust/rust-toolchain.toml: no channel'];
  const copies = {
    'rust/Cargo.toml': cargo?.match(/^rust-version = "([^"]+)"/m)?.[1],
    'README.md badge': readme?.match(/badge\/Rust-([\d.]+)%2B/)?.[1],
    'README.md': readme?.match(/([\d.]+) or newer is required/)?.[1],
    'site/app/page.tsx': page?.match(/Rust ([\d.]+) or newer/)?.[1],
  };
  return Object.entries(copies)
    .filter(([, found]) => found !== pinned)
    .map(([where, found]) => `${where} asks for Rust ${found ?? 'nothing'}, the pinned one is ${pinned}`);
}

/** Runs the check against a checkout and returns the problems it found. */
export function inspect(root) {
  const read = (path) => {
    try {
      return readFileSync(join(root, path), 'utf8');
    } catch {
      return null;
    }
  };
  const cargo = read('rust/Cargo.toml');
  const pkg = read('site/package.json');
  const page = read('site/app/page.tsx');
  const rust = compareRust({
    cargo,
    toolchain: read('rust/rust-toolchain.toml'),
    readme: read('README.md'),
    page,
  });
  return compare({
    cargo: cargo === null ? null : cargoVersion(cargo),
    sitePackage: pkg === null ? null : packageVersion(pkg),
    fallback: page === null ? null : pageFallback(page),
  }).concat(rust);
}

function main(argv) {
  let root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--help') {
      console.log(USAGE);
      return 0;
    }
    if (arg === '--root') {
      const value = argv[index + 1];
      if (!value) {
        console.error('--root needs a path');
        return 2;
      }
      root = resolve(value);
      index += 1;
      continue;
    }
    console.error(`unknown argument: ${arg}\n${USAGE}`);
    return 2;
  }
  const problems = inspect(root);
  if (problems.length > 0) {
    for (const problem of problems) console.error(`version drift: ${problem}`);
    return 1;
  }
  const version = cargoVersion(readFileSync(join(root, 'rust/Cargo.toml'), 'utf8'));
  console.log(`ok: ${version} in rust/Cargo.toml, site/package.json and the site page`);
  return 0;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.exit(main(process.argv.slice(2)));
}
