import {
  assertDimensionId,
  assertWorldName,
  isRegionCoordinate,
  type BiomeMap,
  type DimensionMap,
} from '@violet-map/core/domain';
import type { BlockInfoMap } from '@violet-map/core/assets';
import { hash } from 'node:crypto';
import { bakeStateFile, managedMap, type BakeState } from './managedMap.js';
import { runTerrainWorkers } from './terrainWorkers.js';
import { installSnapshot } from './terrainPaths.js';
import type { BakeRegionJob, BakedRegion } from './bakeRegion.js';
import fs from 'node:fs/promises';
import path from 'node:path';
import { loadCapability } from '../capabilities.js';
import { bakeOptions, type BakeInput, type BakeOptions } from './bakeInput.js';
import {
  TOP_MAP_SCHEMA,
  TOP_MAP_WALL_SCHEMA,
  topMapFormat,
  TOP_MAP_TILE_BLOCKS,
  type TopMapManifest,
  type TopMapRegionManifestEntry,
  type TopMapRegionSourceEntry,
  type TopMapTileSetManifest,
} from '@violet-map/core/formats/top-map';
import {
  dataFileCandidates,
  loadAssetBundleFromDirs,
  loadBlockInfo,
  readColormapFromAssets,
  readJsonFirst,
  readTextureAverageColors,
} from './assetInput.js';

const {
  prepareTopMapRegion,
  topMapAction,
  topMapEnvironment,
  topMapParameters,
  TOPMAP_COLOR_VERSION,
  TOPMAP_LIGHT_VERSION,
} = await loadCapability('@violet-map/resources/top-map');
const { assetDirectoryDigest } = await loadCapability('@violet-map/resources/asset-digest');
const { createWorldSource } = await loadCapability('@violet-map/resources/world-chunks');
const { LocalStorage } = await loadCapability('@violet-map/storage/local');
const { artifactRef, verifyArtifact } = await loadCapability('@violet-map/storage');
const { generateTopMapTile } = await loadCapability('@violet-map/resources/top-map-bake');
const { ByteBudget } = await loadCapability('@violet-map/resources');
const { createAnalysis } = await loadCapability('@violet-renderer/wasm/analysis');

function dimOutDir(out: string, dim: string): string {
  return path.join(out, encodeURIComponent(dim), 'topmap');
}

function tileFile(out: string, dim: string, rx: number, rz: number): string {
  return path.join(dimOutDir(out, dim), `r.${rx}.${rz}.msgpack`);
}

async function readManifest(out: string, world: string): Promise<TopMapManifest> {
  const file = path.join(out, 'manifest.json');
  let text: string;
  try {
    text = await fs.readFile(file, 'utf8');
  } catch (error) {
    if ((error as NodeJS.ErrnoException)?.code !== 'ENOENT') throw error;
    return {
      schema: TOP_MAP_SCHEMA,
      generatedAt: new Date().toISOString(),
      world: path.basename(world),
      dimensions: {},
    };
  }
  let manifest: TopMapManifest;
  try {
    manifest = JSON.parse(text) as TopMapManifest;
  } catch (error) {
    throw new Error(`invalid top-map manifest: ${file}`, { cause: error });
  }
  if (
    !manifest ||
    typeof manifest !== 'object' ||
    (manifest.schema !== TOP_MAP_SCHEMA && manifest.schema !== TOP_MAP_WALL_SCHEMA) ||
    !manifest.dimensions ||
    typeof manifest.dimensions !== 'object' ||
    Array.isArray(manifest.dimensions)
  )
    throw new Error(`unsupported top-map manifest: ${file}`);
  if (manifest.world !== path.basename(world)) throw new Error(`top-map manifest belongs to another world: ${file}`);
  return manifest;
}

async function writeManifest(out: string, manifest: TopMapManifest) {
  manifest.generatedAt = new Date().toISOString();
  await fs.mkdir(out, { recursive: true });
  await fs.writeFile(path.join(out, 'manifest.json'), `${JSON.stringify(manifest, null, 2)}\n`);
}

