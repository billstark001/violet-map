import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { test, type TestContext } from 'node:test';
import { gzipSync } from 'node:zlib';
import { parseNbt } from '@violet-map/core/nbt';
import { getRegionChunk } from '@violet-map/core/region';
import { exportWorldTerrain, readTerrainDigests } from '../src/commands/terrain.js';

const { comp, int, byte, string, list, writeUncompressed } = createRequire(
  new URL('../../core/package.json', import.meta.url),
)('prismarine-nbt');

function region(rx: number, rz: number, slots: number[], privateTag = 'never shared', version = 5023, block?: string) {
  const file = Buffer.alloc((slots.length + 2) * 4096);
  for (const [index, slot] of slots.entries()) {
    const raw = writeUncompressed(
      comp({
        DataVersion: int(version),
        xPos: int(rx * 32 + (slot & 31)),
        zPos: int(rz * 32 + (slot >> 5)),
        sections: list(
          comp([
            {
              Y: byte(0),
              ...(block ? { block_states: comp({ palette: list(comp([{ Name: string(block) }])) }) } : {}),
            },
          ]),
        ),
        attachment: string(privateTag),
      }),
    );
    const offset = (index + 2) * 4096;
    const payload = slot % 2 === 0 ? gzipSync(raw) : raw;
    file.writeUInt32BE((index + 2) * 256 + 1, slot * 4);
    file.writeUInt32BE(payload.length + 1, offset);
    file[offset + 4] = slot % 2 === 0 ? 1 : 3;
    file.set(payload, offset + 5);
  }
  return file;
}

async function fixture(t: TestContext) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-export-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const opts = {
    from: path.join(root, 'source'),
    world: 'Village',
    worldsRoot: path.join(root, 'worlds'),
    stateDir: path.join(root, 'state'),
  };
  const write = async (file: string, data: Buffer) => {
    const filename = path.join(opts.from, file);
    await fs.mkdir(path.dirname(filename), { recursive: true });
    await fs.writeFile(filename, data);
    return filename;
  };
  const output = (file: string) => path.join(opts.worldsRoot, opts.world, file);
  return { root, opts, write, output };
}

const sourceFile = 'region/r.-1.0.mca';
const exported = 'dimensions/minecraft/overworld/' + sourceFile;

test('export all saved columns from sparse legacy, modern and nested custom dimensions and drop unrelated files', async (t) => {
  const { opts, write, output } = await fixture(t);
  const raw = region(-1, 0, [0, 31, 1023]);
  const source = await write(sourceFile, raw);
  await write('DIM1/region/r.0.0.mca', region(0, 0, [1]));
  await write('dimensions/minecraft/the_nether/region/r.0.2.mca', region(0, 2, [11]));
  await write('dimensions/pack/sub/world/region/r.1000000.-20.mca', region(1000000, -20, [3]));
  await write('dimensions/pack/missing/region/r.0.0.mca', Buffer.alloc(0));
  await write('entities/r.-1.0.mca', Buffer.from('private'));
  await write('mod/backups/region/r.0.0.mca', Buffer.from('private'));
  const initial = await exportWorldTerrain(opts);
  assert.equal(initial.chunks, 6);
  assert.equal(initial.regions, 4);
  assert.equal(initial.filteredChunks, 6);
  assert.deepEqual(initial.dimensions, [
    'minecraft:overworld',
    'minecraft:the_end',
    'minecraft:the_nether',
    'pack:sub/world',
  ]);
  assert.equal(initial.outputBytes, 14 * 4096);
  assert.deepEqual(await fs.readFile(source), raw);
  const filtered = await fs.readFile(output(exported));
  const nbt = getRegionChunk(filtered, 31, 31)!;
  assert.deepEqual(parseNbt(nbt), { xPos: -1, zPos: 31, DataVersion: 5023, sections: [{ Y: 0 }] });
  assert.ok(initial.regionDigests[JSON.stringify(['Village', 'minecraft:overworld', -1, 0])]);
  assert.deepEqual(await readTerrainDigests(opts), initial.regionDigests);
  assert.deepEqual(await readTerrainDigests({ ...opts, excludeWorld: opts.world }), {});
  const repeat = await exportWorldTerrain(opts);
  assert.equal(repeat.filteredChunks, 0);
  assert.equal(repeat.outputBytes, 0);
  assert.deepEqual(repeat.regionDigests, initial.regionDigests);
  await fs.rm(path.join(opts.from, 'DIM1'), { recursive: true });
  const removed = await exportWorldTerrain(opts);
  assert.equal(removed.removedChunks, 1);
  assert.equal(removed.removedRegions, 1);
  assert.equal(removed.filteredChunks, 0);
  assert.equal(removed.changedRegions, 0);
  assert.deepEqual(removed.dimensions, ['minecraft:overworld', 'minecraft:the_nether', 'pack:sub/world']);
  assert.deepEqual(await readTerrainDigests(opts), removed.regionDigests);
});

