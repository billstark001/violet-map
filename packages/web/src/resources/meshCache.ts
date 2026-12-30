import { LOD_STEPS, type LodStep, type TerrainMesh } from '../view/terrain';
import type { DBSchema } from 'idb';
import { cacheDatabase, deadline, transaction } from './cacheDatabase';
import { LruCache } from '@violet-map/core/cache';
import { meshByteLength } from '../view/meshBuffers';
import { mobileViewer } from '../runtime/capabilities';

import type { Climate } from '../worker/protocol';

type CachedMesh = TerrainMesh & { column?: { surfaceY: number; biome: string; climate: Climate } };

const DB_NAME = 'violet-map-mesh-cache';
const STORE = 'meshes';
const USAGE = 'usage';
const MAX_ENTRIES = 1000;
const MAX_BYTES = 192 * 1024 ** 2;
const MAX_PENDING_WRITE_BYTES = (mobileViewer ? 12 : 32) * 1024 ** 2;
const TTL_MS = 7 * 24 * 60 * 60 * 1000;
const PRUNE_INTERVAL_MS = 10000;
const TOUCH_INTERVAL_MS = 5 * 60 * 1000;
const READ_DEADLINE_MS = 150;

export interface MeshCacheKeyParts {
  world: string;
  dimension: string;
  renderKey: string;
  cx: number;
  cz: number;
  contentKey: string;
  step: LodStep;
}

interface Usage {
  key: string;
  accessedAt: number;
  bytes: number;
}

interface MeshCacheRecord extends Usage {
  data: CachedMesh;
}

interface MeshCacheDb extends DBSchema {
  meshes: { key: string; value: { key: string; data: CachedMesh } };
  usage: { key: string; value: Usage };
}

export interface MeshCacheStats {
  entries: number;
  bytes: number;
}

const database = cacheDatabase<MeshCacheDb>(DB_NAME, 10, (db) => {
  // Cached meshes are disposable: replace old formats without scanning geometry.
  for (const name of [...db.objectStoreNames]) db.deleteObjectStore(name);
  db.createObjectStore(STORE, { keyPath: 'key' });
  db.createObjectStore(USAGE, { keyPath: 'key' });
});
let cacheEnabled = true;
let cacheGeneration = 0;
let pendingWriteBytes = 0;
let pendingWrites = 0;
let lastPrune = 0;
let pruning: Promise<void> | undefined;
let statsPending: Promise<MeshCacheStats> | undefined;
const memory = new LruCache<string, MeshCacheRecord>({
  maxEntries: 64,
  maxWeight: (mobileViewer ? 12 : 32) * 1024 ** 2,
  weightOf: (r) => r.bytes,
});

function cacheKey(parts: MeshCacheKeyParts) {
  if (!LOD_STEPS.includes(parts.step)) throw new RangeError('invalid mesh cache LOD step');
  return [
    parts.world,
    parts.dimension,
    parts.renderKey,
    parts.cx,
    parts.cz,
    parts.contentKey,
    parts.step === 1 ? 'full' : 'lod',
    parts.step === 1 ? 0 : parts.step,
  ]
    .map(encodeURIComponent)
    .join('|');
}

function byteLength(data: CachedMesh) {
  const climate = data.column?.climate;
  const metadata = climate
    ? (climate.samples.length + climate.water.length) * 2 + climate.palette.reduce((n, s) => n + 2 * s.length, 64)
    : 0;
  return (
    metadata +
    (data.mode === 'lod'
      ? data.mesh
        ? meshByteLength(data.mesh, 'retained')
        : 0
      : data.sections.reduce(
          (total, s) =>
            total + Object.values(s.layers).reduce((sum, b) => sum + (b ? meshByteLength(b, 'retained') : 0), 0),
          0,
        ))
  );
}

