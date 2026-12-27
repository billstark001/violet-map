import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { deflateSync } from 'node:zlib';
import { averageTexture, createAnalysis } from '@violet-renderer/wasm/analysis';
import { runProfileMca } from '../src/commands/profileMca.js';

const nbt = createRequire(new URL('../../core/package.json', import.meta.url))('prismarine-nbt');
const block = 'minecraft:stone';
const info = { [block]: { occludes: true, filter: 15, emit: 0, tint: 'none', layer: 'opaque' } };

function chunk(): Buffer {
  const section = (value: number, name: string) => ({
    Y: { type: 'byte', value },
    block_states: {
      type: 'compound',
      value: {
        palette: { type: 'list', value: { type: 'compound', value: [{ Name: { type: 'string', value: name } }] } },
      },
    },
  });
  return nbt.writeUncompressed({
    type: 'compound',
    name: '',
    value: {
      xPos: { type: 'int', value: -1 },
      zPos: { type: 'int', value: 2 },
      sections: {
        type: 'list',
        value: {
          type: 'compound',
          value: [
            section(-1, block),
            {
              ...section(0, 'minecraft:air'),
              SkyLight: { type: 'byteArray', value: new Array(2048).fill(-35) },
              BlockLight: { type: 'byteArray', value: new Array(2048).fill(-103) },
            },
          ],
        },
      },
    },
  });
}

test('analysis returns an entire column with model colors, stored light and rebaked light', () => {
  assert.deepEqual(averageTexture(Uint8Array.of(0, 4, 8, 31, 32, 64, 128, 32)), [
    32 / 255,
    64 / 255,
    128 / 255,
    31.5 / 255,
  ]);
  assert.equal(averageTexture(Uint8Array.of(0, 0, 0, 0)), null);
  const analysis = createAnalysis({
    blockInfo: info,
    bundle: {
      blockstates: { [block]: { variants: { '': { model: 'test:block/model' } } } },
      models: {
        'test:block/model': {
          textures: { top: 'test:block/surface' },
          elements: [{ from: [0, 0, 0], to: [16, 16, 16], faces: { up: { texture: '#top' } } }],
        },
      },
    },
    avgColors: { 'test:block/surface': [1, 0.5, 0, 1] },
  });
  try {
    const data = chunk();
    const top = analysis.surface(data, -1, 2, true, false, false);
    assert.equal(top.length, 256 * 8);
    for (let i = 0; i < top.length; i += 8)
      assert.deepEqual([...top.subarray(i, i + 8)], [255, 255, 255, 128, 0, 255, 13, 9]);
    const rebaked = analysis.surface(data, -1, 2, true, true, false);
    assert.deepEqual([...rebaked.subarray(6, 8)], [15, 0]);
    const bottom = analysis.surface(data, -1, 2, false, false, true);
    assert.deepEqual([...bottom.subarray(0, 8)], [240, 255, 255, 128, 0, 255, 0, 0]);
    assert.throws(() => analysis.surface(data, 0, 2, true, false, false), /misplaced/);
  } finally {
    analysis.free();
  }
});

test('profile-mca sends compressed Anvil records to the shared full and LOD meshers', async (t) => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-profile-'));
  t.after(() => fs.rm(dir, { recursive: true, force: true }));
  const region = path.join(dir, 'r.-1.0.mca');
  const out = path.join(dir, 'report.json');
  const blockInfo = path.join(dir, 'blocks.json');
  const payload = deflateSync(chunk());
  const bytes = Buffer.alloc(3 * 4096);
  bytes.writeUInt32BE((2 << 8) | 1, (31 + 2 * 32) * 4);
  bytes.writeUInt32BE(payload.length + 1, 8192);
  bytes[8196] = 2;
  payload.copy(bytes, 8197);
  await fs.writeFile(region, bytes);
  await fs.writeFile(blockInfo, JSON.stringify(info));
  await runProfileMca({ region, out, blockInfo, center: '-1,2', rounds: 2, limit: 1 });
  const { setup, summaries } = JSON.parse(await fs.readFile(out, 'utf8'));
  assert.equal(setup.columns, 1);
  assert.equal(setup.selected, 1);
  assert.deepEqual(
    summaries.map((s: { label: string }) => s.label),
    ['full', 'height', 'lod1', 'lod2', 'lod4', 'lod8'],
  );
  for (const row of summaries) {
    assert.equal(row.samples, 2);
    if (row.label === 'height') assert.equal(row.vertices, 512);
    else assert.ok(row.vertices > 0 && row.indices > 0, row.label);
  }
});
