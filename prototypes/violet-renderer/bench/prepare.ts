// node --conditions=development --import tsx prototypes/violet-renderer/bench/prepare.ts --save <Surv#Vanilla> --jar <minecraft-26.1.2-client.jar>
import assert from 'node:assert/strict';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { parseArgs } from 'node:util';
import {
  AIR,
  AIR_NAMES,
  appendChunkEntities,
  blockStateKey,
  parseChunkColumn,
  type BlockStateRef,
  type WorldEntityRecord,
} from '../../../packages/core/src/domain.ts';
import { parseNbt } from '../../../packages/core/src/nbt.ts';
import { getRegionChunk } from '../../../packages/core/src/region.ts';
import { assetsFor, fixtures, selectAssets } from './prepare-assets.ts';

type Point = [number, number, number];

type Edit = [...Point, number];

type Placed = { id: string; position: Point };

function buffer(origin: Point, size: Point) {
  const [sx, sy, sz] = size;
  return {
    origin,
    size,
    palette: [AIR],
    biomeNames: ['minecraft:plains'],
    cells: Buffer.alloc(sx * sy * sz * 4),
    missingLight: [] as [number, number, boolean, boolean][],
    blockEntities: [] as Placed[],
    entities: [] as (Placed & { yaw: number })[],
  };
}

function cut(x: number, y: number, z: number): Edit[] {
  const cells: Edit[] = [];
  for (let i = 0; i < 8; i++) for (let j = 0; j < 4; j++) cells.push([x + i, y + j, z, 0]);
  return cells;
}

function tower() {
  const data = buffer([0, 0, 0], [64, 48, 64]);
  data.palette.push(
    { name: 'minecraft:bricks', properties: {} },
    { name: 'minecraft:light_blue_stained_glass', properties: {} },
  );
  for (let y = 0; y < 48; y++)
    for (let z = 0; z < 64; z++)
      for (let x = 0; x < 64; x++) {
        const i = 4 * (x + 64 * (z + 64 * y));
        data.cells[i + 3] = 0xf0;
        if (x < 3 || z < 3 || x > 60 || z > 60) continue;
        const end = x === 3 || x === 60;
        const floor = y % 6 === 0 || y === 47;
        const column = x % 8 === 0 && z % 8 === 0;
        if (end || z === 3 || z === 60 || floor || column)
          data.cells[i] = floor || column || y % 6 === 1 || y % 6 === 5 || (end ? z : x) % 6 === 0 ? 1 : 2;
      }
  return {
    ...data,
    camera: { eye: [32 + 110 * Math.sin(0.6), 67, 32 + 110 * Math.cos(0.6)], target: [32, 22, 32], fov: 45 },
    patch: [[42, 28, 60, 0]] as Edit[],
    brush: cut(28, 14, 60),
  };
}