function updateDimensionManifest(
  manifest: TopMapManifest,
  dim: string,
  patch: Partial<TopMapManifest['dimensions'][string]>,
) {
  const previous = manifest.dimensions[dim] ?? { hasTopMap: false };
  const next = { ...previous, ...patch };
  next.hasTopMap = !!next.topMap && next.topMap.regions.length > 0;
  manifest.dimensions[dim] = next;
  manifest.schema = Object.values(manifest.dimensions).some((d) => d.topMap?.wallColors)
    ? TOP_MAP_WALL_SCHEMA
    : TOP_MAP_SCHEMA;
}

interface Region {
  rx: number;
  rz: number;
}

interface BakeRegionResult {
  entry: TopMapRegionManifestEntry | null;
  source: TopMapRegionSourceEntry;
  wrote: boolean;
  skipped: boolean;
  removed: boolean;
  empty: boolean;
}

async function bakeTopMapRegion(
  region: Region,
  opts: BakeOptions,
  analysis: ReturnType<typeof createAnalysis>,
  previous: TopMapRegionManifestEntry | undefined,
  previousSource: TopMapRegionSourceEntry | undefined,
  force: boolean,
  source: ReturnType<typeof createWorldSource>,
  environment: string,
): Promise<BakeRegionResult> {
  const prepared = await prepareTopMapRegion(source, path.basename(opts.world), opts.dim, region.rx, region.rz, true);
  const hash = topMapAction(prepared.digest, environment, topMapParameters(opts, opts.hasSkyLight));
  const outFile = tileFile(opts.out, opts.dim, region.rx, region.rz);
  if (!force && previousSource?.hash === hash && previousSource.empty) {
    if (previous) await fs.rm(outFile, { force: true });
    return {
      entry: null,
      source: previousSource,
      wrote: false,
      skipped: true,
      removed: previous !== undefined,
      empty: true,
    };
  }
  if (!force && previousSource?.hash === hash && previous?.hash === hash) {
    try {
      const stat = await fs.stat(outFile);
      if (stat.isFile() && stat.size > 0 && previous.artifact) {
        verifyArtifact(previous.artifact, new Uint8Array(await fs.readFile(outFile)));
        return {
          entry: previous,
          source: previousSource,
          wrote: false,
          skipped: true,
          removed: false,
          empty: false,
        };
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
    }
  }
  const entries = prepared.entries;
  if (!entries.size) {
    await fs.rm(outFile, { force: true });
    return {
      entry: null,
      source: { x: region.rx, z: region.rz, hash, empty: true },
      wrote: false,
      skipped: false,
      removed: previous !== undefined,
      empty: true,
    };
  }
  const output = generateTopMapTile(
    entries,
    region,
    opts,
    ({ cx, cz, data }) =>
      analysis.surface(data, cx, cz, opts.hasSkyLight, opts.lightMode === 'rebake', opts.approach === 'bottom'),
    ({ cx, cz, data }, requests) => analysis.walls(data, cx, cz, opts.approach === 'bottom', requests),
  );
  if (!output) {
    await fs.rm(outFile, { force: true });
    return {
      entry: null,
      source: { x: region.rx, z: region.rz, hash, empty: true },
      wrote: false,
      skipped: false,
      removed: previous !== undefined,
      empty: true,
    };
  }
  const outDir = dimOutDir(opts.out, opts.dim);
  await fs.mkdir(outDir, { recursive: true });
  await fs.writeFile(outFile, output);
  return {
    entry: {
      x: region.rx,
      z: region.rz,
      hash,
      artifact: artifactRef(output, 'application/msgpack', topMapFormat(opts.wallColors)),
    },
    source: { x: region.rx, z: region.rz, hash, empty: false },
    wrote: true,
    skipped: false,
    removed: false,
    empty: false,
  };
}

async function analysisInput(assetDirs: string[], blockInfo: BlockInfoMap | undefined, biomes: BiomeMap | null) {
  const bundle = await loadAssetBundleFromDirs(assetDirs);
  const [grass, foliage, avgColors] = await Promise.all([
    biomes ? readColormapFromAssets(assetDirs, 'grass') : null,
    biomes ? readColormapFromAssets(assetDirs, 'foliage') : null,
    Object.keys(bundle.blockstates).length || Object.keys(bundle.models).length
      ? readTextureAverageColors(assetDirs)
      : undefined,
  ]);
  return { bundle, blockInfo, biomes, avgColors, grass, foliage };
}

export async function runBakeTopMap(input: BakeInput) {
  const opts = bakeOptions(input);
  const [blockInfo, biomes] = await Promise.all([
    loadBlockInfo(opts.blockInfo),
    readJsonFirst<BiomeMap>(dataFileCandidates('biomes.json', opts.biomes)),
  ]);
  const environment = topMapEnvironment(await assetDirectoryDigest(opts.assetDirs), blockInfo, biomes);
  const analysis = createAnalysis(await analysisInput(opts.assetDirs, blockInfo, biomes));
  try {
    await bakeRegions(opts, analysis, environment, !!biomes);
  } finally {
    analysis.free();
  }
}

function tileSet(
  opts: BakeOptions,
  environment: string,
  regions: TopMapRegionManifestEntry[],
  sources: TopMapRegionSourceEntry[],
): TopMapTileSetManifest {
  return {
    tileSizeBlocks: TOP_MAP_TILE_BLOCKS,
    ...(opts.wallColors ? { wallColors: true } : {}),
    sampleStride: opts.sampleStride,
    colorStride: opts.colorStride,
    lightStride: opts.lightStride,
    colorVersion: TOPMAP_COLOR_VERSION,
    lightVersion: TOPMAP_LIGHT_VERSION,
    approach: opts.approach,
    lightMode: opts.lightMode,
    format: 'msgpack',
    dependency: { schemaVersion: 1, environment, hasSkyLight: opts.hasSkyLight },
    regions,
    sources,
  };
}

async function bakeRegions(
  opts: BakeOptions,
  analysis: ReturnType<typeof createAnalysis>,
  environment: string,
  hasBiomes: boolean,
) {
  const source = createWorldSource(new LocalStorage(path.dirname(opts.world)), {
    entities: false,
    cache: { regionBytes: 32 * 1024 ** 2, chunkNbtBytes: 0, worldListMs: 0 },
  });
  const coverage = await source.listChunkSourceCoverage(path.basename(opts.world), opts.dim);
  const coords = new Map<string, Region>();
  for (const r of coverage.regions) coords.set(`${r.x},${r.z}`, { rx: r.x, rz: r.z });
  for (const c of coverage.chunks) {
    const rx = Math.floor(c.cx / 32),
      rz = Math.floor(c.cz / 32);
    coords.set(`${rx},${rz}`, { rx, rz });
  }
  const regions = [...coords.values()].sort((a, b) => a.rx - b.rx || a.rz - b.rz).slice(0, opts.limit);
  console.log(`bake-topmap world=${opts.world} dim=${opts.dim} regions=${regions.length} out=${opts.out}`);
  console.log(`  approach=${opts.approach} light=${opts.lightMode}${opts.hasSkyLight ? '' : ' no-sky'}`);
  console.log(`  assets=${opts.assetDirs.join(', ')}`);
  console.log(`  biome colors=${hasBiomes ? 'enabled' : 'fallback'}`);
  const manifest = await readManifest(opts.out, opts.world);
  const previousTopMap = manifest.dimensions[opts.dim]?.topMap;
  const force =
    previousTopMap?.dependency?.environment !== environment ||
    previousTopMap?.dependency?.hasSkyLight !== opts.hasSkyLight ||
    previousTopMap?.format !== 'msgpack' ||
    previousTopMap.tileSizeBlocks !== TOP_MAP_TILE_BLOCKS ||
    !!previousTopMap.wallColors !== opts.wallColors ||
    previousTopMap.sampleStride !== opts.sampleStride ||
    previousTopMap.colorStride !== opts.colorStride ||
    previousTopMap.lightStride !== opts.lightStride ||
    previousTopMap.colorVersion !== TOPMAP_COLOR_VERSION ||
    previousTopMap.lightVersion !== TOPMAP_LIGHT_VERSION ||
    previousTopMap.approach !== opts.approach ||
    previousTopMap.lightMode !== opts.lightMode;
  const previousByKey = new Map<string, TopMapRegionManifestEntry>(
    (force ? [] : (previousTopMap?.regions ?? [])).map((region) => [`${region.x},${region.z}`, region] as const),
  );
  const previousSources = previousTopMap?.sources ?? [];
  const previousSourceByKey = new Map<string, TopMapRegionSourceEntry>(
    (force ? [] : previousSources).map((region) => [`${region.x},${region.z}`, region] as const),
  );
  const currentKeys = new Set<string>(regions.map((region) => `${region.rx},${region.rz}`));
  const nextRegions: TopMapRegionManifestEntry[] = [];
  const nextSources: TopMapRegionSourceEntry[] = [];
  let wrote = 0;
  let skipped = 0;
  let empty = 0;
  let removed = 0;

  await fs.mkdir(dimOutDir(opts.out, opts.dim), { recursive: true });
  for (const previous of previousSources.length ? previousSources : (previousTopMap?.regions ?? [])) {
    const key = `${previous.x},${previous.z}`;
    if (!force && currentKeys.has(key)) continue;
    await fs.rm(tileFile(opts.out, opts.dim, previous.x, previous.z), { force: true });
    removed++;
  }
  const working = new ByteBudget(128 * 1024 ** 2);
  for (const [index, region] of regions.entries()) {
    const release = working.reserve(working.capacity);
    try {
      const key = `${region.rx},${region.rz}`;
      const result = await bakeTopMapRegion(
        region,
        opts,
        analysis,
        previousByKey.get(key),
        previousSourceByKey.get(key),
        force,
        source,
        environment,
      );
      if (result.entry) nextRegions.push(result.entry);
      nextSources.push(result.source);
      if (result.wrote) wrote++;
      if (result.skipped) skipped++;
      if (result.empty) empty++;
      if (result.removed) removed++;
      const action = result.skipped ? 'skip' : result.empty ? 'empty' : result.wrote ? 'write' : 'drop';
      console.log(`  ${index + 1}/${regions.length} ${action} r.${region.rx}.${region.rz}`);
    } finally {
      release();
    }
  }
  updateDimensionManifest(manifest, opts.dim, {
    topMap: tileSet(opts, environment, nextRegions, nextSources),
  });
  await writeManifest(opts.out, manifest);
  console.log(
    `wrote ${path.join(opts.out, 'manifest.json')} (${wrote} updated, ${skipped} unchanged, ${empty} empty, ${removed} removed)`,
  );
}

interface PublishedBakeOptions {
  wallColors?: boolean;
  worldsRoot: string;
  stateDir: string;
  world: string;
  regionDigests: Record<string, string>;
  assetDirs: string[];
  gameData: {
    readBiomes(): Promise<BiomeMap>;
    readDimensions(): Promise<DimensionMap>;
    buildBlockInfo(): Promise<BlockInfoMap>;
  };
}

// A managed export has exactly one verified MCA per region and no overrides.
// Its digest is a cheap invalidation key. Tile action hashes in the manifest
// still use decoded terrain dependencies, identical to an ordinary CLI bake.
export async function bakePublishedTerrain(input: PublishedBakeOptions) {
  const { world, worldsRoot, stateDir, gameData, assetDirs } = input;
  assertWorldName(world);
  const root = path.join(worldsRoot, world);
  const out = path.join(root, '.violet-map', 'top-map');
  const file = bakeStateFile(stateDir, world);
  const [previous, assetDigest, blockInfo, biomes, dimensions] = await Promise.all([
    managedMap(out, stateDir, world).then(async (prior) => {
      await prior?.verifyTiles();
      return prior;
    }),
    assetDirectoryDigest(assetDirs),
    gameData.buildBlockInfo(),
    gameData.readBiomes(),
    gameData.readDimensions(),
  ]);
  const environment = topMapEnvironment(assetDigest, blockInfo, biomes);
  const actions: Record<string, string> = {};
  const manifest: TopMapManifest = {
    world,
    schema: TOP_MAP_SCHEMA,
    generatedAt: new Date().toISOString(),
    dimensions: {},
  };
  const result = { baked: 0, reused: 0, empty: 0, removed: 0, outputBytes: 0 };
  const wallColors =
    input.wallColors ?? Object.values(previous?.map.dimensions ?? {}).some((d) => d.topMap?.wallColors);
  const prior = new Map<string, BakedRegion>();
  for (const [dim, record] of Object.entries(previous?.map.dimensions ?? {})) {
    const bySlot = new Map(record.topMap?.regions.map((entry) => [entry.x + ',' + entry.z, entry]));
    for (const source of record.topMap?.sources ?? []) {
      const entry = bySlot.get(source.x + ',' + source.z);
      if (source.empty ? !entry : entry?.hash === source.hash)
        prior.set(JSON.stringify([world, dim, source.x, source.z]), { source, entry });
    }
  }
  const jobs: BakeRegionJob[] = [];
  const reuse: string[] = [];
  const sets = new Map<string, TopMapTileSetManifest>();
  const record = (dim: string, region: BakedRegion) => {
    const top = sets.get(dim)!;
    top.sources.push(region.source);
    if (region.entry) top.regions.push(region.entry);
    else result.empty++;
  };
  const work = path.dirname(file);
  await fs.mkdir(work, { recursive: true });
  if (!(await fs.lstat(work)).isDirectory()) throw new Error('invalid top-map state directory');
  const staging = await fs.mkdtemp(path.join(work, 'tiles-'));
  try {
    for (const [key, digest] of Object.entries(input.regionDigests)) {
      const [owner, dim, rx, rz] = JSON.parse(key);
      if (owner !== world) continue;
      assertDimensionId(dim);
      if (!isRegionCoordinate(rx) || !isRegionCoordinate(rz)) throw new Error('invalid terrain region');
      const opts = bakeOptions({ world: root, dim, sky: dimensions[dim]?.hasSkyLight ?? true, wallColors });
      opts.assetDirs = assetDirs;
      if (!sets.has(dim)) sets.set(dim, tileSet(opts, environment, [], []));
      actions[key] = topMapAction(digest, environment, topMapParameters(opts, opts.hasSkyLight));
      const old = prior.get(key);
      if (old && previous?.cache.actions[key] === actions[key]) {
        result.reused++;
        record(dim, old);
        if (old.entry) reuse.push(tileFile('', dim, rx, rz));
        continue;
      }
      jobs.push({
        source: path.join(root, 'dimensions', dim.replace(':', '/'), 'region', 'r.' + rx + '.' + rz + '.mca'),
        digest,
        environment,
        rx,
        rz,
        opts,
        outFile: tileFile(staging, dim, rx, rz),
      });
    }
    if (!sets.size) throw new Error('cannot bake a map without terrain');
    result.removed = [...prior.keys()].filter((key) => !(key in actions)).length;
    if (!jobs.length && !result.removed) return result;
    if (jobs.length) {
      const setup = await analysisInput(assetDirs, blockInfo, biomes);
      const baked = await runTerrainWorkers<BakeRegionJob, BakedRegion>('bakeRegion', jobs, setup);
      for (const [i, tile] of baked.entries()) {
        record(jobs[i].opts.dim, tile);
        result.baked++;
        result.outputBytes += tile.entry?.artifact?.bytes ?? 0;
      }
    }
    const order = (a: TopMapRegionManifestEntry, b: TopMapRegionManifestEntry) => a.x - b.x || a.z - b.z;
    for (const [dim, topMap] of [...sets].sort(([a], [b]) => a.localeCompare(b))) {
      topMap.regions.sort(order);
      topMap.sources.sort(order);
      updateDimensionManifest(manifest, dim, { topMap });
    }
    for (const tile of reuse) {
      const output = path.join(staging, tile);
      await fs.mkdir(path.dirname(output), { recursive: true });
      await fs.link(path.join(out, tile), output);
    }
    const data = JSON.stringify(manifest);
    if (Buffer.byteLength(data) > 1024 ** 2) throw new Error('top-map manifest exceeds server budget');
    await fs.writeFile(path.join(staging, 'manifest.json'), data, { flag: 'wx' });
    const next: BakeState = { schema: 1, world, actions, manifest: hash('sha256', data) };
    await installSnapshot(staging, out, !!previous, file, next);
    return result;
  } finally {
    await fs.rm(staging, { recursive: true, force: true });
  }
}
