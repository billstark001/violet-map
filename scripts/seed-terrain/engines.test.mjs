// Run after building the release executable and web bindings. The Java
// reference and an actual Chromium page are opt-in to keep this test offline.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { resolve } from 'node:path';
import { test } from 'node:test';

const client = process.env.VIOLET_TERRAIN_CLIENT;
const browser = process.env.VIOLET_TERRAIN_BROWSER === '1';

function tile(seed, args, engine) {
  const options = engine ? ['--engine', engine] : [];
  if (engine === 'java') options.push('--client', client);
  const stdout = execFileSync(
    process.execPath,
    [resolve(import.meta.dirname, 'run.mjs'), 'predict', ...args, ...options],
    { encoding: 'utf8', input: seed + '\n', windowsHide: true },
  );
  return JSON.parse(stdout);
}

for (const [method, seed, step] of [
  ['slope', '-9223372036854775808', 16],
  ['final', '0', 4],
]) {
  test(method + ' agrees across engines on a full unaligned tile', { timeout: 120000 }, () => {
    const args = ['--method', method, '--x=-83', '--z=-19', '--size', '97', '--step', String(step)];
    const native = tile(seed, args);
    assert.equal(native.method, method);
    assert.equal(native.ground.length, 97);
    assert.equal(native.surface[96].length, 97);
    assert.ok(!Object.hasOwn(native, 'seed'));
    if (method === 'final') assert.equal(native.ground[19][11], 62);
    assert.deepEqual(tile(seed, args, 'wasm'), native);
    if (browser) assert.deepEqual(tile(seed, args, 'chromium'), native);
    if (client) assert.deepEqual(tile(seed, args, 'java'), native);
  });
}
