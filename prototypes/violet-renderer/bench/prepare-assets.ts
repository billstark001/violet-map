import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { json } from 'node:stream/consumers';
import { fileURLToPath } from 'node:url';
import { extractMinecraftAssets } from '../../../packages/cli/src/commands/assetArchive.ts';
import { readColormapFromAssets } from '../../../packages/cli/src/commands/assetInput.ts';
import { collectTextureIds, type AssetBundle, type RendererModelDef } from '../../../packages/core/src/assets.ts';
import { defaultDataUrl } from '../../../packages/core/src/defaults.ts';
import { normalizeId, type BiomeMap, type BlockStateRef } from '../../../packages/core/src/domain.ts';
import { resolveBiomeColors } from '../../../packages/render/src/colors.ts';
import { createAssetPack } from '../../../packages/resources/src/assetPack.ts';
import { createGameDataSource } from '../../../packages/resources/src/gameData.ts';

export const fixtures = fileURLToPath(new URL('../results/fixtures/', import.meta.url));

// Some world biomes are absent from the bundled defaults. Use the corresponding
// client definitions for those entries without replacing any project overrides.
async function clientData(jar: string, version: string, defaults: BiomeMap) {
  const { openPromise } = createRequire(new URL('../../../packages/cli/package.json', import.meta.url))('yauzl');
  const archive = await openPromise(jar, { autoClose: false, strictFileNames: true });
  const extra: BiomeMap = {};
  const color = (value: unknown, fallback: number) =>
    typeof value === 'string' && /^#[a-f\d]{6}$/i.test(value) ? parseInt(value.slice(1), 16) : fallback;
  let matched = false;
  try {
    for await (const entry of archive.eachEntry()) {
      if (entry.fileName === 'version.json') {
        const info = (await json(await archive.openReadStreamPromise(entry))) as { id: string; world_version: number };
        matched = info.id === version && info.world_version === 4790;
      }
      const path = /^data\/minecraft\/worldgen\/biome\/([^/]+)\.json$/.exec(entry.fileName);
      if (!path) continue;
      const name = 'minecraft:' + path[1];
      if (defaults[name]) continue;
      const biome = (await json(await archive.openReadStreamPromise(entry))) as {
        temperature: number;
        downfall: number;
        attributes?: Record<string, unknown>;
        effects?: Record<string, unknown>;
      };
      const { temperature, downfall, attributes, effects } = biome;
      if (!Number.isFinite(temperature) || !Number.isFinite(downfall)) continue;
      const base = defaults.default.effects;
      extra[name] = {
        temperature,
        downfall,
        effects: {
          sky_color: color(attributes?.['minecraft:visual/sky_color'], base.sky_color),
          water_color: color(effects?.water_color, base.water_color),
          fog_color: color(attributes?.['minecraft:visual/fog_color'], base.fog_color),
        },
      };
    }
  } finally {
    const closed = once(archive, 'close');
    archive.close();
    await closed;
  }
  if (!matched) throw new Error('The fixture requires a 26.1.2 client JAR with world version 4790');
  return extra;
}

export async function assetsFor(jar: string, dataVersion: string) {
  // The cache is local to the ignored fixture directory. No launcher files are modified.
  const jarDigest = createHash('sha256').update(readFileSync(jar)).digest('hex');
  const cache = join(fixtures, '.assets', jarDigest);
  const ready = join(cache, 'ready');
  const defaults: BiomeMap = JSON.parse(readFileSync(defaultDataUrl('biomes.json'), 'utf8'));
  const additional = await clientData(jar, dataVersion, defaults);
  if (!existsSync(ready)) {
    mkdirSync(cache, { recursive: true });
    await extractMinecraftAssets(jar, cache);
    writeFileSync(ready, jarDigest);
  }
  const dirs = [join(cache, 'assets')];
  const pack = createAssetPack({ assets: { dirs }, cache: { textureBytes: 8 * 1024 * 1024 } });
  const [raw, registry, grass, foliage] = await Promise.all([
    pack.buildAssetBundle(),
    createGameDataSource({
      dataVersion,
      readOverrides: async () => JSON.parse(readFileSync(defaultDataUrl('block-overrides.json'), 'utf8')),
    }).buildBlockInfo(),
    readColormapFromAssets(dirs, 'grass'),
    readColormapFromAssets(dirs, 'foliage'),
  ]);
  const colors = resolveBiomeColors({ ...additional, ...defaults }, grass, foliage);
  return { pack, raw, registry, colors, dataVersion, jarDigest, additional };
}