// Check the compact camera data once on a cold read. Keep this in sync
// with renderer/core/src/stream.rs and stream/water.rs.
function validColumn(column: NonNullable<CachedMesh['column']>) {
  const { climate } = column;
  if (!Number.isSafeInteger(column.surfaceY) || typeof column.biome !== 'string' || !climate) return false;
  const { biomesGenerated, minY, palette, samples, water } = climate;
  if (
    (biomesGenerated !== undefined && typeof biomesGenerated !== 'boolean') ||
    !Number.isSafeInteger(minY) ||
    minY < -2048 ||
    minY >= 2048 ||
    minY % 16 !== 0 ||
    !Array.isArray(palette) ||
    (biomesGenerated === false && palette.length !== 0) ||
    palette.length > 256 ||
    typeof samples !== 'string' ||
    samples.length % 64 !== 0 ||
    typeof water !== 'string' ||
    water.length % 3 !== 0
  )
    return false;
  for (const name of palette) if (typeof name !== 'string') return false;

  // A uniform biome omits the grid, so only the signed section range
  // bounds the water runs. A column with no sections omits both.
  const maxSections = 128 - minY / 16;
  if (!samples.length && palette.length !== 1) return !palette.length && !water.length;
  const sections = samples.length ? samples.length / 64 : maxSections;
  if (sections > maxSections || water.length > sections * 4096 * 3) return false;
  for (let i = 0; i < samples.length; i++) {
    // Space is a missing cell. Codes starting at '!' index the local palette.
    const slot = samples.charCodeAt(i) - 32;
    if (slot < 0 || slot > palette.length) return false;
  }

  // The camera binary-searches non-overlapping runs in ascending YZX order.
  let previousEnd = 0;
  for (let i = 0; i < water.length; i += 3) {
    const section = water.charCodeAt(i) - 32;
    const packed = water.charCodeAt(i + 1);
    const amount = packed >>> 12;
    const offset = packed & 4095;
    const count = water.charCodeAt(i + 2) - 32;
    const start = section * 4096 + offset;
    if (
      section < 0 ||
      section >= sections ||
      amount < 1 ||
      amount > 8 ||
      count < 1 ||
      offset + count > 4096 ||
      start < previousEnd
    )
      return false;
    previousEnd = start + count;
  }
  return true;
}

async function metadata(): Promise<Usage[]> {
  const db = await deadline(database.open(), READ_DEADLINE_MS);
  const tx = db.transaction(USAGE);
  return transaction(tx, () => tx.store.getAll(), READ_DEADLINE_MS);
}

async function write(record: Usage & { data?: CachedMesh }, generation = cacheGeneration): Promise<boolean> {
  const retainedBytes = record.data ? record.bytes : 128;
  if (
    !cacheEnabled ||
    pendingWrites >= 32 ||
    retainedBytes > MAX_PENDING_WRITE_BYTES ||
    pendingWriteBytes > MAX_PENDING_WRITE_BYTES - retainedBytes
  )
    return false;
  pendingWriteBytes += retainedBytes;
  pendingWrites++;
  try {
    const db = await deadline(database.open(), READ_DEADLINE_MS);
    if (!cacheEnabled || generation !== cacheGeneration) return false;
    const tx = db.transaction(record.data ? [STORE, USAGE] : [USAGE], 'readwrite');
    await transaction(tx, async () => {
      if (record.data) await tx.objectStore(STORE).put({ key: record.key, data: record.data });
      await tx.objectStore(USAGE).put({ key: record.key, accessedAt: record.accessedAt, bytes: record.bytes });
    });
    return true;
  } finally {
    pendingWriteBytes -= retainedBytes;
    pendingWrites--;
  }
}

