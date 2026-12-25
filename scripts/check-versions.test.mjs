// Tests for scripts/check-versions.mjs. Pure functions over fixed text, no disk
// and no network: the three copies of the version are compared as strings.

import { test } from 'node:test';
import assert from 'node:assert/strict';

import { cargoVersion, compare, compareRust, pageFallback, packageVersion } from './check-versions.mjs';

const CARGO = `[workspace]
members = ["crates/*"]

[workspace.package]
version = "3.0.3"
edition = "2024"
`;

const PAGE = `const RELEASE = process.env.NEXT_PUBLIC_RELEASE || '3.0.3'
`;

test('reads the workspace version, not a dependency version', () => {
  assert.equal(cargoVersion(CARGO), '3.0.3');
});

test('reads the package and page versions', () => {
  assert.equal(packageVersion('{"name":"openvidia-site","version":"3.0.3"}'), '3.0.3');
  assert.equal(pageFallback(PAGE), '3.0.3');
});

test('three equal copies pass', () => {
  assert.deepEqual(
    compare({ cargo: '3.0.3', sitePackage: '3.0.3', fallback: '3.0.3' }),
    [],
  );
});

test('a stale site package or a stale fallback is drift', () => {
  assert.deepEqual(
    compare({ cargo: '3.0.3', sitePackage: '3.0.1', fallback: '3.0.3' }),
    ['site/package.json is 3.0.1, rust/Cargo.toml is 3.0.3'],
  );
  assert.deepEqual(
    compare({ cargo: '3.0.3', sitePackage: '3.0.3', fallback: '3.0.2' }),
    ['site/app/page.tsx falls back to 3.0.2, rust/Cargo.toml is 3.0.3'],
  );
});

test('a missing copy is reported instead of passing', () => {
  assert.equal(compare({ cargo: '3.0.3', sitePackage: null, fallback: null }).length, 2);
  assert.deepEqual(compare({ cargo: null, sitePackage: null, fallback: null }).length, 3);
  assert.equal(cargoVersion('[workspace.package]\nedition = "2024"\n'), null);
  assert.equal(packageVersion('not json'), null);
  assert.equal(pageFallback("const RELEASE = '3.0.3'"), null);
});

test('the promised Rust is the pinned Rust', () => {
  const good = {
    cargo: 'rust-version = "1.99"\n',
    toolchain: '[toolchain]\nchannel = "1.99"\n',
    readme: 'badge/Rust-1.99%2B-orange\n1.99 or newer is required.',
    page: 'Rust 1.99 or newer for a source build.',
  };
  assert.deepEqual(compareRust(good), []);
  assert.deepEqual(compareRust({ ...good, cargo: 'rust-version = "1.89"\n' }), [
    'rust/Cargo.toml asks for Rust 1.89, the pinned one is 1.99',
  ]);
  assert.equal(compareRust({ ...good, readme: null }).length, 2);
  assert.equal(compareRust({ ...good, toolchain: null }).length, 1);
});
