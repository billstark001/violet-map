import assert from 'node:assert/strict';
import { test } from 'node:test';
import fs from 'node:fs/promises';
import { createRequire } from 'node:module';
import path from 'node:path';
import os from 'node:os';
import { deflateSync, gzipSync } from 'node:zlib';
import { exportTerrain, terrainOnly } from '../operations/export-terrain.mjs';

const nbt = createRequire(new URL('../../packages/core/package.json', import.meta.url))('prismarine-nbt');
const { comp, byte, byteArray, string, int, list, longArray, parseUncompressed, writeUncompressed } = nbt;
const privateText = 'private mod message';
const hidden = comp({ notes: string(privateText), payload: byteArray(Array(8000).fill(55)) });
const light = byteArray(Array(2048).fill(123));

const words = () => longArray(Array.from({ length: 256 }, () => [0, 1]));

function chunk(x, version = 5023) {
  const palette =
    version === 4790
      ? [
          { Name: string('minecraft:air') },
          { Name: string('minecraft:oak_log'), Properties: comp({ axis: string('y'), extra: hidden }) },
        ]
      : [
          { '': string('minecraft:air') },
          { id: string('custom:lamp'), properties: comp({ power: byte(2), lit: string('true'), extra: hidden }) },
        ];
  palette[1].attachments = hidden;
  const section = {
    Y: byte(-4),
    BlockLight: light,
    biomes: comp({ palette: list(string(['minecraft:plains'])), mod: hidden }),
    block_states: comp({ palette: list(comp(palette)), data: words(), mod: hidden }),
    mod: hidden,
  };
  return comp(
    {
      DataVersion: int(version),
      xPos: int(x),
      zPos: int(0),
      yPos: int(-4),
      isLightOn: byte(1),
      sections: list(comp([section, { Y: byte(-5), SkyLight: light }])),
      block_entities: list(comp([hidden.value])),
      entities: list(comp([hidden.value])),
      structures: hidden,
      mod: hidden,
    },
    privateText,
  );
}

test('terrain export rebuilds 4790 and 5023 palettes, preserving rendering fields and removing nested payloads', () => {
  for (const version of [4790, 5023]) {
    const raw = writeUncompressed(chunk(-1, version));
    const bytes = terrainOnly(raw, -1, 0);
    assert(!bytes.includes(privateText));
    assert(bytes.length < raw.length / 2);
    assert.deepEqual(terrainOnly(bytes, -1, 0), bytes);
    const doc = parseUncompressed(bytes);
    assert.equal(doc.name, '');
    assert.deepEqual(Object.keys(doc.value), ['DataVersion', 'xPos', 'yPos', 'zPos', 'isLightOn', 'sections']);
    const [section, boundary] = doc.value.sections.value.value;
    assert.deepEqual(Object.keys(section), ['Y', 'BlockLight', 'block_states', 'biomes']);
    assert.deepEqual(boundary, { Y: byte(-5), SkyLight: light });
    const container = section.block_states.value;
    assert.deepEqual(Object.keys(container), ['data', 'palette']);
    assert.equal(container.data.value.length, 256);
    assert.deepEqual(section.biomes.value, { palette: list(string(['minecraft:plains'])) });
    const states = nbt.simplify(container.palette);
    assert.deepEqual(
      states,
      version === 4790
        ? [{ Name: 'minecraft:air' }, { Name: 'minecraft:oak_log', Properties: { axis: 'y' } }]
        : [{ '': 'minecraft:air' }, { id: 'custom:lamp', properties: { power: 2, lit: 'true' } }],
    );
  }
  const modern = chunk(0);
  const section = modern.value.sections.value.value[0];
  section.block_states = comp({ palette: list(string(['minecraft:air'])) });
  section.biomes = comp({ palette: list(comp([{ id: string('minecraft:forest'), mod: hidden }])) });
  const [clean] = nbt.simplify(parseUncompressed(terrainOnly(writeUncompressed(modern), 0, 0))).sections;
  assert.deepEqual(clean.block_states.palette, ['minecraft:air']);
  assert.deepEqual(clean.biomes.palette, [{ id: 'minecraft:forest' }]);
});

test('terrain export samples modern per-block biome grids at cell centers and validates even discarded indices', () => {
  const modern = chunk(0, 5141);
  const section = modern.value.sections.value.value[0];
  const data = Array.from({ length: 128 }, () => [0, 0]);
  // Each two-bit value is indexed in YZX order. Select cell (1, 0, 0) only.
  const index = (2 * 16 + 2) * 16 + 6;
  data[index >> 5][1] = 2 << ((index & 31) * 2);
  section.biomes = comp({
    palette: list(string(['minecraft:plains', 'minecraft:river', 'minecraft:forest'])),
    data: longArray(data),
  });
  const output = terrainOnly(writeUncompressed(modern), 0, 0);
  const [clean] = nbt.simplify(parseUncompressed(output)).sections;
  assert.deepEqual(clean.biomes.data.map(BigInt), [8n, 0n]);
  assert.deepEqual(terrainOnly(output, 0, 0), output);
  data[0][1] = 3;
  assert.throws(() => terrainOnly(writeUncompressed(modern), 0, 0), /invalid palette index/);
});

test('terrain export preserves explicitly empty End columns while rejecting missing section lists', () => {
  const empty = chunk(0, 4671);
  empty.value.sections = { type: 'list', value: { type: 'end', value: [] } };
  const raw = terrainOnly(writeUncompressed(empty), 0, 0);
  assert.deepEqual(nbt.simplify(parseUncompressed(raw)).sections, [{ Y: -4 }]);
  assert.deepEqual(terrainOnly(raw, 0, 0), raw);
  delete empty.value.sections;
  assert.throws(() => terrainOnly(writeUncompressed(empty), 0, 0), /modern Java chunk/);
});

