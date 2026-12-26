import type { AtlasIndex } from '@violet-map/core/assets';
import { collectTextureIds } from '@violet-map/core/assets';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { textureAnimationData } from '../src/atlas.js';

test('animation table limits total ticks and uses absolute frame offsets', () => {
  const frame = { u0: 0, v0: 0, u1: 1, v1: 1 };
  const index: AtlasIndex = {
    a: {
      ...frame,
      animation: { frames: Array(300).fill(frame), times: Array(300).fill(255) },
    },
    b: {
      ...frame,
      animation: { frames: [frame, frame], times: [1, 1] },
    },
  };
  const data = textureAnimationData(index);
  assert.equal(data.ids.a, 1);
  assert.equal(data.ids.b, undefined);
  assert.deepEqual([...data.table.slice(4, 12)], [2, 65535, 0, 0, 0, 0, 1, 1]);
  assert.equal(data.table.length, (65535 + 2) * 4);
});

test('texture collection ignores malformed optional multipart structures', () => {
  const bundle = {
    blockstates: { 'minecraft:test': { multipart: { apply: { model: 'minecraft:block/test' } } } },
    models: { 'minecraft:block/test': { parent: 42 } },
  } as unknown as Parameters<typeof collectTextureIds>[0];
  assert.deepEqual(collectTextureIds(bundle, {}), []);
});
