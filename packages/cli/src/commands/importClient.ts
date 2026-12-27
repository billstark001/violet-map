import { mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { once } from 'node:events';
import path from 'node:path';
import { openPromise } from 'yauzl';
import { defaultDataUrl } from '@violet-map/core/defaults';
import { parseBiomeMap, type DimensionMap } from '@violet-map/core/domain';
import { extractMinecraftAssets } from './assetArchive.js';

function rgb(color: unknown) {
  return typeof color === 'string' && /^#[0-9a-f]{6}$/i.test(color) ? Number.parseInt(color.slice(1), 16) : color;
}

// Read only vanilla map inputs. Keep the client archive and unrelated data
// (including its classes and executable entry points) outside the output.
async function profile(archive: string) {
  const dimensions: DimensionMap = JSON.parse(await readFile(defaultDataUrl('dimensions.json'), 'utf8'));
  const defaults = parseBiomeMap(JSON.parse(await readFile(defaultDataUrl('biomes.json'), 'utf8')));
  const biomes: Record<string, unknown> = { default: defaults.default };
  const missing = new Set(Object.keys(dimensions));
  let version: string | undefined;
  let remaining = 32 * 1024 ** 2;
  const zip = await openPromise(archive, { autoClose: false, strictFileNames: true });
  try {
    for await (const entry of zip.eachEntry()) {
      const biome = /^data\/minecraft\/worldgen\/biome\/([a-z0-9_]+)\.json$/.exec(entry.fileName);
      const dim = /^data\/minecraft\/dimension_type\/(overworld|the_nether|the_end)\.json$/.exec(entry.fileName);
      if (!biome && !dim && entry.fileName !== 'version.json') continue;
      if (entry.uncompressedSize > 2 * 1024 ** 2 || (remaining -= entry.uncompressedSize) < 0)
        throw new Error('client metadata exceeds import budget');
      const chunks: Buffer[] = [];
      for await (const data of await zip.openReadStreamPromise(entry)) chunks.push(Buffer.from(data));
      const value = JSON.parse(Buffer.concat(chunks).toString('utf8'));
      if (dim) {
        const id = 'minecraft:' + dim[1];
        if (!missing.delete(id) || !Number.isFinite(value.ambient_light) || typeof value.has_skylight !== 'boolean')
          throw new Error('invalid client dimension ' + id);
        dimensions[id] = { ...dimensions[id], ambientLight: value.ambient_light, hasSkyLight: value.has_skylight };
      } else if (biome) {
        const id = 'minecraft:' + biome[1];
        if (Object.hasOwn(biomes, id)) throw new Error('duplicate client biome ' + id);
        const { temperature, downfall, effects, attributes } = value;
        biomes[id] = {
          temperature,
          downfall,
          effects: {
            sky_color: rgb(attributes?.['minecraft:visual/sky_color'] ?? effects?.sky_color ?? 0),
            fog_color: rgb(attributes?.['minecraft:visual/fog_color'] ?? effects?.fog_color ?? 0xc0d8ff),
            water_color: rgb(effects?.water_color),
            grass_color: rgb(effects?.grass_color),
            foliage_color: rgb(effects?.foliage_color),
            grass_color_modifier: effects?.grass_color_modifier,
          },
        };
      } else {
        if (version || typeof value.id !== 'string' || !/^\d+(?:\.\d+){1,2}$/.test(value.id))
          throw new Error('expected one release client version');
        version = value.id;
      }
    }
  } finally {
    const closed = once(zip, 'close');
    zip.close();
    await closed;
  }
  if (!version || missing.size || Object.values(dimensions).some((d) => !Object.hasOwn(biomes, d.defaultBiome)))
    throw new Error('incomplete vanilla biome, dimension or version data in client archive');
  return { version, biomes: parseBiomeMap(biomes), dimensions };
}

export async function importClient(archive: string, dir: string) {
  const data = await profile(archive);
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
