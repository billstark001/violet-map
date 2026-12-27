import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import { defaultDataUrl } from '@violet-map/core/defaults';
import { parseBiomeMap, type DimensionMap } from '@violet-map/core/domain';
import { environmentAt } from '../src/render/environment.js';

const dims: DimensionMap = JSON.parse(await readFile(defaultDataUrl('dimensions.json'), 'utf8'));
const biomes = parseBiomeMap(JSON.parse(await readFile(defaultDataUrl('biomes.json'), 'utf8')));
const overworld = dims['minecraft:overworld'],
  nether = dims['minecraft:the_nether'];
const camera = { x: -8, y: 64, z: -8 };

const rgb = (v: number[]) => v.map((c) => Math.round(c * 255));

test('the ceiling biome does not replace three-dimensional Nether fog', () => {
  const palette = ['minecraft:soul_sand_valley', 'minecraft:plains'];
  const samples = '!'.repeat(8 * 64) + '"'.repeat(8 * 64);
  const source = { climateAt: () => ({ palette, samples, minY: 0, water: '' }) };
  const valley = environmentAt(nether, biomes, source, camera, 0);
  assert.deepEqual(rgb(valley.fogColor), [27, 71, 69]);
  assert.deepEqual(rgb(valley.clear), [27, 71, 69]);
  assert.deepEqual([valley.envFogNear, valley.envFogFar], [10, 96]);
  assert.deepEqual(rgb(valley.skyLight), [0, 0, 0]);
  assert.deepEqual(rgb(valley.ambient), [48, 40, 33]);
  assert.deepEqual(rgb(environmentAt(nether, biomes, null, camera, 0).fogColor), [51, 8, 8]);
  assert.equal(valley.skyVisible, false);
});

test('spatial sampling blends adjacent columns across negative world coordinates', () => {
  const source = {
    climateAt: (cx: number) => ({
      palette: [cx < 0 ? 'minecraft:nether_wastes' : 'minecraft:soul_sand_valley'],
      samples: '',
      minY: 0,
      water: '',
    }),
  };
  const center = environmentAt(nether, biomes, source, { ...camera, x: 0 }, 0);
  assert.ok(Math.abs(center.fogColor[0] * 255 - 39) < 1e-6);
  assert.ok(environmentAt(nether, biomes, source, { ...camera, x: -1 }, 0).fogColor[0] > center.fogColor[0]);
});

test('midnight sky light stays blue and light tint wraps at sunrise', () => {
  const at = (time: number) => environmentAt(overworld, biomes, null, camera, time);
  assert.deepEqual(rgb(at(0).skyLight), [255, 255, 255]);
  assert.deepEqual(rgb(at(0.5).skyLight), [29, 29, 61]);
  assert.deepEqual(rgb(at(0.5).ambient), [10, 10, 10]);
  assert.deepEqual(rgb(at(0.5).blockTint), [255, 216, 140]);
  assert.deepEqual(rgb(at(0.75 - 1e-7).skyLight), rgb(at(0.75 + 1e-7).skyLight));
  assert.deepEqual(rgb(at(0).fogColor), [192, 216, 255]);
});

test('submersion respects the fluid amount, vertical runs and local column offsets', () => {
  const water = String.fromCharCode(32, 4096, 33, 33, 8 * 4096 + 8 * 16 + 8, 33);
  const source = { climateAt: () => ({ minY: 48, water, palette: ['minecraft:plains'], samples: '' }) };
  const at = (y: number) => environmentAt(overworld, biomes, source, { ...camera, y }, 0);
  assert.deepEqual(rgb(at(64.5).fogColor), [5, 5, 51]);
  assert.equal(at(64.5).skyVisible, false);
  assert.equal(at(64.95).skyVisible, true);
  assert.equal(at(63.8).skyVisible, true);
});