test('terrain export rejects invalid coordinates, palette lengths, indices, state text and light arrays', () => {
  assert.throws(() => terrainOnly(writeUncompressed(chunk(0)), 1, 0), /modern Java chunk/);
  for (const [edit, expected] of [
    [(s) => (s.Y = byte(-5)), /section Y/],
    [(s) => (s.BlockLight = byteArray([1])), /light length/],
    [(s) => s.block_states.value.data.value.push([0, 0]), /packed palette length/],
    [(s) => (s.block_states.value.data.value[0] = [0, 2]), /palette index/],
    [(s) => (s.block_states.value.palette.value.value[0].Name = string('extra')), /palette name/],
    [
      (s) => (s.block_states.value.palette.value.value[1].properties.value.comment = string(privateText)),
      /property token/,
    ],
    [(s) => (s.biomes.value.palette = list(string([]))), /invalid palette/],
  ]) {
    const root = chunk(0);
    edit(root.value.sections.value.value[0]);
    assert.throws(() => terrainOnly(writeUncompressed(root), 0, 0), expected);
  }
});

async function fixture(t) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-terrain-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const source = path.join(root, 'source');
  const out = path.join(root, 'export');
  const folder = path.join(source, 'chunks', 'minecraft%3Aoverworld');
  await fs.mkdir(folder, { recursive: true });
  const store = (x, data) => fs.writeFile(path.join(folder, 'c.' + x + '.0.nbt'), data);
  return { root, source, out, store };
}

test('terrain export reads compressed MCA and overrides without exporting siblings or changing source files', async (t) => {
  const { source, out, store } = await fixture(t);
  const payload = deflateSync(writeUncompressed(chunk(0, 4790)));
  const data = Buffer.alloc(12288);
  data.writeUInt32BE(513, 0);
  data.writeUInt32BE(payload.length + 1, 8192);
  data[8196] = 2;
  payload.copy(data, 8197);
  for (const dir of ['region', 'entities', 'playerdata', 'backups']) await fs.mkdir(path.join(source, dir));
  await fs.writeFile(path.join(source, 'region/r.0.0.mca'), data);
  for (const file of ['entities/r.0.0.mca', 'playerdata/player.dat', 'backups/mod.zip', 'level.dat', 'mod.json'])
    await fs.writeFile(path.join(source, file), privateText);
  await store(1, gzipSync(writeUncompressed(chunk(1))));
  await store(2, Buffer.from(privateText));
  const inventory = async () =>
    Promise.all(
      (await fs.readdir(source, { recursive: true })).sort().map(async (file) => {
        const name = path.join(source, file);
        const stat = await fs.stat(name, { bigint: true });
        return [file, stat.mtimeNs, stat.isFile() ? await fs.readFile(name) : null];
      }),
    );
  const before = await inventory();
  const result = await exportTerrain({ source, out, bounds: '-1,0,1,0' });
  assert.equal(result.chunks, 2);
  assert(result.outputBytes < result.inputBytes);
  assert.deepEqual((await fs.readdir(out, { recursive: true })).map((file) => file.split(path.sep).join('/')).sort(), [
    'chunks',
    'chunks/minecraft%3Aoverworld',
    'chunks/minecraft%3Aoverworld/c.0.0.nbt',
    'chunks/minecraft%3Aoverworld/c.1.0.nbt',
  ]);
  for (const x of [0, 1]) {
    const exported = await fs.readFile(path.join(out, 'chunks/minecraft%3Aoverworld/c.' + x + '.0.nbt'));
    assert.deepEqual(exported, terrainOnly(writeUncompressed(chunk(x, x === 0 ? 4790 : 5023)), x, 0));
  }
  await assert.rejects(exportTerrain({ source, out, bounds: '0,0,0,0' }), /already exists/);
  assert.deepEqual(await inventory(), before);
});

test('failed selections leave no partial export, never overwrite a destination and refuse aliased source paths', async (t) => {
  const { root, source, out, store } = await fixture(t);
  await store(0, writeUncompressed(chunk(0)));
  await store(1, writeUncompressed(chunk(999)));
  const run = (bounds = '0,0,0,0', dest = out) => exportTerrain({ source, out: dest, bounds });
  await assert.rejects(run('0,0,1,0'), /modern Java chunk/);
  await assert.rejects(run('3,0,4,0'), /no terrain/);
  await assert.rejects(run('0,0,-1,0'), /inclusive chunk bounds/);
  await assert.rejects(run('0,0,1e2,1'), /inclusive chunk bounds/);
  await assert.rejects(run(undefined, path.join(source, 'new')), /inside save/);
  assert.deepEqual(await fs.readdir(root), ['source']);
  const alias = path.join(root, 'alias');
  await fs.symlink(source, alias, process.platform === 'win32' ? 'junction' : 'dir');
  await assert.rejects(run(undefined, path.join(alias, 'new')), /inside save/);
  await fs.mkdir(out);
  await assert.rejects(run(), /already exists/);
  assert.deepEqual(await fs.readdir(out), []);
  const winner = path.join(root, 'winner');
  const results = await Promise.allSettled([run(undefined, winner), run(undefined, winner)]);
  assert.equal(results.filter((r) => r.status === 'fulfilled').length, 1);
  assert.deepEqual((await fs.readdir(root)).sort(), ['alias', 'export', 'source', 'winner']);
});