test('detect record edits despite fixed timestamps, reuse moved records and avoid rewriting private-only changes', async (t) => {
  const { opts, write, output } = await fixture(t);
  const file = await write(sourceFile, region(-1, 0, [0, 1]));
  const first = await exportWorldTerrain(opts);
  const before = await fs.stat(output(exported), { bigint: true });
  await write(sourceFile, region(-1, 0, [1, 0], 'new attachment'));
  const privateOnly = await exportWorldTerrain(opts);
  assert.equal(privateOnly.filteredChunks, 2);
  assert.equal(privateOnly.changedChunks, 0);
  assert.equal(privateOnly.outputBytes, 0);
  assert.deepEqual(privateOnly.regionDigests, first.regionDigests);
  assert.equal((await fs.stat(output(exported), { bigint: true })).ino, before.ino);
  await write(sourceFile, region(-1, 0, [0, 1], 'new attachment'));
  const moved = await exportWorldTerrain(opts);
  assert.equal(moved.filteredChunks, 0);
  assert.equal(moved.changedChunks, 0);
  const original = await fs.stat(file);
  const update = region(-1, 0, [0, 1], 'new attachment');
  const one = region(-1, 0, [0, 1], 'new attachment', 5141);
  update.set(one.subarray(12288), 12288);
  await write(sourceFile, update);
  await fs.utimes(file, original.atime, original.mtime);
  const edited = await exportWorldTerrain(opts);
  assert.equal(edited.filteredChunks, 1);
  assert.equal(edited.changedChunks, 1);
  assert.equal(edited.changedRegions, 1);
  assert.notDeepEqual(edited.regionDigests, first.regionDigests);
  await write(sourceFile, region(-1, 0, [0], 'new attachment'));
  const removed = await exportWorldTerrain(opts);
  assert.equal(removed.filteredChunks, 0);
  assert.equal(removed.removedChunks, 1);
  assert.equal(removed.removedRegions, 0);
  assert.equal(getRegionChunk(await fs.readFile(output(exported)), 1, 0), null);
});

test('reject incomplete input, unexpected files, altered output and aliased paths without replacing a good export', async (t) => {
  const { root, opts, write, output } = await fixture(t);
  const original = region(-1, 0, [0]);
  await write(sourceFile, original);
  const first = await exportWorldTerrain(opts);
  await write(sourceFile, Buffer.alloc(4096));
  await assert.rejects(exportWorldTerrain(opts), /truncated/);
  await write(sourceFile, Buffer.alloc(0));
  await assert.rejects(exportWorldTerrain(opts), /no terrain/);
  await write(sourceFile, region(0, 0, [0]));
  await assert.rejects(exportWorldTerrain(opts), /invalid terrain/);
  await write(sourceFile, original);
  const alias = path.join(root, 'alias');
  await fs.symlink(opts.from, alias, process.platform === 'win32' ? 'junction' : 'dir');
  await assert.rejects(exportWorldTerrain({ ...opts, worldsRoot: path.join(alias, 'out') }), /overlap/);
  assert.deepEqual(await readTerrainDigests(opts), first.regionDigests);
  await fs.writeFile(output('level.dat'), 'unmanaged');
  await assert.rejects(exportWorldTerrain(opts), /unmanaged file/);
  assert.equal(await fs.readFile(output('level.dat'), 'utf8'), 'unmanaged');
  await fs.unlink(output('level.dat'));
  await fs.writeFile(output(exported), original);
  await assert.rejects(exportWorldTerrain(opts), /modified/);
  await assert.rejects(readTerrainDigests(opts), /modified/);
});

