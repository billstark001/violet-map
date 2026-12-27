// Untimed differential check for two builds of the same renderer ABI.
// Both receive exactly the same atlas, models, MCA columns and entity bytes.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { rendererInput } from './helpers/renderer-input.mjs';

const { values } = parseArgs({
  options: {
    dimension: { type: 'string' },
    fixture: { type: 'string' },
    region: { type: 'string' },
    wasm: { type: 'string', multiple: true },
    out: { type: 'string' },
  },
});

assert(
  values.dimension && values.fixture && values.wasm?.length === 2,
  'provide --dimension DIR --fixture DIR --wasm CURRENT --wasm CANDIDATE [--region FILE] [--out FILE]',
);

async function load(dir) {
  const lib = await import(pathToFileURL(path.join(dir, 'violet.js')));
  lib.initSync({ module: await fs.readFile(path.join(dir, 'violet_bg.wasm')) });
  return lib;
}

const modules = await Promise.all(values.wasm.map(load));
const arity = modules[0].ColumnRenderer.prototype.put.length;

assert.equal(modules[1].ColumnRenderer.prototype.put.length, arity, 'different ColumnRenderer.put signatures');

assert([7, 8].includes(arity), 'expected the RGBA renderer with dimension lighting');

const { init, origin, size, columns: records } = await rendererInput(values);
const assets = JSON.stringify(init);
const columns = records.map(({ cx, cz, chunk, entities }) => ({
  cx,
  cz,
  chunk: Buffer.from(chunk, 'base64'),
  side: Buffer.from(entities ?? '', 'base64'),
}));
const steps = [1, 2, 4, 8];
const checks = {};
let comparedBytes = 0;

assert(columns.length && columns.length <= 1024, 'select 1–1024 columns for ColumnAnalysis.prepare');

// Object insertion order is immaterial. Keep array order, field presence,
// typed array formats and the exact bytes of each visible view significant.
function compare(label, before, after) {
  if (ArrayBuffer.isView(before)) {
    assert.equal(after?.constructor, before.constructor, label + ' buffer type');
    assert.equal(after.byteLength, before.byteLength, label + ' byte length');
    const a = Buffer.from(before.buffer, before.byteOffset, before.byteLength);
    const b = Buffer.from(after.buffer, after.byteOffset, after.byteLength);
    if (!a.equals(b)) {
      const index = a.findIndex((value, i) => value !== b[i]);
      assert.fail(`${label} byte ${index} differs (${a[index]} vs ${b[index]})`);
    }
    comparedBytes += a.byteLength;
  } else if (Array.isArray(before)) {
    assert(Array.isArray(after), label + ' expected array');
    assert.equal(after.length, before.length, label + ' length');
    before.forEach((item, i) => compare(`${label}[${i}]`, item, after[i]));
  } else if (before && typeof before === 'object') {
    assert(after && typeof after === 'object' && !Array.isArray(after) && !ArrayBuffer.isView(after), label);
    const keys = Object.keys(before).sort();
    assert.deepEqual(Object.keys(after).sort(), keys, label + ' fields');
    for (const key of keys) compare(`${label}.${key}`, before[key], after[key]);
  } else assert.equal(after, before, label);
}

function check(pair, operation, label, call) {
  const [before, after] = pair.map(call);
  compare(`${label} ${operation}`, before, after);
  checks[operation] = (checks[operation] ?? 0) + 1;
  return before;
}

// The browser gets the full cause chain even when native backtraces are off.
function failure(call) {
  try {
    call();
  } catch (error) {
    assert(error instanceof Error && error.message);
    return [error.name, error.message];
  }
  assert.fail('expected invalid input to be rejected');
}

for (const invalid of ['{', '{}', '{"atlasIndex":{},"avgColors":{"missing":[1,1,1,1]}}']) {
  check(modules, 'invalidInit', invalid, (lib) => failure(() => new lib.ColumnRenderer(invalid, [], [])));
}

function verifyRenderer(dimension, sky, nether, climate) {
  const pair = modules.map((lib) => new lib.ColumnRenderer(assets, [], []));
  const key = ({ cx, cz }) => `bench|${dimension}|${cx},${cz}`;
  const label = (col) => `${key(col)} climate=${climate}`;
  try {
    for (const col of columns) {
      const { cx, cz, chunk, side } = col;
      const report = check(pair, 'put', label(col), (r) =>
        JSON.parse(r.put(key(col), cx, cz, sky, nether, chunk, side, climate)),
      );
      assert.equal(Object.hasOwn(report, 'climate'), climate, label(col));
    }
    for (const renderer of pair) assert.equal(renderer.len(), columns.length);
    const first = columns[0];
    check(pair, 'invalidChunk', label(first), (r) =>
      failure(() => r.put(key(first), first.cx, first.cz, sky, nether, first.chunk.subarray(0, 3), [], climate)),
    );
    for (const col of columns) {
      check(pair, 'full', label(col), (r) => r.mesh(key(col)));
      for (const step of steps) check(pair, 'lod' + step, label(col), (r) => r.lod(key(col), step));
    }
  } finally {
    for (const renderer of pair) renderer.free();
  }
}

function verifyAnalysis(sky) {
  const pair = modules.map((lib) => new lib.ColumnAnalysis(assets, [], []));
  const selected = [];
  try {
    for (const { cx, cz, chunk } of columns) {
      const label = `sky=${sky} ${cx},${cz}`;
      for (const rebake of [false, true])
        for (const bottom of [false, true])
          check(pair, 'surface', `${label} rebake=${rebake} bottom=${bottom}`, (a) =>
            a.surface(chunk, cx, cz, sky, rebake, bottom),
          );
      const [x, z, occupied] = check(pair, 'stage', label, (a) => a.stage(chunk));
      if (occupied) selected.push(x, z);
    }
    const coords = Int32Array.from(selected);
    for (const analysis of pair) analysis.prepare(coords, sky);
    for (let i = 0; i < coords.length; i += 2) {
      const x = coords[i],
        z = coords[i + 1];
      const label = `sky=${sky} ${x},${z}`;
      check(pair, 'heights', label, (a) => a.heights(x, z));
      for (const step of [0, ...steps]) check(pair, 'profile' + step, label, (a) => a.mesh(x, z, step));
    }
  } finally {
    for (const analysis of pair) analysis.free();
  }
}

// Overworld and End have identical flags at this API boundary. Replay the
// same terrain under each lighting policy to isolate implementation changes.
for (const [dimension, sky, nether] of [
  ['minecraft:overworld', true, false],
  ['minecraft:the_nether', false, true],
  ['test:no_skylight', false, false],
  ['test:nether_with_skylight', true, true],
]) {
  verifyRenderer(dimension, sky, nether, true);
  if (arity === 8) verifyRenderer(dimension, sky, nether, false);
}

for (const sky of [true, false]) verifyAnalysis(sky);

const summary = { wasm: values.wasm, origin, size, columns: columns.length, arity, checks, comparedBytes };

console.log(JSON.stringify(summary, null, 2));

if (values.out) await fs.writeFile(values.out, JSON.stringify(summary), { flag: 'wx' });
