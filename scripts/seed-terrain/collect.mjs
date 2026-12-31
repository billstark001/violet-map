import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { gunzipSync, inflateSync } from 'node:zlib';
import { parseNbt, terrainOnly } from '../../packages/core/dist/nbt.js';
import { parseRegionFileName, regionChunkRange, parseRegionChunkRecord } from '../../packages/core/dist/region.js';
import { AIR_NAMES, parseChunkColumn } from '../../packages/core/dist/world.js';

const usage =
  'node scripts/seed-terrain/collect.mjs --regions <filtered-overworld/region> --out <new-file.json> [--mirror-index <world_mirror.sqlite>]';
const ignored =
  /(_leaves|_log|_wood|mushroom_block|_stem|vines?|_flower|_sapling|_bush|_tulip|_orchid|roots|_mushroom|_carpet|_petals|_plant|_torch|tall_grass|short_grass|cactus|dandelion|poppy|seagrass|fern|bamboo|sugar_cane|lily_pad|kelp|snow|dead_bush|leaf_litter|wildflowers|allium|sunflower|lilac|peony|azure_bluet|sweet_berry_bush|hanging_moss)$/;
const natural =
  /^(grass_block|dirt|coarse_dirt|podzol|mycelium|stone|deepslate|gravel|sand|red_sand|sandstone|clay|snow_block|powder_snow|mud|moss_block|ice|packed_ice|water|lava|calcite|granite|andesite|diorite|.*terracotta)$/;

const int32 = (n) => Number.isInteger(n) && n >= -0x80000000 && n <= 0x7fffffff;

async function readSources(filename) {
  const file = fs.realpathSync(filename);
  if (!fs.statSync(file).isFile()) throw new Error('Expected a World Mirror SQLite file');
  for (const suffix of ['-wal', '-journal']) {
    if (fs.existsSync(file + suffix) && fs.statSync(file + suffix).size)
      throw new Error('Use a closed World Mirror snapshot without a pending journal or WAL');
  }
  const { DatabaseSync } = await import('node:sqlite');
  const db = new DatabaseSync(pathToFileURL(file).href + '?mode=ro&immutable=1', { readOnly: true });
  try {
    db.exec('PRAGMA trusted_schema=OFF');
    // World Mirror calls its second horizontal coordinate y.
    const rows = db.prepare(
      "SELECT x, y AS z, update_source AS source FROM chunks WHERE dimension='minecraft:overworld' AND update_source IN ('world_mirror','replay_import')",
    );
    const sources = new Map();
    for (const { x, z, source } of rows.iterate()) {
      const key = x + ',' + z;
      if (!int32(x) || !int32(z) || sources.has(key) || !['world_mirror', 'replay_import'].includes(source))
        throw new Error('Invalid or duplicate World Mirror chunk');
      sources.set(key, source);
    }
    return sources;
  } finally {
    db.close();
  }
}

function read(fd, start, length) {
  const data = Buffer.allocUnsafe(length);
  for (let pos = 0; pos < length;) {
    const n = fs.readSync(fd, data, pos, length - pos, start + pos);
    if (!n) throw new Error('Truncated region');
    pos += n;
  }
  return data;
}

function readColumn(fd, range, cx, cz) {
  const record = parseRegionChunkRecord(read(fd, range.start, range.length), range.length);
  if (!record?.payload.length) throw new Error('Invalid region record');
  const { compression, payload } = record;
  const limit = { maxOutputLength: 16 * 1024 * 1024 };
  const data =
    compression === 1 ? gunzipSync(payload, limit) : compression === 2 ? inflateSync(payload, limit) : payload;
  // Validate coordinates, section layout and packed palette indices before
  // adapting the different modern Java palette spellings for ChunkColumn.
  const raw = parseNbt(terrainOnly(data, cx, cz));
  const name = (e) => (typeof e === 'string' ? e : (e.id ?? e[''] ?? e.Name));
  for (const s of raw.sections) {
    if (s.block_states) s.block_states.palette = s.block_states.palette.map((e) => ({ Name: name(e) }));
    if (s.biomes) s.biomes.palette = s.biomes.palette.map(name);
  }
  return { column: parseChunkColumn(raw), raw };
}

