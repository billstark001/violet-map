import { hash } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { forEachConcurrent } from '@violet-map/core/async';
import { assertDimensionId, isRegionCoordinate } from '@violet-map/core/domain';
import { parseTopMapManifest } from '@violet-map/core/formats/top-map';

export interface BakeState {
  schema: 1;
  world: string;
  manifest: string;
  actions: Record<string, string>;
}

export function bakeStateFile(stateDir: string, world: string) {
  return path.join(stateDir, 'top-map', hash('sha256', world) + '.json');
}

async function checkFile(file: string, limit: number) {
  const info = await fs.lstat(file);
  if (!info.isFile() || info.size > limit) throw new Error('invalid managed top-map file: ' + file);
  return fs.readFile(file);
}

// Only private-state-bound, digest-verified map files can survive an export.
// Reject symlinks and unknown files before replacing the previous directory.
export async function managedMap(out: string, stateDir: string, world: string) {
  const info = await fs.lstat(out).catch((error) => {
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT') throw error;
    return null;
  });
  if (!info) return null;
  if (!info.isDirectory()) throw new Error('expected a managed top-map directory');
  const cacheFile = bakeStateFile(stateDir, world);
  if (!(await fs.lstat(path.dirname(cacheFile))).isDirectory()) throw new Error('invalid top-map state directory');
  const cache: BakeState = JSON.parse((await checkFile(cacheFile, 1024 ** 2)).toString());
  const bytes = await checkFile(path.join(out, 'manifest.json'), 1024 ** 2);
  if (cache.schema !== 1 || cache.world !== world || hash('sha256', bytes) !== cache.manifest)
    throw new Error('modified or unmanaged top-map manifest');
  const map = parseTopMapManifest(JSON.parse(bytes.toString()));
  if (!map || map.world !== world) throw new Error('invalid managed top-map manifest');
  const tiles = new Map<string, { digest: string; bytes: number }>();
  const dirs = new Set<string>();
  for (const [dim, record] of Object.entries(map.dimensions)) {
    assertDimensionId(dim);
    const encoded = encodeURIComponent(dim);
    for (const entry of record.topMap?.regions ?? []) {
      if (!isRegionCoordinate(entry.x) || !isRegionCoordinate(entry.z) || !entry.artifact)
        throw new Error('invalid managed tile');
      dirs.add(encoded);
      dirs.add(encoded + '/topmap');
      tiles.set(encoded + '/topmap/r.' + entry.x + '.' + entry.z + '.msgpack', entry.artifact);
    }
  }
  const walk = async (prefix: string) => {
    for (const item of await fs.readdir(path.join(out, prefix), { withFileTypes: true })) {
      const file = prefix + item.name;
      if (item.isDirectory() && dirs.has(file)) await walk(file + '/');
      else if (!item.isFile() || (file !== 'manifest.json' && !tiles.has(file)))
        throw new Error('unmanaged top-map file: ' + file);
    }
  };
  await walk('');
  const verifyTiles = async () =>
    forEachConcurrent([...tiles], 4, async ([file, artifact]) => {
      const bytes = await checkFile(path.join(out, file), 16 * 1024 ** 2);
      if (artifact.bytes !== bytes.length || artifact.digest !== hash('sha256', bytes))
        throw new Error('modified top-map tile: ' + file);
    });
  return { cache, map, verifyTiles, files: ['manifest.json', ...tiles.keys()] };
}