function real(save: string) {
  const world = join(save, 'dimensions', 'minecraft', 'overworld');
  const regions = new Map<string, Buffer>();
  function chunk(dir: 'region' | 'entities', cx: number, cz: number) {
    const file = join(world, dir, 'r.' + (cx >> 5) + '.' + (cz >> 5) + '.mca');
    if (!regions.has(file)) {
      if (dir === 'entities' && !existsSync(file)) return null;
      regions.set(file, readFileSync(file));
    }
    const bytes = getRegionChunk(regions.get(file)!, cx & 31, cz & 31);
    return bytes ? parseNbt(bytes) : null;
  }
  const data = buffer([-96, 48, 48], [64, 64, 64]);
  const [ox, oy, oz] = data.origin,
    [sx, sy, sz] = data.size;
  const states = new Map<string, number>();
  function palette(state: BlockStateRef) {
    if (AIR_NAMES.has(state.name)) return 0;
    const key = blockStateKey(state);
    if (!states.has(key)) states.set(key, data.palette.push(state) - 1);
    return states.get(key)!;
  }
  function inside(e: WorldEntityRecord) {
    return e.x >= ox && e.x < ox + sx && e.y >= oy && e.y < oy + sy && e.z >= oz && e.z < oz + sz;
  }
  for (let u = 0; u < sx; u += 16)
    for (let v = 0; v < sz; v += 16) {
      const cx = (ox + u) / 16,
        cz = (oz + v) / 16;
      const raw = chunk('region', cx, cz);
      assert.ok(raw, 'Missing source chunk ' + [cx, cz]);
      assert.equal(raw.DataVersion, 4790, 'Expected Minecraft 26.1.2');
      const col = parseChunkColumn(raw);
      assert.deepEqual([col.x, col.z], [cx, cz]);
      const sidecar = chunk('entities', cx, cz);
      if (sidecar) appendChunkEntities(col, sidecar);
      for (const { id, x, y, z } of col.blockEntities.filter(inside))
        data.blockEntities.push({ id, position: [x, y, z] });
      for (const { id, x, y, z, yaw } of col.entities.filter(inside))
        data.entities.push({ id, position: [x, y, z], yaw: yaw ?? 0 });
      if (!col.hasStoredSkyLight || !col.hasStoredBlockLight)
        data.missingLight.push([cx, cz, !col.hasStoredSkyLight, !col.hasStoredBlockLight]);
      for (let base = 0; base < sy; base += 16) {
        const sec = col.section(oy + base);
        const ids = sec?.palette.map(palette);
        for (let y = 0; y < 16; y++)
          for (let z = 0; z < 16; z++)
            for (let x = 0; x < 16; x++) {
              const i = 4 * (u + x + sx * (v + z + sz * (base + y)));
              const wy = oy + base + y;
              const biome = col.getBiome(x, wy, z);
              let b = data.biomeNames.indexOf(biome);
              if (b < 0) b = data.biomeNames.push(biome) - 1;
              data.cells.writeUInt16LE(sec && ids ? ids[sec.blockIndex(x, y, z)] : 0, i);
              data.cells[i + 2] = b;
              data.cells[i + 3] = (col.getSkyLight(x, wy, z) << 4) | col.getBlockLight(x, wy, z);
            }
      }
    }
  return {
    ...data,
    worldDataVersion: 4790,
    camera: { eye: [-22, 114, 159], target: [-66, 81, 75], fov: 43 },
    patch: [[-51, 92, 93, 0]] as Edit[],
    brush: cut(-69, 77, 90),
  };
}

const {
  values: { save, jar },
} = parseArgs({ options: { save: { type: 'string' }, jar: { type: 'string' } } });

assert.ok(jar, 'Pass --jar <26.1.2 client JAR> and optionally --save <Surv#Vanilla directory>');

const resources = await assetsFor(jar, '26.1.2');

const cases: [string, ReturnType<typeof tower> | ReturnType<typeof real>][] = [['tower', tower()]];

if (save) cases.push(['real', real(save)]);

for (const [name, data] of cases) {
  const { cells, ...scene } = data;
  const [ox, oy, oz] = scene.origin,
    [sx, , sz] = scene.size;
  const used = new Set<number>(),
    sky = new Set<number>(),
    light = new Set<number>();
  let blocks = 0;
  for (let i = 0; i < cells.length; i += 4) {
    const id = cells.readUInt16LE(i);
    assert.ok(id < scene.palette.length && cells[i + 2] < scene.biomeNames.length);
    used.add(id);
    if (id) blocks++;
    sky.add(cells[i + 3] >> 4);
    light.add(cells[i + 3] & 15);
  }
  assert.ok(scene.biomeNames.length <= 256 && scene.palette.length <= 65536);
  for (const [x, y, z] of [...scene.patch, ...scene.brush]) {
    const offset = 4 * (x - ox + sx * (z - oz + sz * (y - oy)));
    assert.ok(cells.readUInt16LE(offset) > 0, 'Expected a solid wall at ' + [x, y, z]);
  }
  const { png, metadata } = await selectAssets(
    resources,
    scene.palette,
    scene.biomeNames,
    scene.blockEntities,
    scene.entities,
  );
  const out = join(fixtures, name);
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, 'atlas.png'), png);
  writeFileSync(join(out, 'cells.bin'), cells);
  writeFileSync(join(out, 'scene.json'), JSON.stringify({ ...scene, ...metadata }));
  console.log(name, {
    blocks,
    states: used.size,
    palette: scene.palette.length,
    biomes: scene.biomeNames,
    lightLevels: light.size,
    skyLevels: sky.size,
    missingLight: scene.missingLight,
    blockEntities: scene.blockEntities.length,
    entities: scene.entities.length,
    models: Object.keys(metadata.bundle.models).length,
    textures: Object.keys(metadata.atlas).length,
    missing: metadata.missing,
  });
}
