// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// Tests of merge.mjs: node --test tools/platform-spikes/ffi-bench/merge.test.mjs

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { buildResult, MergeError, parseLoad } from './merge.mjs';

const OPT = { target: 'host-jvm', date: '2026-11-08', machine: 'M', os: 'O', toolchain: { b: '2', a: '1' } };

function kase(extra = {}) {
  return {
    size: 1048576, path: 'jni-direct', chunk: 16384, docs: 1000, median_ns: 5, p95_ns: 6,
    chunk_median_ns: 1, copied_bytes: 1048576, rss_delta_kib: 3, sha256_ok: true, ...extra,
  };
}

test('contract member order, indicative, sorted toolchain', () => {
  const r = buildResult(OPT, [['a.json', kase()]]);
  assert.deepEqual(Object.keys(r), ['target', 'date', 'machine', 'os', 'toolchain', 'indicative', 'cases']);
  assert.equal(r.indicative, true);
  assert.deepEqual(Object.keys(r.toolchain), ['a', 'b']);
  assert.deepEqual(Object.keys(r.cases[0]), [
    'path', 'size', 'chunk', 'docs', 'median_ns', 'p95_ns', 'chunk_median_ns',
    'copied_bytes', 'rss_delta_kib', 'sha256_ok',
  ]);
});

test('copy split is kept after copied_bytes and must add up', () => {
  const c = kase({ copied_bytes: 3145728, rust_copied_bytes: 1048576, glue_copied_bytes: 2097152 });
  const r = buildResult(OPT, [['a.json', c]]);
  const keys = Object.keys(r.cases[0]);
  assert.deepEqual(keys.slice(7, 10), ['copied_bytes', 'rust_copied_bytes', 'glue_copied_bytes']);
  assert.equal(r.cases[0].glue_copied_bytes, 2097152);
  assert.throws(
    () => buildResult(OPT, [['a.json', { ...c, glue_copied_bytes: 1 }]]),
    (e) => e instanceof MergeError && /!= copied_bytes/.test(e.message),
  );
  assert.throws(() => buildResult(OPT, [['a.json', kase({ rust_copied_bytes: 1048576 })]]), /without its pair/);
  assert.throws(
    () => buildResult(OPT, [['a.json', kase({ rust_copied_bytes: -1, glue_copied_bytes: 1048577 })]]),
    /not a count/,
  );
});

test('refuses a bad case set', () => {
  assert.throws(() => buildResult(OPT, [['a.json', kase({ sha256_ok: false })]]), /sha256_ok/);
  const missing = kase();
  delete missing.p95_ns;
  assert.throws(() => buildResult(OPT, [['a.json', missing]]), /no p95_ns/);
  assert.throws(() => buildResult(OPT, [['a.json', kase()], ['b.json', kase({ docs: 10 })]]), /b\.json: docs 10/);
  assert.throws(() => buildResult(OPT, []), /no case files/);
  assert.throws(() => buildResult({ ...OPT, os: '' }, [['a.json', kase()]]), /--os/);
  assert.throws(() => buildResult(OPT, [['a.json', [1]]]), /not an object/);
});

test('direction goes after path, with copies_per_byte after the copy members', () => {
  const c = kase({
    direction: 'write', copied_bytes: 1048576, rust_copied_bytes: 1048576, glue_copied_bytes: 0,
  });
  const r = buildResult(OPT, [['w.json', c]]);
  assert.deepEqual(Object.keys(r.cases[0]), [
    'path', 'direction', 'size', 'chunk', 'docs', 'median_ns', 'p95_ns', 'chunk_median_ns',
    'copied_bytes', 'rust_copied_bytes', 'glue_copied_bytes', 'copies_per_byte',
    'rss_delta_kib', 'sha256_ok',
  ]);
  assert.equal(r.cases[0].direction, 'write');
  assert.equal(r.cases[0].copies_per_byte, 1);
  const read = buildResult(OPT, [['r.json', kase({ direction: 'read', copied_bytes: 3145728 })]]);
  assert.deepEqual(Object.keys(read.cases[0]).slice(0, 2), ['path', 'direction']);
  assert.equal(read.cases[0].copies_per_byte, 3);
  assert.equal(Object.keys(read.cases[0]).indexOf('copies_per_byte'), 9, 'after copied_bytes');
});

test('refuses a bad direction and a repeated case', () => {
  assert.throws(() => buildResult(OPT, [['a.json', kase({ direction: 'up' })]]), /direction must be/);
  assert.throws(() => buildResult(OPT, [['a.json', kase({ direction: 'write', size: 0 })]]), /size > 0/);
  const w = kase({ direction: 'write' });
  assert.throws(
    () => buildResult(OPT, [['a.json', w], ['b.json', w]]),
    /b\.json: a second case jni-direct write 16384/,
  );
  // A case without direction is a read case.
  assert.throws(
    () => buildResult(OPT, [['a.json', kase()], ['b.json', kase({ direction: 'read' })]]),
    /a second case jni-direct read/,
  );
  const both = buildResult(OPT, [['a.json', kase({ direction: 'read' })], ['b.json', w]]);
  assert.equal(both.cases.length, 2);
});

test('load averages go after indicative', () => {
  const opt = { ...OPT, 'load-start': '80.05 90.25  99.49', 'load-end': '61 70 88.5' };
  const r = buildResult(opt, [['a.json', kase()]]);
  assert.deepEqual(Object.keys(r), ['target', 'date', 'machine', 'os', 'toolchain', 'indicative', 'load', 'cases']);
  assert.deepEqual(r.load, { start: [80.05, 90.25, 99.49], end: [61, 70, 88.5] });
  assert.throws(() => buildResult({ ...OPT, 'load-start': '1 2 3' }, [['a.json', kase()]]), /go together/);
  assert.throws(() => parseLoad('1 2', '--load-end'), /three load averages/);
  assert.throws(() => parseLoad('1 x 3', '--load-end'), /three load averages/);
  assert.throws(() => parseLoad('1 -2 3', '--load-end'), /three load averages/);
});

test('the WP-04 result files merge to themselves (old format unchanged)', () => {
  const dir = new URL('../../../evidence/spikes/wp-04/ffi/', import.meta.url);
  const files = readdirSync(dir).filter((f) => f.endsWith('.json'));
  assert.ok(files.length >= 5);
  for (const f of files) {
    const old = JSON.parse(readFileSync(new URL(f, dir), 'utf8'));
    const again = buildResult(old, old.cases.map((c, i) => [`${f}#${i}`, c]));
    assert.equal(JSON.stringify(again), JSON.stringify(old), `${f}: members and order`);
  }
});