test('managed map carries forward verified tiles, reuses empty regions, and only bakes invalidated input', async (t) => {
  const { bakePublishedTerrain } = await import('../src/commands/bakeImplementation.js');
  const { root, opts, write, output } = await fixture(t);
  const assets = path.join(root, 'assets');
  await fs.mkdir(assets);
  const stone = region(-1, 0, [0], 'never shared', 5023, 'minecraft:stone');
  await write(sourceFile, stone);
  const nether = await write('DIM-1/region/r.2.0.mca', region(2, 0, [0]));
  let sky = false;
  const gameData = {
    readDimensions: async () => ({
      'minecraft:the_nether': {
        hasSkyLight: sky,
        ambientLight: 0,
        sky: 'none' as const,
        defaultBiome: 'minecraft:nether_wastes',
      },
    }),
    readBiomes: async () => ({}),
    buildBlockInfo: async () => ({}),
  };
  const bake = async () => {
    const { regionDigests } = await exportWorldTerrain(opts);
    return bakePublishedTerrain({ ...opts, regionDigests, gameData, assetDirs: [assets] });
  };
  const folder = output('.violet-map/top-map');
  const manifest = path.join(folder, 'manifest.json');
  const tile = path.join(folder, 'minecraft%3Aoverworld/topmap/r.-1.0.msgpack');
  const first = await bake();
  assert.equal(first.baked, 2);
  assert.equal(first.empty, 1);
  const before = await fs.readFile(manifest, 'utf8');
  const data = JSON.parse(before);
  assert.equal(data.dimensions['minecraft:the_nether'].topMap.dependency.hasSkyLight, false);
  assert.equal(data.dimensions['minecraft:overworld'].topMap.regions.length, 1);
  const originalTile = await fs.readFile(tile);
  assert.equal(first.outputBytes, originalTile.length);
  assert.deepEqual(await bake(), { baked: 0, reused: 2, removed: 0, empty: 1, outputBytes: 0 });
  assert.equal(await fs.readFile(manifest, 'utf8'), before);
  sky = true;
  const skyChange = await bake();
  assert.equal(skyChange.baked, 1);
  assert.equal(skyChange.reused, 1);
  assert.equal(skyChange.outputBytes, 0);
  await write(sourceFile, region(-1, 0, [0, 1], 'never shared', 5023, 'minecraft:stone'));
  await exportWorldTerrain(opts);
  assert.deepEqual(await fs.readFile(tile), originalTile);
  const changed = await bake();
  assert.equal(changed.baked, 1);
  assert.equal(changed.reused, 1);
  await fs.writeFile(path.join(assets, 'pack.mcmeta'), '{}');
  assert.equal((await bake()).baked, 2);
  await fs.unlink(nether);
  assert.deepEqual(await bake(), { baked: 0, reused: 1, removed: 1, empty: 0, outputBytes: 0 });
  assert.equal('minecraft:the_nether' in JSON.parse(await fs.readFile(manifest, 'utf8')).dimensions, false);

  const extra = path.join(folder, 'other.json');
  await fs.writeFile(extra, '{}');
  await assert.rejects(bake(), /unmanaged top-map file/);
  await fs.unlink(extra);
  const link = path.join(folder, 'link');
  await fs.symlink(assets, link, process.platform === 'win32' ? 'junction' : 'dir');
  await assert.rejects(bake(), /unmanaged top-map file/);
  await fs.unlink(link);
  const prior = await fs.readFile(manifest, 'utf8');
  await fs.writeFile(tile, 'not our map');
  await assert.rejects(bake(), /modified top-map tile/);
  await write(sourceFile, stone);
  await assert.rejects(exportWorldTerrain(opts), /modified top-map tile/);
  assert.equal(await fs.readFile(manifest, 'utf8'), prior);
  assert.ok(!(await fs.readdir(path.join(opts.stateDir, 'top-map'))).some((name) => name.startsWith('tiles-')));
});

test('legacy region indexes reapply the current filter exactly once even for identical terrain', async (t) => {
  const { opts, write } = await fixture(t);
  await write(sourceFile, region(-1, 0, [0, 1]));
  const initial = await exportWorldTerrain(opts);
  const state = path.join(opts.stateDir, 'terrain');
  const file = path.join(state, (await fs.readdir(state))[0]);
  const index = JSON.parse(await fs.readFile(file, 'utf8'));
  delete index.regions[exported].filterVersion;
  await fs.writeFile(file, JSON.stringify(index));
  const upgraded = await exportWorldTerrain(opts);
  assert.equal(upgraded.filteredChunks, 2);
  assert.deepEqual(upgraded.regionDigests, initial.regionDigests);
  assert.equal((await exportWorldTerrain(opts)).filteredChunks, 0);
});
