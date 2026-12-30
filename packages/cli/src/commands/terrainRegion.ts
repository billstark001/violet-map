import { hash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import { parentPort } from 'node:worker_threads';
import { deflateSync, gunzipSync, inflateSync } from 'node:zlib';
import { terrainOnly } from '@violet-map/core/nbt';
import { getRegionChunkRecord, type RegionChunkRecord } from '@violet-map/core/region';

export interface TerrainRegionIndex {
  filterVersion?: number;
  source: string;
  digest: string;
  chunks: Record<number, string>;
}

export interface TerrainRegionJob {
  sourceFile: string;
  outputFile: string;
  priorFile?: string;
  prior?: TerrainRegionIndex;
  rx: number;
  rz: number;
}

export interface TerrainRegionResult {
  index?: TerrainRegionIndex;
  changedChunks: number;
  filteredChunks: number;
  removedChunks: number;
  inputBytes: number;
  outputBytes: number;
}

const sector = 4096;
// Earlier exports omitted biome generation metadata. Invalidate both region
// and per-chunk reuse once, while still checking the previous output digest.
const filterVersion = 2;

function recordAt(region: Buffer, slot: number) {
  if (region.readUInt32BE(slot * 4) === 0) return;
  const record = getRegionChunkRecord(region, slot & 31, slot >> 5);
  if (!record) throw new Error('invalid Anvil record in slot ' + slot);
  return record;
}

function filterRecord(record: RegionChunkRecord, cx: number, cz: number) {
  const options = { maxOutputLength: 16 * 1024 ** 2 };
  const raw =
    record.compression === 1
      ? gunzipSync(record.payload, options)
      : record.compression === 2
        ? inflateSync(record.payload, options)
        : record.payload;
  return deflateSync(terrainOnly(raw, cx, cz));
}

// Rebuild a canonical Anvil file: only saved columns, in slot order, zero timestamps and padding.
// Source fingerprints cover the compressed record, independent of its sector position or timestamp.
export function filterRegion(job: TerrainRegionJob): TerrainRegionResult {
  const { prior, rx, rz } = job;
  const source = readFileSync(job.sourceFile);
  if (source.length < 2 * sector) throw new Error('truncated Anvil header');
  const sourceDigest = hash('sha256', source);
  const previous = job.priorFile && prior ? readFileSync(job.priorFile) : undefined;
  if (previous && hash('sha256', previous) !== prior?.digest) throw new Error('exported region has been modified');
  const result: TerrainRegionResult = {
    changedChunks: 0,
    filteredChunks: 0,
    removedChunks: 0,
    inputBytes: source.length,
    outputBytes: 0,
  };
  const reusable = prior?.filterVersion === filterVersion;
  if (previous && reusable && sourceDigest === prior.source) return { ...result, index: prior };

  const chunks: Record<number, string> = {};
  const header = Buffer.alloc(sector * 2);
  const parts = [header];
  let offset = 2;
  for (let slot = 0; slot < 1024; slot++) {
    const input = recordAt(source, slot);
    const old = previous && recordAt(previous, slot);
    if (!input) {
      if (old) result.removedChunks++;
      continue;
    }
    const id = input.compression + '-' + hash('sha256', input.payload);
    chunks[slot] = id;
    let payload: Uint8Array;
    if (old && reusable && prior.chunks[slot] === id) {
      payload = old.payload;
    } else {
      result.filteredChunks++;
      const cx = rx * 32 + (slot & 31),
        cz = rz * 32 + (slot >> 5);
      try {
        payload = filterRecord(input, cx, cz);
      } catch (error) {
        throw new Error('invalid terrain at chunk ' + cx + ',' + cz + ': ' + (error as Error).message, {
          cause: error,
        });
      }
      if (!old || !Buffer.from(old.payload).equals(payload)) result.changedChunks++;
    }
    const sectors = Math.ceil((payload.length + 5) / sector);
    if (sectors > 255) throw new Error('filtered Anvil record exceeds 255 sectors');
    header.writeUInt32BE(offset * 256 + sectors, slot * 4);
    const part = Buffer.alloc(sectors * sector);
    part.writeUInt32BE(payload.length + 1);
    part[4] = 2;
    part.set(payload, 5);
    parts.push(part);
    offset += sectors;
  }
  if (offset === 2) return result;
  if (offset * sector > 32 * 1024 ** 2) throw new Error('filtered Anvil region exceeds reader budget');
  const file = Buffer.concat(parts);
  result.index = { filterVersion, source: sourceDigest, digest: hash('sha256', file), chunks };
  if (result.index.digest !== prior?.digest || !previous) {
    mkdirSync(dirname(job.outputFile), { recursive: true });
    writeFileSync(job.outputFile, file, { flag: 'wx' });
    result.outputBytes = file.length;
  }
  return result;
}

parentPort?.on('message', (job: TerrainRegionJob) => {
  try {
    parentPort!.postMessage(filterRegion(job));
  } catch (error) {
    throw new Error(job.sourceFile + ': ' + (error as Error).message, { cause: error });
  }
});
