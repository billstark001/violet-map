import assert from 'node:assert/strict';
import { deflateSync } from 'node:zlib';
import { test } from 'node:test';
import nbt from 'prismarine-nbt';
import { decompress, parseNbt, terrainOnly } from '../src/nbt.js';

test('NBT decompression accepts valid zlib window sizes besides the default', () => {
  const raw = new Uint8Array([10, 0, 0, 0]);
  for (const windowBits of [9, 10, 12, 15]) {
    const compressed = deflateSync(raw, { windowBits });
    assert.deepEqual(decompress(compressed), raw);
    assert.deepEqual(parseNbt(compressed), {});
  }
  assert.deepEqual(decompress(raw), raw);
});

test('filtered terrain preserves only known biome generation evidence, not arbitrary Status text', () => {
  const filter = (status?: string) => {
    const raw = nbt.writeUncompressed(
      nbt.comp({
        xPos: nbt.int(2),
        zPos: nbt.int(-1),
        ...(status === undefined ? {} : { Status: nbt.string(status) }),
        sections: nbt.list(
          nbt.comp([{ Y: nbt.byte(-2), biomes: nbt.comp({ palette: nbt.list(nbt.string(['test:sky'])) }) }]),
        ),
      }),
    );
    const result = terrainOnly(raw, 2, -1);
    assert.deepEqual(terrainOnly(result, 2, -1), result);
    const chunk = parseNbt(result);
    assert.deepEqual(chunk.sections[0].biomes.palette, ['test:sky']);
    assert.ok(!Object.hasOwn(chunk, 'Status'));
    return chunk.VioletBiomesGenerated;
  };
  for (const s of ['empty', 'minecraft:structure_starts', 'structure_references', 'minecraft:noise_biomes'])
    assert.equal(filter(s), 0);
  for (const s of [
    'minecraft:biomes',
    'terrain',
    'noise',
    'surface',
    'carvers',
    'features',
    'initialize_light',
    'light',
    'spawn',
    'full',
  ])
    assert.equal(filter(s), 1);
  for (const s of [undefined, 'plugin:empty', 'minecraft:undocumented', 'private text'])
    assert.equal(filter(s), undefined);
});
