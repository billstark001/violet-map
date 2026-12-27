import { hash, randomUUID } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { availableParallelism } from 'node:os';
import path from 'node:path';
import { Worker } from 'node:worker_threads';
import { forEachConcurrent } from '@violet-map/core/async';
import {
  assertDimensionId,
  assertWorldName,
  dimensionRegionPaths,
  VANILLA_DIMENSION_IDS,
} from '@violet-map/core/domain';
import { parseRegionFileName } from '@violet-map/core/region';
import { directory, disjoint } from './terrainPaths.js';
import type { TerrainRegionIndex, TerrainRegionJob, TerrainRegionResult } from './terrainRegion.js';

interface TerrainOptions {
  worldsRoot: string;
  stateDir: string;
}

interface SourceRegion {
  file: string;
  dimension: string;
  rx: number;
  rz: number;
  size: number;
  revision: string;
}

interface WorldIndex {
  schema: 1;
  world: string;
  id: string;
  regions: Record<string, TerrainRegionIndex>;
}

function missing(error: unknown) {
  if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
  return undefined;
}

async function roots(opts: TerrainOptions) {
  const worldsRoot = await directory(path.resolve(opts.worldsRoot));
  const state = await directory(path.resolve(opts.stateDir, 'terrain'));
  disjoint(worldsRoot, state);
  return { worldsRoot, state };
}

async function list(dir: string) {
  const stat = await fs.lstat(dir).catch(missing);
  if (!stat) return [];
  if (!stat.isDirectory()) throw new Error('expected a real directory at ' + dir);
  return fs.readdir(dir, { withFileTypes: true });
}

// Discover only Anvil terrain folders. Do not enumerate loose chunk overrides,
// entities, player saves, resource packs or other files at the archive root.
async function discover(save: string) {
  const regions = new Map<string, SourceRegion>();
  const add = async (dimension: string, dir: string) => {
    for (const entry of await list(dir)) {
      const p = parseRegionFileName(entry.name);
      if (!p) continue;
      const file = path.join(dir, entry.name);
      const info = await fs.lstat(file, { bigint: true });
      if (!info.isFile()) throw new Error('expected a regular Anvil file at ' + file);
      if (!info.size) continue;
      if (info.size > 128n * 1024n ** 2n) throw new Error('source region exceeds export budget at ' + file);
      const key = 'dimensions/' + dimension.replace(':', '/') + '/region/r.' + p.x + '.' + p.z + '.mca';
      if (regions.has(key)) throw new Error('ambiguous terrain for ' + key);
      regions.set(key, {
        file,
        dimension,
        rx: p.x,
        rz: p.z,
        size: Number(info.size),
        revision: [info.dev, info.ino, info.size, info.ctimeNs, info.mtimeNs].join(':'),
      });
    }
  };
  for (const dimension of VANILLA_DIMENSION_IDS) {
    const relative = dimensionRegionPaths(dimension)[0];
    if (relative.includes('/')) await list(path.join(save, relative.split('/')[0]));
    await add(dimension, path.join(save, relative));
  }
  const walk = async (dir: string, parts: string[]) => {
    for (const entry of await list(dir)) {
      if (entry.isSymbolicLink()) throw new Error('linked dimension path at ' + dir);
      if (!entry.isDirectory()) continue;
      const child = path.join(dir, entry.name);
      if (entry.name === 'region' && parts.length >= 2) {
        const dimension = parts[0] + ':' + parts.slice(1).join('/');
        assertDimensionId(dimension);
        await add(dimension, child);
      } else await walk(child, [...parts, entry.name]);
    }
  };
  await walk(path.join(save, 'dimensions'), []);
  return regions;
}

function indexPath(state: string, world: string) {
  return path.join(state, hash('sha256', world) + '.json');
}

function digestKey(world: string, file: string) {
  const parts = file.split('/');
  const parsed = parseRegionFileName(parts.at(-1)!);
  if (!parsed || parts.length < 5 || parts[0] !== 'dimensions' || parts.at(-2) !== 'region')
    throw new Error('invalid exported region path');
  const dimension = parts[1] + ':' + parts.slice(2, -2).join('/');
  assertDimensionId(dimension);
  return JSON.stringify([world, dimension, parsed.x, parsed.z]);
}

const marker = '.violet-map/identity.json';

