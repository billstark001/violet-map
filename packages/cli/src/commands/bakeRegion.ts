import { hash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { parentPort, workerData } from 'node:worker_threads';
import { inflateSync } from 'node:zlib';
import { getRegionChunkRecord } from '@violet-map/core/region';
import {
  topMapFormat,
  type TopMapRegionManifestEntry,
  type TopMapRegionSourceEntry,
} from '@violet-map/core/formats/top-map';
import type { AnalysisInput } from '@violet-renderer/wasm/analysis';
import type { BakeOptions } from './bakeInput.js';
import { loadCapability } from '../capabilities.js';

export interface BakeRegionJob {
  source: string;
  digest: string;
  outFile: string;
  environment: string;
  rx: number;
  rz: number;
  opts: BakeOptions;
}

export interface BakedRegion {
  entry?: TopMapRegionManifestEntry;
  source: TopMapRegionSourceEntry;
}

const { artifactRef } = await loadCapability('@violet-map/storage');
const { topMapAction, topMapParameters, topMapTerrainDigest } = await loadCapability('@violet-map/resources/top-map');
const { generateTopMapTile } = await loadCapability('@violet-map/resources/top-map-bake');
const { createAnalysis } = await loadCapability('@violet-renderer/wasm/analysis');

// Each worker retains one renderer and model cache across regions. Keep only
// 2 KiB of samples per present chunk, never a whole region of decoded NBT.
function bake(job: BakeRegionJob, analysis: ReturnType<typeof createAnalysis>): BakedRegion {
  const { rx, rz, opts, outFile } = job;
  const region = readFileSync(job.source);
  if (hash('sha256', region) !== job.digest) throw new Error('terrain changed before map bake: ' + job.source);
  const columns = new Map<string, { cx: number; cz: number; data: Uint8Array }>();
  const digests = new Map<number, string>();
  for (let slot = 0; slot < 1024; slot++) {
    const record = getRegionChunkRecord(region, slot & 31, slot >> 5);
    if (!record) continue;
    if (record.compression !== 2) throw new Error('expected a zlib filtered terrain column');
    const nbt = inflateSync(record.payload, { maxOutputLength: 16 * 1024 ** 2 });
    digests.set(slot, hash('sha256', nbt));
    const cx = rx * 32 + (slot & 31),
      cz = rz * 32 + (slot >> 5);
    const data = analysis.surface(
      nbt,
      cx,
      cz,
      opts.hasSkyLight,
      opts.lightMode === 'rebake',
      opts.approach === 'bottom',
    );
    columns.set(cx + ',' + cz, { cx, cz, data });
  }
  const action = topMapAction(
    topMapTerrainDigest(rx, rz, digests),
    job.environment,
    topMapParameters(opts, opts.hasSkyLight),
  );
  const output = generateTopMapTile(
    columns,
    { rx, rz },
    opts,
    ({ data }) => data,
    ({ cx, cz }, requests) => {
      // Keep the filtered MCA compressed between passes.
      const record = getRegionChunkRecord(region, cx & 31, cz & 31)!;
      return analysis.walls(record.payload, cx, cz, opts.approach === 'bottom', requests);
    },
  );
  const source = { x: rx, z: rz, hash: action, empty: !output };
  if (!output) return { source };
  mkdirSync(dirname(outFile), { recursive: true });
  writeFileSync(outFile, output, { flag: 'wx' });
  return {
    source,
    entry: {
      x: rx,
      z: rz,
      hash: action,
      artifact: artifactRef(output, 'application/msgpack', topMapFormat(opts.wallColors)),
    },
  };
}

const analysis = createAnalysis(workerData as AnalysisInput);

parentPort!.on('message', (job: BakeRegionJob) => {
  try {
    parentPort!.postMessage(bake(job, analysis));
  } catch (error) {
    throw new Error('failed to bake ' + job.source + ': ' + String(error), { cause: error });
  }
});