function sample({ column, raw: chunk }, x, z) {
  let raw;
  for (let y = column.maxY - 1; y >= -64; y--) {
    const section = column.section(y);
    if (!section || section.isEmpty) {
      y = (y >> 4) * 16;
      continue;
    }
    const id = column.getBlock(x, y, z).name;
    if (AIR_NAMES.has(id)) continue;
    raw ??= y;
    const b = id.replace(/^minecraft:/, '');
    if (ignored.test(b)) continue;
    if (chunk.VioletBiomesGenerated === 0 || !chunk.sections.some((s) => s.Y === section.y && s.biomes)) return;
    return { y, raw, b, nat: Number(natural.test(b)), biome: column.getBiome(x, y, z).replace(/^minecraft:/, '') };
  }
}

function collectRegion(file, rx, rz, sources, { patches, points }) {
  const fd = fs.openSync(file, 'r');
  try {
    const header = read(fd, 0, 8192);
    const size = fs.fstatSync(fd).size;
    const candidates = [];
    // Pick from complete aligned 4x4 chunk patches using only locations and
    // provenance. Elevation, vegetation and prediction results cannot bias it.
    for (let i = 0; i < 32; i += 4)
      for (let j = 0; j < 32; j += 4) {
        const chunks = [];
        for (let a = i; a < i + 4; a++)
          for (let b = j; b < j + 4; b++) {
            const cx = rx * 32 + a,
              cz = rz * 32 + b;
            const source = sources ? sources.get(cx + ',' + cz) : 'unverified';
            if (!source || !header.readUInt32BE(4 * (a + b * 32))) continue;
            const range = regionChunkRange(header, a, b);
            if (!range || range.start + range.length > size)
              throw new Error('Invalid region location at ' + cx + ',' + cz);
            chunks.push({ cx, cz, source, range });
          }
        if (chunks.length === 16) candidates.push(chunks);
      }
    if (!candidates.length) return;
    const hash = ((rx * 73856093) ^ (rz * 19349663) ^ 5919) >>> 0;
    const chunks = candidates[hash % candidates.length];
    const x = chunks[0].cx * 16,
      z = chunks[0].cz * 16;
    if ([x, z, x + 64, z + 64].some((n) => Math.abs(n) > 30_000_000))
      throw new Error('Patch outside the Overworld sampling range');
    const patch = patches.length;
    patches.push({ rx, rz, x, z });
    for (const { cx, cz, source, range } of chunks) {
      try {
        const column = readColumn(fd, range, cx, cz);
        for (let i = 2; i < 16; i += 4)
          for (let j = 2; j < 16; j += 4) {
            const point = sample(column, i, j);
            if (point) points[cx * 16 + i + ',' + (cz * 16 + j)] = { ...point, patch, source };
          }
      } catch (error) {
        throw new Error('Invalid chunk ' + cx + ',' + cz + ' (' + error.message + ')');
      }
    }
  } finally {
    fs.closeSync(fd);
  }
}

async function main() {
  const {
    values: { regions, out, 'mirror-index': index, help },
  } = parseArgs({
    options: {
      regions: { type: 'string' },
      out: { type: 'string' },
      'mirror-index': { type: 'string' },
      help: { type: 'boolean' },
    },
  });
  if (help) return console.log(usage);
  if (!regions || !out || index === '') throw new Error(usage);
  const dir = fs.realpathSync(regions);
  const relative = path.relative(dir, fs.realpathSync(path.dirname(out)));
  if (!path.isAbsolute(relative) && relative.split(path.sep)[0] !== '..')
    throw new Error('Write outside the region directory');
  if (fs.existsSync(out)) throw new Error('Output already exists');
  const sources = index ? await readSources(index) : null;
  const result = { patches: [], points: {} };
  for (const file of fs
    .readdirSync(dir)
    .filter((name) => name.endsWith('.mca'))
    .sort()) {
    const region = parseRegionFileName(file);
    const full = path.join(dir, file);
    if (!region || file !== 'r.' + region.x + '.' + region.z + '.mca' || !fs.lstatSync(full).isFile())
      throw new Error('Invalid region file ' + file);
    collectRegion(full, region.x, region.z, sources, result);
  }
  const count = Object.keys(result.points).length;
  if (!count) throw new Error('No usable samples in complete 4x4 chunk patches');
  fs.writeFileSync(out, JSON.stringify(result), { flag: 'wx', mode: 0o600 });
  console.log(
    JSON.stringify({ patches: result.patches.length, points: count, skipped: result.patches.length * 256 - count }),
  );
}

main().catch((error) => {
  console.error('collect: ' + error.message);
  process.exitCode = 1;
});