// The private index authorizes replacing only our own filtered output. A missing
// identity, extra file (including a loose override), or link is a hard error.
async function managedWorld(state: string, dest: string, world: string): Promise<WorldIndex | undefined> {
  const saved = await fs.readFile(indexPath(state, world), 'utf8').catch(missing);
  const existing = await fs.lstat(dest).catch(missing);
  if (!existing && !saved) return;
  if (!existing?.isDirectory() || !saved) throw new Error('unmanaged terrain world ' + world);
  const index: WorldIndex = JSON.parse(saved);
  if (index.schema !== 1 || index.world !== world || !index.id || !index.regions)
    throw new Error('invalid terrain state for ' + world);
  const expected = new Set([marker, ...Object.keys(index.regions)]);
  for (const key of Object.keys(index.regions)) digestKey(world, key);
  const dirs = new Set<string>();
  for (const file of expected) {
    for (let dir = path.posix.dirname(file); dir !== '.'; dir = path.posix.dirname(dir)) dirs.add(dir);
  }
  const check = async (prefix: string) => {
    for (const entry of await list(path.join(dest, prefix))) {
      const key = prefix + entry.name;
      if (entry.isDirectory() && dirs.has(key)) await check(key + '/');
      else if (!entry.isFile() || !expected.delete(key))
        throw new Error('unmanaged file in terrain world ' + world + ': ' + key);
    }
  };
  await check('');
  if (expected.size) throw new Error('missing terrain file in ' + world);
  const identity = JSON.parse(await fs.readFile(path.join(dest, marker), 'utf8'));
  if (identity.schema !== 1 || identity.id !== index.id) throw new Error('terrain identity mismatch for ' + world);
  return index;
}

/** Verify other managed worlds before supplying their region digests to a multi-world publication. */
export async function readTerrainDigests(
  opts: TerrainOptions & { excludeWorld?: string },
): Promise<Record<string, string>> {
  const { worldsRoot, state } = await roots(opts);
  const digests: Record<string, string> = {};
  for (const entry of await list(worldsRoot)) {
    if (entry.name === opts.excludeWorld) continue;
    assertWorldName(entry.name);
    const dest = path.join(worldsRoot, entry.name);
    const index = await managedWorld(state, dest, entry.name);
    if (!index) throw new Error('world disappeared during terrain scan');
    await forEachConcurrent(Object.entries(index.regions), 4, async ([file, region]) => {
      const digest = hash('sha256', await fs.readFile(path.join(dest, file)));
      if (digest !== region.digest) throw new Error('exported terrain has been modified in ' + entry.name);
      digests[digestKey(entry.name, file)] = digest;
    });
  }
  return digests;
}

// Limit CPU workers and memory to a small number of regions, independent of world size.
// Hash each source and filtered region, including on a warm run: timestamps alone
// cannot detect same-size edits or a backup restored with original timestamps.
async function filter(jobs: TerrainRegionJob[]) {
  if (jobs.length <= 2) {
    const { filterRegion } = await import('./terrainRegion.js');
    return jobs.map(filterRegion);
  }
  const output: TerrainRegionResult[] = [];
  const threads: Worker[] = [];
  let next = 0;
  const count = Math.min(8, availableParallelism(), jobs.length);
  try {
    await Promise.all(
      Array.from(
        { length: count },
        () =>
          new Promise<void>((resolve, reject) => {
            const dev = import.meta.url.endsWith('.ts');
            const url = new URL(dev ? './terrainRegion.ts' : './terrainRegion.js', import.meta.url);
            const worker = new Worker(url, { execArgv: dev ? ['--conditions=development', '--import', 'tsx'] : [] });
            threads.push(worker);
            let index = next++;
            worker.on('error', reject);
            worker.on('exit', () => reject(new Error('terrain worker exited early')));
            worker.on('message', (result: TerrainRegionResult) => {
              output[index] = result;
              index = next++;
              if (index >= jobs.length) resolve();
              else worker.postMessage(jobs[index]);
            });
            worker.postMessage(jobs[index]);
          }),
      ),
    );
    return output;
  } finally {
    await Promise.all(threads.map((worker) => worker.terminate()));
  }
}