// Preserve raw JSON and variant order. Only remove unreachable top-level resources.
export async function selectAssets(
  source: Awaited<ReturnType<typeof assetsFor>>,
  palette: BlockStateRef[],
  biomeNames: string[],
  blockEntities: { id: string }[],
  entities: { id: string }[],
) {
  const { raw, registry, colors, pack } = source;
  const names = new Set(palette.map((state) => state.name));
  const infoKeys = new Set(names);
  if (palette.some(({ name, properties }) => properties.waterlogged === 'true' || registry[name]?.waterlogged))
    infoKeys.add('minecraft:water');
  const blockInfo = Object.fromEntries([...infoKeys].filter((id) => registry[id]).map((id) => [id, registry[id]]));
  const bundle: AssetBundle = { blockstates: {}, models: {}, renderers: {}, textureAnimations: {} };
  const missing = {
    models: [] as string[],
    blockInfo: [...infoKeys].filter((id) => !registry[id]),
    blockstates: [...names].filter((id) => !raw.blockstates[id]),
    biomes: biomeNames.filter((id) => !colors[id]),
    textures: [] as string[],
  };
  const visited = new Set<string>();
  function includeModel(value: unknown) {
    if (typeof value !== 'string') return;
    const id = normalizeId(value);
    if (visited.has(id) || id.startsWith('minecraft:builtin/')) return;
    visited.add(id);
    const model = raw.models[id];
    if (!model) {
      missing.models.push(id);
      return;
    }
    bundle.models[id] = model;
    includeModel(model.parent);
  }
  function visit(value: unknown) {
    if (!value || typeof value !== 'object') return;
    for (const [key, item] of Object.entries(value)) {
      if (key === 'model') includeModel(item);
      else visit(item);
    }
  }
  for (const name of names) {
    const state = raw.blockstates[name];
    if (state) {
      bundle.blockstates[name] = state;
      visit(state);
    }
  }
  for (const kind of ['blockEntities', 'entities'] as const) {
    const used = new Set((kind === 'blockEntities' ? blockEntities : entities).map((e) => e.id));
    const definitions: Record<string, RendererModelDef> = {};
    for (const [id, def] of Object.entries(raw.renderers?.[kind] ?? {})) {
      if (!used.has(id)) continue;
      definitions[id] = def;
      visit(def);
    }
    bundle.renderers![kind] = definitions;
  }
  const ids = collectTextureIds(bundle, blockInfo);
  for (const id of ids) {
    const animation = raw.textureAnimations?.[id];
    if (animation) bundle.textureAnimations![id] = animation;
  }
  const work = await pack.prepareTextureAtlas(ids, bundle);
  work.input.normalized.forEach((id, i) => {
    if (id !== '__missing__' && !work.input.textures[i]) missing.textures.push(id);
  });
  const { manifest, png } = await work.generate();
  const metadata = {
    bundle,
    blockInfo,
    atlas: manifest.index,
    textureHasAlpha: manifest.hasAlpha,
    biomes: biomeNames.map((name) => colors[name] ?? colors.default),
    biomeNames,
    clientBiomes: biomeNames.filter((name) => source.additional[name]),
    missing,
    dataVersion: source.dataVersion,
    clientSha256: source.jarDigest,
  };
  return { png, metadata };
}
