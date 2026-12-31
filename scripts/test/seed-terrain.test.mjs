import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { resolve } from 'node:path';
import { test } from 'node:test';
import { evaluate, referenceKeys } from '../seed-terrain/evaluate.mjs';
import { gridKeys, interpolate, predict, seedText, settingsSeed } from '../seed-terrain/grid.mjs';

const generator = {
  type: 'minecraft:noise',
  settings: 'minecraft:overworld',
  biome_source: { type: 'minecraft:multi_noise', preset: 'minecraft:overworld' },
};

function settings(seed, gen = generator) {
  return { DataVersion: 5023, data: { seed, dimensions: { 'minecraft:overworld': { generator: gen } } } };
}

test('seeds retain all 64 bits including zero and the low sign bit', () => {
  for (const [words, text] of [
    [[0, 0], '0'],
    [[0, -1], '4294967295'],
    [[-1, -1], '-1'],
    [[-2147483648, 0], '-9223372036854775808'],
    [[2147483647, -1], '9223372036854775807'],
  ]) {
    assert.equal(seedText(text + '\r\n'), text);
    assert.equal(settingsSeed(settings(words)), text);
  }
  for (const invalid of ['', '1e3', '1\n2', '-9223372036854775809', '9223372036854775808'])
    assert.throws(() => seedText(invalid), /64-bit/);
  for (const invalid of [undefined, 0, [], [1], [1, 2 ** 32]])
    assert.throws(() => settingsSeed(settings(invalid)), /seed/);
  assert.throws(() => settingsSeed(settings([1, 2], { ...generator, settings: 'minecraft:amplified' })), /Overworld/);
  assert.throws(() => settingsSeed({ ...settings([1, 2]), DataVersion: 0 }), /Overworld/);
});

function makeSamples(keys, fn) {
  return new Map(
    keys.map((key) => {
      const [x, z] = key.split(',').map(Number);
      return [key, { x, z, ground: fn(x, z) }];
    }),
  );
}

test('adjacent and unaligned grids share a world lattice across zero', () => {
  const left = gridKeys(-8, -8, 8, 8);
  const right = gridKeys(0, -8, 8, 8);
  assert.deepEqual(
    left.filter((k) => right.includes(k)),
    ['0,-8', '0,0'],
  );
  const keys = gridKeys(-3, -5, 8, 8);
  assert.equal(keys.length, 9);
  const samples = makeSamples(keys, (x, z) => x / 2 + z);
  assert.equal(interpolate(samples, -3, -1, 8, 'ground'), -2);
  assert.equal(interpolate(samples, 0, 0, 8, 'ground'), 0);
  assert.equal(interpolate(samples, 3, 1, 8, 'ground'), 3);
  for (const args of [
    [0, 0, 0, 4],
    [0, 0, 513, 8],
    [0, 0, 16, 3],
    [30000000, 0, 2, 4],
  ])
    assert.throws(() => gridKeys(...args));
});

test('interpolate bare heights first, then flood only below sea level', () => {
  const samples = makeSamples(gridKeys(0, 0, 8, 8), (x) => 54 + x * 2);
  const p = predict(samples, { x: 0, z: 0, size: 8, step: 8, method: 'slope' });
  assert.deepEqual(p.ground[0], [54, 56, 58, 60, 62, 64, 66, 68]);
  assert.deepEqual(p.surface[5], [62, 62, 62, 62, 62, 64, 66, 68]);
  assert.deepEqual(p.water[7], [true, true, true, true, false, false, false, false]);
  samples.delete('8,8');
  assert.throws(() => interpolate(samples, 3, 3, 8, 'ground'), /Missing/);
});

test('reference points are off-grid and never supply prediction heights', () => {
  const ref = {
    patches: [{ x: -64, z: 0 }],
    points: {
      '-62,2': { patch: 0, raw: 62, y: 62, b: 'water', biome: 'river' },
      '-58,2': { patch: 0, raw: 70, y: 64, b: 'stone', nat: 1, biome: 'forest' },
    },
  };
  const keys = referenceKeys(ref, 4);
  assert.equal(keys.length, 17 ** 2);
  assert.equal(referenceKeys(ref, 8).length, 9 ** 2);
  const samples = new Map(keys.map((k) => [k, { macro: 0, pre: 72, slope: 60, density: 63, wrong: 120 }]));
  samples.get('-64,0').biome = 'river';
  samples.get('-60,0').biome = 'plains';
  const score = evaluate(samples, ref);
  assert.deepEqual(score.slope4Biome, { n: 2, matches: 1, matchPercent: 50 });
  assert.equal(score.heights.slope8.mae, 1);
  assert.equal(score.heights.slope8.p95, 2);
  assert.equal(score.slope8.highestBlock.mae, 4);
  assert.equal(score.slope8.highTerrain, null);
  assert.equal(score.slope8.water.recallPercent, 100);
  assert.equal(score.slope8.water.precisionPercent, 50);
  ref.points['-64,0'] = ref.points['-62,2'];
  assert.throws(() => referenceKeys(ref, 4), /off-grid/);
});

const client = process.env.VIOLET_TERRAIN_CLIENT;

test('Java 26.4.1 seed zero produces the documented river and forest', { skip: !client, timeout: 120000 }, () => {
  const output = execFileSync(
    process.execPath,
    [resolve(import.meta.dirname, '../seed-terrain/run.mjs'), 'predict', '--client', client],
    { encoding: 'utf8', input: '0\n', windowsHide: true },
  );
  const result = JSON.parse(output);
  assert.equal(result.nodes.length, 81);
  assert.equal(result.surface.length, 64);
  assert.deepEqual(result.nodes[40], { x: 0, z: 0, ground: 55, biome: 'river' });
  assert.deepEqual(result.nodes.at(-1), { x: 32, z: 32, ground: 64, biome: 'forest' });
  assert.equal(result.ground[33][33], 56);
  assert.equal(result.surface[33][33], 62);
  assert.equal(result.water[33][33], true);
  assert.equal(result.water[38][25], false);
  assert.ok(!Object.hasOwn(result, 'seed'));
});
