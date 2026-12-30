import { Buffer } from 'buffer';
import * as nbt from 'prismarine-nbt';
import { toLongs } from './binary.js';
import { isDimensionId } from './dimensionId.js';
import { BitArray } from './world.js';

type Compound = nbt.Compound['value'];

type Tag = NonNullable<Compound[string]>;

function fields<T extends Record<string, Tag['type']>>(value: Compound, schema: T) {
  const result: Compound = {};
  for (const [name, type] of Object.entries(schema)) {
    if (!Object.hasOwn(value, name)) continue;
    const tag = value[name];
    if (!tag || tag.type !== type) throw new Error('unexpected NBT type for ' + name);
    result[name] = tag;
  }
  return result as Compound & { [K in keyof T]?: Extract<Tag, { type: T[K] }> };
}

// Block and biome identifiers use the same resource-location syntax as dimensions.
function checkName(name: string) {
  if (name.length > 256 || !isDimensionId(name)) throw new Error('invalid palette name');
}

// 4790 uses Name/Properties. 5023 supports strings, strings wrapped in
// compounds under an empty key, and id/properties records in the same list.
function paletteEntry(item: Compound, biomes: boolean): Compound {
  const state = fields(item, { Name: 'string', id: 'string', '': 'string' });
  const names = Object.values(state);
  if (names.length !== 1 || names[0]?.type !== 'string') throw new Error('expected one palette name');
  checkName(names[0].value);
  if (biomes) return state;
  const keys = ['Properties', 'properties'].filter((key) => Object.hasOwn(item, key));
  if (!keys.length) return state;
  const key = keys[0];
  if (keys.length !== 1 || item[key]?.type !== 'compound') throw new Error('invalid block properties');
  const properties = Object.entries(item[key].value).filter(
    (entry): entry is [string, Tag] =>
      !!entry[1] && ['string', 'byte', 'short', 'int', 'long', 'float', 'double'].includes(entry[1].type),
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

// Some modern chunks (e.g. DataVersion 5141) store 16^3 biome samples.
// The map consumes one sample per 4^3 cell. Select its center in YZX order
// and repack the indices without copying unused source words or padding.
function reduceBiomes(data: nbt.LongArray, count: number, bits: number) {
  const indices = new BitArray(bits, toLongs(data.value));
  for (let i = 0; i < 4096; i++) if (indices.get(i) >= count) throw new Error('invalid palette index');
  const perWord = Math.floor(64 / bits);
  const words = Array<bigint>(Math.ceil(64 / perWord)).fill(0n);
  for (let i = 0; i < 64; i++) {
    const x = (i & 3) * 4 + 2;
    const z = ((i >> 2) & 3) * 4 + 2;
    const y = (i >> 4) * 4 + 2;
    words[Math.floor(i / perWord)] |= BigInt(indices.get(y * 256 + z * 16 + x)) << BigInt((i % perWord) * bits);
  }
  data.value = words.map((v) => [Number(BigInt.asIntN(32, v >> 32n)), Number(BigInt.asIntN(32, v))]);
}

function stripPalette(tag: Tag, biomes: boolean): nbt.Compound {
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
  if (entries.type === 'string') (entries.value as string[]).forEach(checkName);
  else entries.value = (entries.value as Compound[]).map((item) => paletteEntry(item, biomes));
  // Non-spanning packed indices must account for the complete section and
  // cannot carry extra words from a different payload.
  const count = entries.value.length;
  const bits = Math.max(biomes ? 1 : 4, Math.ceil(Math.log2(count)));
  const words = count === 1 ? 0 : Math.ceil(cells / Math.floor(64 / bits));
  if (biomes && count > 1 && data.data?.value.length === Math.ceil(4096 / Math.floor(64 / bits)))
    reduceBiomes(data.data, count, bits);
  if ((data.data?.value.length ?? 0) !== words) throw new Error('invalid packed palette length');
  if (words && count !== 2 ** bits) {
    const indices = new BitArray(bits, toLongs(data.data!.value));
    for (let i = 0; i < cells; i++) if (indices.get(i) >= count) throw new Error('invalid palette index');
  }
  return { type: 'compound', value: data };
}

// Keep in sync with renderer/core/src/mca/nbt.rs. noise_biomes contains
// intermediate data, before the final section palettes have been populated.
function biomesGenerated(root: Compound): 0 | 1 | undefined {
  const status = root.Status;
  if (!status) {
    const prior = root.VioletBiomesGenerated;
    if (prior?.type === 'byte' && (prior.value === 0 || prior.value === 1)) return prior.value;
    return;
  }
  if (status.type !== 'string') return;
  switch (status.value.replace(/^minecraft:/, '')) {
    case 'empty':
    case 'structure_starts':
    case 'structure_references':
    case 'noise_biomes':
      return 0;
    case 'biomes':
    case 'noise':
    case 'surface':
    case 'carvers':
    case 'terrain':
    case 'features':
    case 'initialize_light':
    case 'light':
    case 'spawn':
    case 'full':
      return 1;
  }
}

// Rebuild each compound so no entity, block entity or unrelated mod tree is copied.
export function terrainOnly(raw: Uint8Array, cx: number, cz: number) {
  const root = nbt.parseUncompressed(Buffer.from(raw.buffer, raw.byteOffset, raw.byteLength));
  if (root.type !== 'compound') throw new Error('invalid chunk root');
  const clean = fields(root.value, {
    DataVersion: 'int',
    xPos: 'int',
    yPos: 'int',
    zPos: 'int',
    isLightOn: 'byte',
    sections: 'list',
  });
  const generated = biomesGenerated(root.value);
  if (generated !== undefined) clean.VioletBiomesGenerated = { type: 'byte', value: generated };
  // Empty End columns can carry an explicit TAG_End list. A Y-only
  // section represents their empty terrain in both renderer backends.
  if (clean.sections?.value.value.length === 0 && ['end', 'compound'].includes(clean.sections.value.type)) {
    const y = clean.yPos?.value ?? 0;
    if (y < -128 || y > 127) throw new Error('invalid empty column Y');
    clean.sections.value = { type: 'compound', value: [{ Y: { type: 'byte', value: y } }] };
  }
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
  sections.value = (sections.value as Compound[]).map((section) => {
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
