import { mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { once } from 'node:events';
import path from 'node:path';
import { openPromise } from 'yauzl';
import { defaultDataUrl } from '@violet-map/core/defaults';
import {
  parseBiomeMap,
  parseDimensionMap,
  type DimensionMap,
  type VisualAttributes,
  type VisualTrack,
} from '@violet-map/core/domain';
import { extractMinecraftAssets } from './assetArchive.js';

function rgb(color: unknown) {
  return typeof color === 'string' && /^#[0-9a-f]{6}$/i.test(color) ? Number.parseInt(color.slice(1), 16) : color;
}

const HOME = {
  'minecraft:overworld': 'minecraft:plains',
  'minecraft:the_nether': 'minecraft:nether_wastes',
  'minecraft:the_end': 'minecraft:the_end',
} as const;

const visualPrefix = 'minecraft:visual/';

function numeric(field: string, raw: unknown): number {
  const color = field.endsWith('_color') || field.endsWith('_tint');
  const value = color ? rgb(raw) : raw;
  if (typeof value !== 'number' || !Number.isFinite(value)) throw new Error('invalid visual attribute ' + field);
  if (color && (!Number.isInteger(value) || value < 0 || value > 0xffffff))
    throw new Error('invalid visual color ' + field);
  return value;
}

// Resolve tag membership once at import. No timeline JSON or tag lookups in a frame.
function timelineTracks(source: unknown, tags: Map<string, string[]>, tracks: Map<string, VisualTrack[]>) {
  const active = new Set<string>(),
    seen = new Set<string>();
  function collect(id: string) {
    if (typeof id !== 'string' || !id) throw new Error('invalid client timeline reference');
    if (active.has(id)) throw new Error('cyclic client timeline ' + id);
    if (seen.has(id)) return;
    seen.add(id);
    if (!id.startsWith('#')) {
      if (!tracks.has(id)) throw new Error('missing client timeline ' + id);
      return;
    }
    const entries = tags.get(id.slice(1));
    if (!entries) throw new Error('missing client timeline tag ' + id);
    active.add(id);
    entries.forEach(collect);
    active.delete(id);
  }
  for (const id of Array.isArray(source) ? source : source === undefined ? [] : [source]) collect(id);
  return Array.from(seen).flatMap((id) => tracks.get(id) ?? []);
}

export async function readClientProfile(archive: string) {
  const defaults: VisualAttributes = JSON.parse(await readFile(defaultDataUrl('environment.json'), 'utf8'));
  const dimensions: DimensionMap = {};
  const biomes: Record<string, unknown> = {};
  const tags = new Map<string, string[]>(),
    tracks = new Map<string, VisualTrack[]>(),
    links = new Map<string, unknown>();
  const visual = (attrs: Record<string, unknown> = {}) => {
    const out: Partial<VisualAttributes> & { waterFogMultiplier?: number } = {};
    for (const field of Object.keys(defaults) as (keyof VisualAttributes)[]) {
      const raw = attrs[visualPrefix + field];
      if (raw === undefined) continue;
      if (
        field === 'water_fog_end_distance' &&
        typeof raw === 'object' &&
        raw &&
        'modifier' in raw &&
        raw.modifier === 'multiply' &&
        'argument' in raw
      )
        out.waterFogMultiplier = numeric(field, raw.argument);
      else out[field] = numeric(field, raw);
    }
    return out;
  };
  let version: string | undefined;
  let remaining = 32 * 1024 ** 2;
  const zip = await openPromise(archive, { autoClose: false, strictFileNames: true });
  try {
    for await (const entry of zip.eachEntry()) {
      const match =
        /^data\/minecraft\/(worldgen\/biome|dimension_type|timeline|tags\/timeline)\/([a-z0-9_]+)\.json$/.exec(
          entry.fileName,
        );
      if (!match && entry.fileName !== 'version.json') continue;
      if (entry.uncompressedSize > 2 * 1024 ** 2 || (remaining -= entry.uncompressedSize) < 0)
        throw new Error('client metadata exceeds import budget');
      const chunks: Buffer[] = [];
      for await (const data of await zip.openReadStreamPromise(entry)) chunks.push(Buffer.from(data));
      const value = JSON.parse(Buffer.concat(chunks).toString('utf8'));
      const id = 'minecraft:' + match?.[2];
      if (!match) {
        if (version || typeof value.id !== 'string' || !/^\d+(?:\.\d+){1,2}$/.test(value.id))
          throw new Error('expected one release client version');
        version = value.id;
      } else if (match[1] === 'dimension_type') {
        if (!Object.hasOwn(HOME, id)) continue;
        if (dimensions[id] || typeof value.has_skylight !== 'boolean')
          throw new Error('invalid client dimension ' + id);
        if (!Object.hasOwn(value.attributes ?? {}, visualPrefix + 'ambient_light_color'))
          throw new Error('missing visual environment attributes in ' + id + '. Use a Java 26.x client.');
        dimensions[id] = {
          defaultBiome: HOME[id as keyof typeof HOME],
          hasSkyLight: value.has_skylight,
          cardinalLight: value.cardinal_light ?? 'default',
          sky: value.skybox === 'none' ? 'nether' : value.skybox === 'end' ? 'end' : 'normal',
          visual: { ...defaults, ...visual(value.attributes) },
          tracks: [],
        };
        links.set(id, value.timelines);
      } else if (match[1] === 'worldgen/biome') {
        if (Object.hasOwn(biomes, id)) throw new Error('duplicate client biome ' + id);
        const { temperature, downfall, effects, attributes } = value;
        biomes[id] = {
          temperature,
          downfall,
          effects: {
            ...visual(attributes),
            water_color: rgb(effects?.water_color),
            grass_color: rgb(effects?.grass_color),
            foliage_color: rgb(effects?.foliage_color),
            grass_color_modifier: effects?.grass_color_modifier,
          },
        };
      } else if (match[1] === 'tags/timeline') {
        if (tags.has(id)) throw new Error('duplicate client timeline tag ' + id);
        if (!Array.isArray(value.values)) throw new Error('invalid client timeline tag ' + id);
        tags.set(id, value.values);
      } else {
        if (tracks.has(id)) throw new Error('duplicate client timeline ' + id);
        const selected: VisualTrack[] = [];
        for (const field of Object.keys(defaults) as (keyof VisualAttributes)[]) {
          const track = value.tracks?.[visualPrefix + field];
          if (!track) continue;
          const modifier = track.modifier ?? 'override',
            period = value.period_ticks;
          if (
            !['multiply', 'override'].includes(modifier) ||
            !Number.isSafeInteger(period) ||
            period <= 0 ||
            !Array.isArray(track.keyframes) ||
            !track.keyframes.length
          )
            throw new Error('invalid client track ' + field);
          let previous = -1;
          const keyframes = track.keyframes.map((k: { ticks: number; value: unknown }) => {
            if (!Number.isSafeInteger(k.ticks) || k.ticks <= previous || k.ticks >= period)
              throw new Error('invalid keyframe time for ' + field);
            previous = k.ticks;
            return { ticks: k.ticks, value: numeric(field, k.value) };
          });
          selected.push({ field, period, modifier, keyframes });
        }
        tracks.set(id, selected);
      }
    }
  } finally {
    const closed = once(zip, 'close');
    zip.close();
    await closed;
  }
  if (
    !version ||
    Object.keys(dimensions).length !== Object.keys(HOME).length ||
    Object.values(dimensions).some((d) => !biomes[d.defaultBiome])
  )
    throw new Error('incomplete vanilla biome, dimension or version data in client archive');
  for (const [id, dim] of Object.entries(dimensions)) dim.tracks = timelineTracks(links.get(id), tags, tracks);
  return {
    version,
    biomes: parseBiomeMap({ default: biomes[HOME['minecraft:overworld']], ...biomes }),
    dimensions: parseDimensionMap(dimensions),
  };
}

export async function importClient(archive: string, dir: string) {
  const data = await readClientProfile(archive);
  const root = path.resolve(dir);
  await mkdir(root);
  try {
    const folder = path.join(root, 'versions', data.version);
    await mkdir(folder, { recursive: true });
    for (const file of ['biomes', 'dimensions'] as const)
      await writeFile(path.join(folder, file + '.json'), JSON.stringify(data[file], null, 2) + '\n', { flag: 'wx' });
    await extractMinecraftAssets(archive, root);
    return { minecraft: { version: data.version }, data: { dir: root }, assets: { dirs: [path.join(root, 'assets')] } };
  } catch (error) {
    await rm(root, { recursive: true, force: true });
    throw error;
  }
}
