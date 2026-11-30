// SPDX-License-Identifier: Apache-2.0
// SPDX-FileCopyrightText: The Rivqen Authors

// Joins the case files of one target into the result file of CONTRACT.md section 10.
//   node merge.mjs --target <t> --date <d> --machine <m> --os <o> [--toolchain k=v]...
//                  [--toolchain-file <json>] [--load-start "<1> <5> <15>" --load-end "..."]
//                  --out <file> <case.json>...
// Fails (exit 1) when a case is missing a member, has sha256_ok false, has docs != the
// others, has a copy split (rust_copied_bytes, glue_copied_bytes) that does not add up to
// copied_bytes, has a direction other than "read" or "write", or repeats the path, direction
// and chunk of another case. Tests: node --test merge.test.mjs
//
// WP-09 S1 additions (all optional, so the WP-04 case files still merge to the same output):
// - `direction` ("read": Rust to the foreign side; "write": the foreign side to Rust), written
//   right after `path`. A case with `direction` also gets `copies_per_byte`
//   (copied_bytes / size), written after the copy members.
// - `load`: the load average of the host (1, 5 and 15 minutes) at the start and the end of the
//   cases of the target, written after `indicative`.

import { readFileSync, writeFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const CASE_KEYS = [
  'path', 'size', 'chunk', 'docs', 'median_ns', 'p95_ns', 'chunk_median_ns',
  'copied_bytes', 'rss_delta_kib', 'sha256_ok',
];
// Optional members of section 10, written right after copied_bytes.
const SPLIT_KEYS = ['rust_copied_bytes', 'glue_copied_bytes'];
const DIRECTIONS = ['read', 'write'];

export class MergeError extends Error {
  constructor(message) {
    super(message);
    this.name = 'MergeError';
    this.code = 'E_MERGE';
  }
}

const isCount = (v) => Number.isSafeInteger(v) && v >= 0;

/** One case in contract member order; `name` names the source in errors. */
export function normalizeCase(c, name) {
  if (c === null || typeof c !== 'object' || Array.isArray(c)) {
    throw new MergeError(`${name}: not an object`);
  }
  for (const k of CASE_KEYS) {
    if (!(k in c)) throw new MergeError(`${name}: no ${k}`);
  }
  if (c.sha256_ok !== true) throw new MergeError(`${name}: sha256_ok is not true`);
  const split = SPLIT_KEYS.filter((k) => k in c);
  if (split.length === 1) throw new MergeError(`${name}: ${split[0]} without its pair`);
  const directed = 'direction' in c;
  if (directed && !DIRECTIONS.includes(c.direction)) {
    throw new MergeError(`${name}: direction must be "read" or "write"`);
  }
  if (directed && !(isCount(c.size) && c.size > 0 && isCount(c.copied_bytes))) {
    throw new MergeError(`${name}: size and copied_bytes must be counts (size > 0)`);
  }
  const out = {};
  for (const k of CASE_KEYS) {
    out[k] = c[k];
    if (k === 'path' && directed) out.direction = c.direction;
    if (k === 'copied_bytes' && split.length === 2) {
      for (const s of SPLIT_KEYS) {
        if (!isCount(c[s])) throw new MergeError(`${name}: ${s} is not a count`);
        out[s] = c[s];
      }
      if (c.rust_copied_bytes + c.glue_copied_bytes !== c.copied_bytes) {
        throw new MergeError(`${name}: rust_copied_bytes + glue_copied_bytes != copied_bytes`);
      }
    }
    if (k === 'copied_bytes' && directed) out.copies_per_byte = c.copied_bytes / c.size;
  }
  return out;
}

/** Three load averages (1, 5, 15 minutes) from "a b c"; `name` names the option in errors. */
export function parseLoad(text, name) {
  const v = String(text).trim().split(/\s+/).map(Number);
  if (v.length !== 3 || !v.every((x) => Number.isFinite(x) && x >= 0)) {
    throw new MergeError(`${name} needs three load averages, got "${text}"`);
  }
  return v;
}

/** The result file object of one target. */
export function buildResult(opt, namedCases) {
  for (const k of ['target', 'date', 'machine', 'os']) {
    if (!opt[k]) throw new MergeError(`--${k} is required`);
  }
  if (namedCases.length === 0) throw new MergeError('no case files');
  if ((opt['load-start'] === undefined) !== (opt['load-end'] === undefined)) {
    throw new MergeError('--load-start and --load-end go together');
  }
  const cases = namedCases.map(([name, c]) => normalizeCase(c, name));
  const docs = cases[0].docs;
  const seen = new Set();
  cases.forEach((c, i) => {
    const name = namedCases[i][0];
    if (c.docs !== docs) throw new MergeError(`${name}: docs ${c.docs}, others ${docs}`);
    const key = `${c.path} ${c.direction ?? 'read'} ${c.chunk}`;
    if (seen.has(key)) throw new MergeError(`${name}: a second case ${key}`);
    seen.add(key);
  });
  const tc = opt.toolchain ?? {};
  const toolchain = Object.fromEntries(Object.keys(tc).sort().map((k) => [k, tc[k]]));
  const result = {
    target: opt.target,
    date: opt.date,
    machine: opt.machine,
    os: opt.os,
    toolchain,
    indicative: true,
  };
  if (opt['load-start'] !== undefined) {
    result.load = {
      start: parseLoad(opt['load-start'], '--load-start'),
      end: parseLoad(opt['load-end'], '--load-end'),
    };
  }
  result.cases = cases;
  return result;
}

function main(argv) {
  const opt = { toolchain: {} };
  const files = [];
  for (let i = 0; i < argv.length; i += 1) {
    const a = argv[i];
    if (!a.startsWith('--')) {
      files.push(a);
      continue;
    }
    const v = argv[i + 1];
    if (v === undefined) throw new MergeError(`${a} needs a value`);
    i += 1;
    if (a === '--toolchain') {
      const eq = v.indexOf('=');
      if (eq < 1) throw new MergeError(`bad --toolchain ${v}`);
      opt.toolchain[v.slice(0, eq)] = v.slice(eq + 1);
    } else if (a === '--toolchain-file') {
      Object.assign(opt.toolchain, JSON.parse(readFileSync(v, 'utf8')));
    } else {
      opt[a.slice(2)] = v;
    }
  }
  if (!opt.out) throw new MergeError('--out is required');
  const result = buildResult(opt, files.map((f) => [f, JSON.parse(readFileSync(f, 'utf8'))]));
  writeFileSync(opt.out, `${JSON.stringify(result, null, 2)}\n`);
  process.stdout.write(`wrote ${opt.out} (${result.cases.length} cases)\n`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    process.stderr.write(`merge: ${e.message}\n`);
    process.exit(1);
  }
}
