// Use the public wasm-bindgen entry point in fresh processes so V8 cannot
// reuse previously compiled modules. Imports and file reads are untimed.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { brotliCompressSync, constants, gzipSync } from 'node:zlib';

function sizes(dir) {
  const bytes = readFileSync(path.join(dir, 'violet_bg.wasm'));
  assert(WebAssembly.validate(bytes), 'invalid module');
  let code = 0,
    data = 0,
    offset = 8;
  while (offset < bytes.length) {
    const id = bytes[offset++];
    // WebAssembly section payload lengths are unsigned LEB128.
    let length = 0,
      shift = 0,
      byte;
    do {
      byte = bytes[offset++];
      length += (byte & 127) * 2 ** shift;
      shift += 7;
    } while (byte & 128);
    if (id === 10) code += length;
    if (id === 11) data += length;
    offset += length;
  }
  return {
    dir,
    raw: bytes.length,
    code,
    data,
    other: bytes.length - code - data,
    gzip6: gzipSync(bytes, { level: 6 }).length,
    brotli11: brotliCompressSync(bytes, { params: { [constants.BROTLI_PARAM_QUALITY]: 11 } }).length,
  };
}

async function cold(dir) {
  const lib = await import(pathToFileURL(path.join(dir, 'violet.js')));
  const module = readFileSync(path.join(dir, 'violet_bg.wasm'));
  const start = performance.now();
  const wasm = lib.initSync({ module });
  const initialized = performance.now();
  const initialBytes = wasm.memory.buffer.byteLength;
  // Empty assets isolate the first registry lookup from JSON model loading.
  const column = new lib.ColumnRenderer('{"atlasIndex":{}}', [], []);
  const ready = performance.now();
  const readyBytes = wasm.memory.buffer.byteLength;
  column.free();
  return { init: initialized - start, ready: ready - start, initialBytes, readyBytes };
}

function median(values) {
  const sorted = values.toSorted((a, b) => a - b);
  const n = sorted.length;
  return (sorted[Math.floor((n - 1) / 2)] + sorted[Math.floor(n / 2)]) / 2;
}

const { values } = parseArgs({
  options: {
    wasm: { type: 'string', multiple: true },
    runs: { type: 'string', default: '0' },
    out: { type: 'string' },
    child: { type: 'string' },
  },
});

if (values.child) {
  console.log(JSON.stringify(await cold(values.child)));
} else {
  const runs = Number(values.runs);
  assert(
    values.wasm?.length && Number.isSafeInteger(runs) && runs >= 0,
    'provide --wasm DIR [--wasm DIR ...] [--runs N]',
  );
  const builds = values.wasm.map(sizes);
  const samples = builds.map(() => []);
  console.table(builds);
  for (let i = 0; i < runs; i++)
    for (let j = 0; j < builds.length; j++) {
      const k = (i + j) % builds.length;
      const output = execFileSync(process.execPath, [fileURLToPath(import.meta.url), '--child', builds[k].dir]);
      samples[k].push(JSON.parse(output.toString()));
    }
  if (runs)
    console.table(
      samples.map((group, i) => ({
        dir: builds[i].dir,
        initMs: median(group.map((x) => x.init)).toFixed(3),
        readyMs: median(group.map((x) => x.ready)).toFixed(3),
        pairedReady: median(group.map((x, k) => x.ready / samples[0][k].ready)).toFixed(3),
        initialBytes: median(group.map((x) => x.initialBytes)),
        readyBytes: median(group.map((x) => x.readyBytes)),
      })),
    );
  if (values.out) writeFileSync(values.out, JSON.stringify({ node: process.version, builds, samples }), { flag: 'wx' });
}
