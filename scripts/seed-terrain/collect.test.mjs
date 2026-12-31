import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { deflateSync, gzipSync } from 'node:zlib';

const nbt = createRequire(new URL('../../packages/core/package.json', import.meta.url))('prismarine-nbt');
const script = fileURLToPath(new URL('collect.mjs', import.meta.url));

function fixture(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'violet-reference-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const regions = path.join(dir, 'region');
  const out = path.join(dir, 'reference.json');
  const index = path.join(dir, 'mirror #1.sqlite');
  fs.mkdirSync(regions);
  const file = path.join(regions, 'r.-1.0.mca');
  const region = Buffer.alloc(18 * 4096);
  const section = (y, name) => ({
    Y: nbt.byte(y),
    block_states: nbt.comp({ palette: nbt.list(nbt.comp([{ id: nbt.string('minecraft:' + name) }])) }),
    biomes: nbt.comp({ palette: nbt.list(nbt.string(['minecraft:forest'])) }),
  });
  for (let i = 0; i < 16; i++) {
    const x = 28 + (i % 4),
      z = Math.floor(i / 4);
    const chunk = nbt.writeUncompressed(
      nbt.comp({
        xPos: nbt.int(x - 32),
        zPos: nbt.int(z),
        sections: nbt.list(nbt.comp([section(-1, 'stone'), section(0, 'oak_leaves')])),
      }),
    );
    const data = i % 3 === 0 ? gzipSync(chunk) : i % 3 === 1 ? deflateSync(chunk) : chunk;
    const offset = (i + 2) * 4096;
    region.writeUInt32BE((i + 2) * 256 + 1, (x + z * 32) * 4);
    region.writeUInt32BE(data.length + 1, offset);
    region[offset + 4] = (i % 3) + 1;
    data.copy(region, offset + 5);
  }
  fs.writeFileSync(file, region);
  const run = (...args) =>
    spawnSync(process.execPath, [script, '--regions', regions, '--out', out, ...args], { encoding: 'utf8' });
  return { run, out, index, file, region };
}

test('samples the centers of negative-coordinate cells and preserves existing files', (t) => {
  const { run, file, out, region } = fixture(t);
  const result = run();
  assert.equal(result.status, 0, result.stderr);
  const original = fs.readFileSync(out, 'utf8');
  const { patches, points } = JSON.parse(original);
  assert.deepEqual(patches, [{ rx: -1, rz: 0, x: -64, z: 0 }]);
  assert.equal(Object.keys(points).length, 256);
  for (let x = -62; x < 0; x += 4)
    for (let z = 2; z < 64; z += 4)
      assert.deepEqual(points[x + ',' + z], {
        y: -1,
        raw: 15,
        b: 'stone',
        nat: 1,
        biome: 'forest',
        patch: 0,
        source: 'unverified',
      });
  assert.match(run().stderr, /already exists/);
  assert.equal(fs.readFileSync(out, 'utf8'), original);
  assert.deepEqual(fs.readFileSync(file), region);
});

test('requires a complete patch of captured or replayed Overworld chunks when an index is supplied', (t) => {
  const { run, index, out } = fixture(t);
  const query = (sql) => {
    const db = new DatabaseSync(index);
    try {
      db.exec(sql);
    } finally {
      db.close();
    }
  };
  query(`
    CREATE TABLE chunks(x, y, dimension, update_source);
    WITH xs(x) AS (VALUES (-4), (-3), (-2), (-1)), zs(z) AS (VALUES (0), (1), (2), (3))
    INSERT INTO chunks SELECT x, z, 'minecraft:overworld', 'world_mirror' FROM xs CROSS JOIN zs;
    UPDATE chunks SET update_source='seed_generated' WHERE x=-4;
    INSERT INTO chunks VALUES (-4, 0, 'minecraft:the_nether', 'world_mirror');
  `);
  assert.match(run('--mirror-index', index).stderr, /No usable samples/);
  assert.ok(!fs.existsSync(out));
  query("UPDATE chunks SET update_source='replay_import' WHERE x=-4 AND dimension='minecraft:overworld'");
  const before = fs.readFileSync(index);
  const result = run('--mirror-index', index);
  assert.equal(result.status, 0, result.stderr);
  const { points } = JSON.parse(fs.readFileSync(out, 'utf8'));
  assert.equal(points['-62,2'].source, 'replay_import');
  assert.equal(points['-2,2'].source, 'world_mirror');
  assert.deepEqual(fs.readFileSync(index), before);
});

test('rejects mismatched NBT coordinates without leaving a partial reference', (t) => {
  const { run, file, region, out } = fixture(t);
  region.writeUInt32BE(3 * 256 + 1, 28 * 4);
  fs.writeFileSync(file, region);
  assert.match(run().stderr, /Invalid chunk -4,0/);
  assert.ok(!fs.existsSync(out));
});
