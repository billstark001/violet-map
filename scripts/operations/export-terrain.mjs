import path from 'node:path';
import { lstat, mkdir, mkdtemp, realpath, rename, rm, rmdir, writeFile } from 'node:fs/promises';
import { parseArgs } from 'node:util';
import { pathToFileURL } from 'node:url';
import { createWorldSource } from '../../packages/resources/src/sources/worldChunks.ts';
import { LocalStorage } from '../../packages/storage/src/local.ts';
import { assertDimensionId, assertWorldName, isChunkCoordinate } from '../../packages/core/src/domain.ts';
import { terrainOnly } from '../../packages/core/src/nbt.ts';
import { isWithinDirectory } from '../helpers/filesystem.mjs';

export { terrainOnly };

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
