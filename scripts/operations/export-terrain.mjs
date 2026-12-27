import { createRequire } from 'node:module';
import path from 'node:path';
import { lstat, mkdir, mkdtemp, realpath, rename, rm, rmdir, writeFile } from 'node:fs/promises';
import { parseArgs } from 'node:util';
import { pathToFileURL } from 'node:url';
import { createWorldSource } from '../../packages/resources/src/sources/worldChunks.ts';
import { LocalStorage } from '../../packages/storage/src/local.ts';
import {
  assertDimensionId,
  assertWorldName,
  BitArray,
  isChunkCoordinate,
  isDimensionId,
} from '../../packages/core/src/domain.ts';
import { toLongs } from '../../packages/core/src/binary.ts';
import { isWithinDirectory } from '../helpers/filesystem.mjs';

const nbt = createRequire(new URL('../../packages/core/package.json', import.meta.url))('prismarine-nbt');

function fields(value, schema) {
  const result = {};
  for (const [name, type] of Object.entries(schema)) {
    if (!Object.hasOwn(value, name)) continue;
    const tag = value[name];
    if (tag.type !== type) throw new Error('unexpected NBT type for ' + name);
    result[name] = tag;
  }
  return result;
}

// Block and biome identifiers use the same resource-location syntax as dimensions.
function checkName(name) {
  if (name.length > 256 || !isDimensionId(name)) throw new Error('invalid palette name');
}

// 4790 uses Name/Properties. 5023 supports strings, strings wrapped in
// compounds under an empty key, and id/properties records in the same list.
function paletteEntry(item, biomes) {
  const state = fields(item, { Name: 'string', id: 'string', '': 'string' });
  const names = Object.values(state);
  if (names.length !== 1) throw new Error('expected one palette name');
  checkName(names[0].value);
  if (biomes) return state;
  const keys = ['Properties', 'properties'].filter((key) => Object.hasOwn(item, key));
  if (!keys.length) return state;
  const key = keys[0];
  if (keys.length !== 1 || item[key].type !== 'compound') throw new Error('invalid block properties');
  const properties = Object.entries(item[key].value).filter(([, v]) =>
    ['string', 'byte', 'short', 'int', 'long', 'float', 'double'].includes(v.type),
  );
  // Only short state tokens can survive. Reject arbitrary text disguised as
  // a state rather than silently changing the model used for that block.
  const token = /^[a-z0-9_.-]{1,128}$/;
  if (
    properties.length > 64 ||
    properties.some(([k, v]) => !token.test(k) || (v.type === 'string' && !token.test(v.value)))
  )
    throw new Error('invalid block property token or count');
  state[key] = { type: 'compound', value: Object.fromEntries(properties) };
  return state;
}

function stripPalette(tag, biomes) {
  if (tag.type !== 'compound') throw new Error('invalid palette container');
  const data = fields(tag.value, { data: 'longArray', palette: 'list' });
  const entries = data.palette?.value;
  const cells = biomes ? 64 : 4096;
  if (
    !entries ||
    !['string', 'compound'].includes(entries.type) ||
    !entries.value.length ||
    entries.value.length > cells
  )
    throw new Error('invalid palette');
  if (entries.type === 'string') entries.value.forEach(checkName);
  else entries.value = entries.value.map((item) => paletteEntry(item, biomes));
  // Non-spanning packed indices must account for the complete section and
  // cannot carry extra words from a different payload.
  const count = entries.value.length;
  const bits = Math.max(biomes ? 1 : 4, Math.ceil(Math.log2(count)));
  const words = count === 1 ? 0 : Math.ceil(cells / Math.floor(64 / bits));
  if ((data.data?.value.length ?? 0) !== words) throw new Error('invalid packed palette length');
  if (words) {
    const indices = new BitArray(bits, toLongs(data.data.value));
    for (let i = 0; i < cells; i++) if (indices.get(i) >= count) throw new Error('invalid palette index');
  }
  return { type: 'compound', value: data };
}