async function install(staging: string, dest: string, prior: boolean, file: string, index: WorldIndex) {
  const pending = file + '.' + randomUUID();
  const backup = staging + '.prior';
  await fs.writeFile(pending, JSON.stringify(index), { flag: 'wx' });
  try {
    if (prior) await fs.rename(dest, backup);
    try {
      await fs.rename(staging, dest);
      try {
        await fs.rename(pending, file);
      } catch (error) {
        await fs.rename(dest, staging);
        throw error;
      }
    } catch (error) {
      if (prior) await fs.rename(backup, dest);
      throw error;
    }
    if (prior) await fs.rm(backup, { recursive: true });
  } finally {
    await fs.rm(pending, { force: true });
  }
}

export async function exportWorldTerrain(opts: TerrainOptions & { from: string; world: string }) {
  const { world } = opts;
  assertWorldName(world);
  const save = await fs.realpath(opts.from);
  const { worldsRoot, state } = await roots(opts);
  for (const dir of [worldsRoot, state]) disjoint(save, dir);
  const dest = path.join(worldsRoot, world);
  const prior = await managedWorld(state, dest, world);
  const source = await discover(save);
  if (!source.size) throw new Error('no terrain regions in source save');
  const entries = [...source.entries()].sort(([, a], [, b]) => b.size - a.size);
  const result = {
    world,
    dimensions: [] as string[],
    regions: 0,
    chunks: 0,
    changedRegions: 0,
    changedChunks: 0,
    filteredChunks: 0,
    removedRegions: 0,
    removedChunks: 0,
    inputBytes: 0,
    outputBytes: 0,
    regionDigests: {} as Record<string, string>,
  };
  const index: WorldIndex = { schema: 1, world, id: prior?.id ?? randomUUID(), regions: {} };
  const dimensions = new Set<string>();
  await fs.mkdir(worldsRoot, { recursive: true });
  await fs.mkdir(state, { recursive: true });
  const staging = await fs.mkdtemp(path.join(path.dirname(worldsRoot), '.violet-terrain-'));
  try {
    const jobs = entries.map(([key, region]) => ({
      sourceFile: region.file,
      outputFile: path.join(staging, key),
      priorFile: prior?.regions[key] ? path.join(dest, key) : undefined,
      prior: prior?.regions[key],
      rx: region.rx,
      rz: region.rz,
    }));
    const filtered = await filter(jobs);
    const after = await discover(save);
    if (source.size !== after.size || entries.some(([key, region]) => after.get(key)?.revision !== region.revision))
      throw new Error('source save changed during export');
    let dirty = false;
    for (let i = 0; i < entries.length; i++) {
      const [key, region] = entries[i];
      const item = filtered[i];
      result.inputBytes += item.inputBytes;
      result.outputBytes += item.outputBytes;
      result.changedChunks += item.changedChunks;
      result.filteredChunks += item.filteredChunks;
      if (!item.index) continue;
      if (item.index.source !== prior?.regions[key]?.source) dirty = true;
      if (item.outputBytes) result.changedRegions++;
      result.removedChunks += item.removedChunks;
      result.regions++;
      result.chunks += Object.keys(item.index.chunks).length;
      result.regionDigests[digestKey(world, key)] = item.index.digest;
      index.regions[key] = item.index;
      dimensions.add(region.dimension);
    }
    if (!result.chunks) throw new Error('no terrain chunks in source save');
    result.dimensions = [...dimensions].sort();
    for (const [key, old] of Object.entries(prior?.regions ?? {}))
      if (!index.regions[key]) {
        result.removedRegions++;
        result.removedChunks += Object.keys(old.chunks).length;
      }
    if (!dirty && !result.removedRegions) return result;
    if (!result.changedRegions && !result.removedRegions) {
      // A timestamp or private payload changed but the filtered archive is identical.
      const file = indexPath(state, world);
      const pending = file + '.' + randomUUID();
      await fs.writeFile(pending, JSON.stringify(index), { flag: 'wx' });
      await fs.rename(pending, file);
      return result;
    }
    for (let i = 0; i < jobs.length; i++) {
      const job = jobs[i];
      if (!filtered[i].index || filtered[i].outputBytes || !job.priorFile) continue;
      await fs.mkdir(path.dirname(job.outputFile), { recursive: true });
      await fs.link(job.priorFile, job.outputFile);
    }
    await fs.mkdir(path.join(staging, '.violet-map'));
    await fs.writeFile(path.join(staging, marker), JSON.stringify({ schema: 1, id: index.id }), { flag: 'wx' });
    await install(staging, dest, !!prior, indexPath(state, world), index);
    return result;
  } finally {
    await fs.rm(staging, { recursive: true, force: true });
  }
}
