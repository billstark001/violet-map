// Compare the column API across the original RGB, RGBA and optional climate
// signatures. Use each build's matching --prepare output and the same save.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { rendererInput } from './helpers/renderer-input.mjs';

const { values } = parseArgs({
  options: {
    dimension: { type: 'string' },
    wasm: { type: 'string', multiple: true },
    fixture: { type: 'string', multiple: true },
    runs: { type: 'string', default: '18' },
    out: { type: 'string' },
  },
});
const runs = Number(values.runs);

assert(Number.isSafeInteger(runs) && runs > 0);

assert(
  values.dimension && values.wasm?.length && values.wasm.length === values.fixture?.length,
  'provide --dimension DIR and repeat --wasm DIR --fixture DIR for each build, baseline first',
);

const builds = [];
const stats = [];
let columns;
let selection;

for (const [i, dir] of values.wasm.entries()) {
  const input = await rendererInput({ dimension: values.dimension, fixture: values.fixture[i] });
  selection ??= [input.origin, input.size];
  assert.deepEqual([input.origin, input.size], selection, 'mismatched selections');
  columns ??= input.columns.map(({ key, cx, cz, chunk, entities }) => ({
    key,
    cx,
    cz,
    chunk: Buffer.from(chunk, 'base64'),
    side: Buffer.from(entities ?? '', 'base64'),
  }));
  const lib = await import(pathToFileURL(path.join(dir, 'violet.js')));
  const module = await fs.readFile(path.join(dir, 'violet_bg.wasm'));
  lib.initSync({ module });
  const arity = lib.ColumnRenderer.prototype.put.length;
  assert([6, 7, 8].includes(arity), 'unknown ColumnRenderer.put signature');
  if (arity === 6) for (const color of Object.values(input.init.avgColors)) color.pop();
  const assets = JSON.stringify(input.init);
  const renderer = new lib.ColumnRenderer(assets, [], []);
  const analysis = new lib.ColumnAnalysis(assets, [], []);
  const put = (climate) => {
    let water = 0;
    for (const { key, cx, cz, chunk, side } of columns) {
      const json =
        arity === 6
          ? renderer.put(key, cx, cz, true, chunk, side)
          : renderer.put(key, cx, cz, true, false, chunk, side, climate);
      const report = JSON.parse(json);
      if (arity === 8) assert.equal(!!report.climate, climate);
      water += report.climate?.water.length ?? 0;
    }
    return water;
  };
  const build = {
    put: () => put(true),
    secondary: () => put(false),
    full() {
      let indices = 0;
      for (const { key } of columns)
        for (const section of renderer.mesh(key))
          for (const layer of Object.values(section.layers)) indices += layer.indices.length;
      return indices;
    },
    lod() {
      let indices = 0;
      for (const { key } of columns) indices += renderer.lod(key, 4)?.indices.length ?? 0;
      return indices;
    },
    surface() {
      let bytes = 0;
      for (const { chunk, cx, cz } of columns) bytes += analysis.surface(chunk, cx, cz, true, false, false).length;
      return bytes;
    },
  };
  const counts = Object.fromEntries(Object.entries(build).map(([name, fn]) => [name, fn()]));
  console.log(dir, module.length, 'bytes', columns.length, 'columns', counts);
  stats.push({ dir, bytes: module.length, counts });
  builds.push(build);
}

function median(numbers) {
  const sorted = numbers.toSorted((a, b) => a - b);
  return (sorted[Math.floor((sorted.length - 1) / 2)] + sorted[Math.floor(sorted.length / 2)]) / 2;
}

const timings = {};

for (const name of Object.keys(builds[0])) {
  const samples = builds.map(() => []);
  for (let round = 0; round < runs + 3; round++)
    for (let j = 0; j < builds.length; j++) {
      const i = (j + round) % builds.length;
      const start = performance.now();
      const count = builds[i][name]();
      const ms = performance.now() - start;
      assert.equal(count, stats[i].counts[name], 'workload changed between runs');
      if (round >= 3) samples[i].push(ms);
    }
  timings[name] = samples;
  console.log(
    name,
    'P50 ms',
    samples.map((s) => median(s).toFixed(3)),
    'paired ratios',
    samples.map((s) => median(s.map((v, i) => v / samples[0][i])).toFixed(3)),
  );
}

if (values.out) await fs.writeFile(values.out, JSON.stringify({ selection, stats, timings }), { flag: 'wx' });