async function pruneCache() {
  if (pruning) return pruning;
  const now = Date.now();
  if (now - lastPrune < PRUNE_INTERVAL_MS) return;
  lastPrune = now;
  const generation = cacheGeneration;
  const task = (async () => {
    const entries = (await metadata()).sort((a, b) => a.accessedAt - b.accessedAt);
    let bytes = entries.reduce((sum, r) => sum + r.bytes, 0);
    let count = entries.length;
    const victims = entries.filter((r) => {
      if (now - r.accessedAt <= TTL_MS && count <= MAX_ENTRIES && bytes <= MAX_BYTES) return false;
      count--;
      bytes -= r.bytes;
      return true;
    });
    const db = await deadline(database.open(), READ_DEADLINE_MS);
    for (let i = 0; i < victims.length && generation === cacheGeneration; i += 32) {
      const tx = db.transaction([STORE, USAGE], 'readwrite');
      await transaction(tx, async () => {
        for (const r of victims.slice(i, i + 32)) {
          await tx.objectStore(STORE).delete(r.key);
          await tx.objectStore(USAGE).delete(r.key);
        }
      });
    }
  })();
  pruning = task;
  try {
    await task;
  } catch (error) {
    lastPrune = 0;
    throw error;
  } finally {
    if (pruning === task) pruning = undefined;
  }
}

export function setMeshCacheEnabled(enabled: boolean): void {
  if (!enabled && cacheEnabled) {
    cacheGeneration++;
    memory.clear();
  }
  cacheEnabled = enabled;
}

export function isMeshCacheEnabled(): boolean {
  return cacheEnabled;
}

/** Optional storage has a bounded latency and never owns a worker execution slot. */
export async function getCachedMesh(parts: MeshCacheKeyParts): Promise<CachedMesh | undefined> {
  const key = cacheKey(parts);
  if (!cacheEnabled) return undefined;
  const generation = cacheGeneration;
  let record = memory.get(key);
  if (!record) {
    try {
      const db = await deadline(database.open(), READ_DEADLINE_MS);
      const tx = db.transaction([STORE, USAGE]);
      record = await transaction(
        tx,
        async () => {
          const usage = await tx.objectStore(USAGE).get(key);
          if (!usage || Date.now() - usage.accessedAt > TTL_MS) return undefined;
          const data = (await tx.objectStore(STORE).get(key))?.data;
          if (!data || data.mode !== (parts.step === 1 ? 'full' : 'lod') || (data.column && !validColumn(data.column)))
            return undefined;
          return { ...usage, data };
        },
        READ_DEADLINE_MS,
      );
    } catch {
      return undefined;
    }
  }
  if (!cacheEnabled || generation !== cacheGeneration || !record || Date.now() - record.accessedAt > TTL_MS)
    return undefined;
  memory.set(key, record);
  if (Date.now() - record.accessedAt > TOUCH_INTERVAL_MS) {
    record.accessedAt = Date.now();
    void write({ key, accessedAt: record.accessedAt, bytes: record.bytes }).catch(() => {});
  }
  return record.data;
}

export async function putCachedMesh(parts: MeshCacheKeyParts, data: CachedMesh): Promise<void> {
  const key = cacheKey(parts);
  if ((parts.step === 1 ? 'full' : 'lod') !== data.mode) throw new Error('mesh cache representation mismatch');
  if (!cacheEnabled) return;
  const record = { key, accessedAt: Date.now(), bytes: byteLength(data), data };
  memory.set(record.key, record);
  const generation = cacheGeneration;
  if (await write(record, generation)) await pruneCache();
}

export async function getMeshCacheStats(): Promise<MeshCacheStats> {
  if (!cacheEnabled || !database.started) return { entries: 0, bytes: 0 };
  if (statsPending) return statsPending;
  const task = metadata().then((rows) => ({ entries: rows.length, bytes: rows.reduce((sum, r) => sum + r.bytes, 0) }));
  statsPending = task;
  try {
    return await task;
  } finally {
    if (statsPending === task) statsPending = undefined;
  }
}

export async function clearMeshCache(): Promise<void> {
  cacheGeneration++;
  memory.clear();
  lastPrune = 0;
  const db = await deadline(database.open(), READ_DEADLINE_MS);
  const tx = db.transaction([STORE, USAGE], 'readwrite');
  await transaction(tx, async () => {
    await tx.objectStore(STORE).clear();
    await tx.objectStore(USAGE).clear();
  });
}
