import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createGameDataSource } from '../src/gameData.js';

test('explicit 26.1 metadata contains new blocks and applies overrides through the shared source', async () => {
  const source = createGameDataSource({
    dataVersion: '26.1',
    readOverrides: async () => ({ 'minecraft:golden_dandelion': { emit: 3 } }),
  });
  const blocks = await source.buildBlockInfo();
  assert.ok(blocks['minecraft:copper_chest']);
  assert.equal(blocks['minecraft:golden_dandelion'].emit, 3);
  await assert.rejects(
    createGameDataSource({
      dataVersion: 'not-a-version',
      readOverrides: async () => ({}),
    }).buildBlockInfo(),
    /unsupported minecraft-data version/,
  );
});

test('26.4.1 fills the vanilla terrain registry before applying ordered block overrides', async () => {
  const base = await createGameDataSource({
    dataVersion: '26.4.1',
    readOverrides: async () => ({}),
  }).buildBlockInfo();
  assert.equal(Object.keys(base).length, 1311);
  assert.equal(base['minecraft:ice_crystal'].emit, 4);
  assert.equal(base['minecraft:brittle_ice'].layer, 'translucent');
  assert.equal(base['minecraft:brittle_ice'].cullSameBlock, true);
  assert.equal(base['minecraft:water_cauldron'].tint, 'water');
  assert.equal(base['minecraft:birch_leaves'].fixedTint, 0x80a755);
  assert.equal(base['minecraft:pink_petals'].tint, 'grass');
  assert.equal(base['minecraft:red_poplar_leaves'].filter, 1);
  assert.equal(base['minecraft:potent_sulfur'].filter, 15);
  assert.equal(base['minecraft:chiseled_soulshale'].occludes, true);
  assert.equal(base['minecraft:light_gray_concrete_stairs'].occludes, false);
  assert.equal(base['minecraft:red_wool_slab'].layer, 'opaque');
  assert.equal(base['minecraft:item_frame'], undefined);
  const custom = await createGameDataSource({
    dataVersion: '26.4.1',
    readOverrides: async () => ({
      'minecraft:*_leaves': { tint: 'foliage' },
      'minecraft:red_poplar_leaves': { tint: 'none' },
      'minecraft:ice_crystal': { emit: 6 },
    }),
  }).buildBlockInfo();
  assert.equal(custom['minecraft:orange_poplar_leaves'].tint, 'foliage');
  assert.equal(custom['minecraft:red_poplar_leaves'].tint, 'none');
  assert.equal(custom['minecraft:ice_crystal'].emit, 6);
  assert.equal(base['minecraft:ice_crystal'].emit, 4);
  const older = await createGameDataSource({ dataVersion: '26.1', readOverrides: async () => ({}) }).buildBlockInfo();
  assert.equal(older['minecraft:ice_crystal'], undefined);
  assert.deepEqual(older['minecraft:water_cauldron'], base['minecraft:water_cauldron']);
  assert.deepEqual(older['minecraft:campfire'], base['minecraft:campfire']);
});
