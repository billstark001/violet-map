// Integration checks using the matching client extracted by prepare.ts.
import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { nativeDriver, deadline } from './drivers.mjs';
import { rgba, difference } from './images.mjs';

const [exe, gpu = 'intel'] = process.argv.slice(2);

assert.ok(exe, 'Expected EXE [GPU]');

const dir = fileURLToPath(new URL('../results/', import.meta.url));
const scene = join(dir, 'fixtures/real');
const { clientSha256 } = JSON.parse(readFileSync(join(scene, 'scene.json'), 'utf8'));
const pack = join(dir, 'fixtures/.assets', clientSha256, 'assets');

async function render(packs) {
  const session = nativeDriver(resolve(exe), gpu, 'vulkan', scene, false, packs).session();
  let failed = true;
  try {
    const { first, stats } = await deadline(session.start(), 60000, 'Opening scene');
    const png = (frame) => Buffer.from(frame.output.split(',')[1], 'base64');
    const base = await rgba(png(first));
    const changes = {};
    for (const [name, params] of Object.entries({
      water: { tick: 13 },
      night: { skyDarken: 0.08, ambient: 0.08 },
      reset: {},
    })) {
      const frame = await deadline(session.run({ mode: 'view', ...params }), 30000, name);
      assert.equal(frame.dirty, 0);
      changes[name] = difference(base, await rgba(png(frame))).changed;
      if (name === 'reset') assert.equal(changes[name], 0);
      else assert.ok(changes[name] > 0, name);
      if (!packs.length && name === 'night') writeFileSync(join(dir, 'night.png'), png(frame));
    }
    console.log({ overlay: !!packs.length, load: stats.loadMs, triangles: stats.triangles, changes });
    failed = false;
    return { base, stats };
  } finally {
    await session.close(failed);
  }
}

const prepared = await render([]);
const overlay = await render([pack]);

assert.equal(overlay.stats.triangles, prepared.stats.triangles);

const error = difference(prepared.base, overlay.base);

console.log('Rebuilt atlas vs prepared atlas', error);

assert.equal(error.changed, 0);