// Rebuild each compound so no entity, block entity or unrelated mod tree is copied.
export function terrainOnly(raw, cx, cz) {
  const root = nbt.parseUncompressed(Buffer.from(raw));
  if (root.type !== 'compound') throw new Error('invalid chunk root');
  const clean = fields(root.value, {
    DataVersion: 'int',
    xPos: 'int',
    yPos: 'int',
    zPos: 'int',
    isLightOn: 'byte',
    sections: 'list',
  });
  const sections = clean.sections?.value;
  if (
    clean.xPos?.value !== cx ||
    clean.zPos?.value !== cz ||
    sections?.type !== 'compound' ||
    !sections.value.length ||
    sections.value.length > 256
  )
    throw new Error('expected a modern Java chunk at ' + cx + ',' + cz);
  const seen = new Set();
  sections.value = sections.value.map((section) => {
    const safe = fields(section, { Y: 'byte', SkyLight: 'byteArray', BlockLight: 'byteArray' });
    if (!safe.Y || seen.has(safe.Y.value)) throw new Error('missing or duplicate section Y');
    seen.add(safe.Y.value);
    for (const light of [safe.SkyLight, safe.BlockLight])
      if (light && light.value.length !== 2048) throw new Error('invalid section light length');
    if (section.block_states) safe.block_states = stripPalette(section.block_states, false);
    if (section.biomes) safe.biomes = stripPalette(section.biomes, true);
    return safe;
  });
  return nbt.writeUncompressed({ name: '', type: 'compound', value: clean });
}

export async function exportTerrain({ source, out, dimension = 'minecraft:overworld', bounds }) {
  assertDimensionId(dimension);
  const limits = bounds.split(',').map((v) => (/^-?\d+$/.test(v) ? Number(v) : NaN));
  const [x0, z0, x1, z1] = limits;
  if (limits.length !== 4 || !limits.every(isChunkCoordinate) || x1 < x0 || z1 < z0)
    throw new Error('expected inclusive chunk bounds x0,z0,x1,z1');
  const save = await realpath(source);
  const world = path.basename(save);
  const parent = await realpath(path.dirname(path.resolve(out)));
  const dest = path.join(parent, path.basename(path.resolve(out)));
  assertWorldName(world);
  assertWorldName(path.basename(dest));
  if (isWithinDirectory(save, dest)) throw new Error('output inside save');
  if (
    await lstat(dest).catch((error) => {
      if (error.code !== 'ENOENT') throw error;
    })
  )
    throw new Error('output already exists');
  const reader = createWorldSource(new LocalStorage(path.dirname(save)), {
    entities: false,
    cache: { regionBytes: 0, chunkNbtBytes: 0, worldListMs: 0 },
  });

  // A staging directory has no "chunks" child, so a reader cannot discover it
  // as a world. Reserve the final name exclusively, even for competing exports.
  const staging = await mkdtemp(path.join(parent, '.violet-tmp-terrain-'));
  let chunks = 0,
    inputBytes = 0,
    outputBytes = 0;
  try {
    const folder = path.join(staging, encodeURIComponent(dimension));
    await mkdir(folder);
    for (let cz = z0; cz <= z1; cz++)
      for (let cx = x0; cx <= x1; cx++) {
        const [chunk] = await reader.readChunks(world, dimension, [{ cx, cz }]);
        if (!chunk) continue;
        const data = terrainOnly(chunk.data, cx, cz);
        await writeFile(path.join(folder, 'c.' + cx + '.' + cz + '.nbt'), data, { flag: 'wx' });
        chunks++;
        inputBytes += chunk.data.length;
        outputBytes += data.length;
      }
    if (!chunks) throw new Error('no terrain in selection');
    await mkdir(dest);
    try {
      await rename(staging, path.join(dest, 'chunks'));
    } catch (error) {
      await rmdir(dest);
      throw error;
    }
  } catch (error) {
    await rm(staging, { recursive: true, force: true });
    throw error;
  }
  return { chunks, inputBytes, outputBytes };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { values } = parseArgs({
    options: {
      source: { type: 'string' },
      out: { type: 'string' },
      bounds: { type: 'string' },
      dimension: { type: 'string' },
    },
  });
  if (!values.source || !values.out || !values.bounds)
    throw new Error('expected --source SAVE --out NEW_WORLD --bounds=x0,z0,x1,z1 [--dimension ID]');
  console.log(await exportTerrain(values));
}
