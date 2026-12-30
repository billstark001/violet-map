import assert from 'node:assert/strict';
import { test } from 'node:test';
import { openDB } from 'idb';
import { setImmediate } from 'node:timers/promises';
import {
  getCachedMesh,
  putCachedMesh,
  getMeshCacheStats,
  clearMeshCache,
  setMeshCacheEnabled,
} from '../src/resources/meshCache.js';
import { type TerrainMesh } from '../src/view/terrain.js';

const parts = {
  world: 'test',
  dimension: 'minecraft:overworld',
  renderKey: 'r',
  cx: 0,
  cz: 0,
  contentKey: 'c',
  step: 1 as const,
};
const data: TerrainMesh = {
  mode: 'full',
  sections: [
    {
      sy: 0,
      visibility: 0,
      layers: {
        opaque: {
          positions: new Uint16Array(12),
          uvs: new Uint16Array(8),
          colors: new Uint8Array(12),
          lights: new Uint8Array(8),
          indices: new Uint16Array(6),
        },
      },
    },
  ],
};

test('unavailable IndexedDB is a bounded cache miss and does not poison later opens', async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'indexedDB');
  Object.defineProperty(globalThis, 'indexedDB', { configurable: true, value: undefined });
  try {
    assert.equal(await getCachedMesh(parts), undefined);
    assert.deepEqual(await getMeshCacheStats(), { entries: 0, bytes: 0 });
  } finally {
    if (previous) Object.defineProperty(globalThis, 'indexedDB', previous);
    else delete (globalThis as { indexedDB?: IDBFactory }).indexedDB;
  }
});

test(
  'a blocked schema upgrade bypasses the cache and recovers after the old page closes',
  { timeout: 2000 },
  async (t) => {
    await import('fake-indexeddb/auto');
    const old = await openDB('violet-map-mesh-cache', 6, {
      upgrade(db) {
        db.createObjectStore('meshes', { keyPath: 'key' });
      },
    });
    t.after(() => old.close());
    await old.put('meshes', { key: 'obsolete', bytes: 1 });
    assert.equal(await getCachedMesh(parts), undefined);
    assert.equal(await getCachedMesh(parts), undefined);
    old.close();
    for (let attempt = 0; attempt < 20; attempt++) {
      await setImmediate();
      try {
        await putCachedMesh(parts, data);
        break;
      } catch {
        if (attempt === 19) throw Error('cache did not recover');
      }
    }
    assert.deepEqual(await getCachedMesh(parts), data);
    assert.equal((await getMeshCacheStats()).entries, 1);
    await clearMeshCache();
  },
);

test('one mesh cache API preserves empty LOD, shares warm buffers and accounts metadata without reading geometry', async () => {
  await import('fake-indexeddb/auto');
  await clearMeshCache();
  setMeshCacheEnabled(true);
  await putCachedMesh(parts, data);
  assert.equal(await getCachedMesh(parts), data);
  const lod = { ...parts, step: 8 as const };
  assert.equal(await getCachedMesh(lod), undefined);
  await putCachedMesh(lod, { mode: 'lod', mesh: null });
  assert.deepEqual(await getCachedMesh(lod), { mode: 'lod', mesh: null });
  assert.deepEqual(await getMeshCacheStats(), { entries: 2, bytes: 72 });
  setMeshCacheEnabled(false);
  assert.equal(await getCachedMesh(parts), undefined);
  assert.deepEqual(await getMeshCacheStats(), { entries: 0, bytes: 0 });
  setMeshCacheEnabled(true);
  const cold = await getCachedMesh(parts);
  assert.deepEqual(cold, data);
  assert.notEqual(cold, data);
  await clearMeshCache();
  assert.equal(await getCachedMesh(parts), undefined);
  assert.deepEqual(await getMeshCacheStats(), { entries: 0, bytes: 0 });
});

test('retained backing bytes bound the memory cache and pending writes', async () => {
  const backing = new ArrayBuffer(36 * 1024 ** 2);
  const large: TerrainMesh = {
    mode: 'lod',
    mesh: {
      positions: new Uint16Array(backing, 0, 3),
      colors: new Uint8Array(backing, 16, 3),
      lights: new Uint8Array(backing, 24, 2),
      indices: new Uint16Array(backing, 32, 3),
    },
  };
  const lod = { ...parts, step: 2 as const };
  await putCachedMesh(lod, large);
  assert.equal(
    await getCachedMesh(lod),
    undefined,
    'oversize backing fits neither memory nor the pending write budget',
  );
  assert.deepEqual(await getMeshCacheStats(), { entries: 0, bytes: 0 });
});

function waterRun(section: number, amount: number, offset: number, count: number) {
  return String.fromCharCode(section + 32, amount * 4096 + offset, count + 32);
}

test('corrupt camera metadata in persistent meshes falls back to a cache miss', async (t) => {
  await import('fake-indexeddb/auto');
  await clearMeshCache();
  t.after(clearMeshCache);
  const climate = { minY: -64, samples: '!'.repeat(64), water: '', palette: ['minecraft:plains'] };
  const column = { surfaceY: 91, biome: 'minecraft:plains', climate };
  await putCachedMesh(parts, { ...data, column });
  setMeshCacheEnabled(false);
  setMeshCacheEnabled(true);
  const db = await openDB('violet-map-mesh-cache');
  t.after(() => db.close());
  const [key] = await db.getAllKeys('meshes');
  for (const change of [
    { biomesGenerated: 0 },
    { biomesGenerated: false },
    { samples: new Uint8Array(64) },
    { samples: '!' },
    { samples: '\u001f'.repeat(64) },
    { samples: '"'.repeat(64) },
    { samples: '', palette: ['a', 'b'] },
    { samples: '', palette: [], water: waterRun(0, 8, 0, 1) },
    { minY: NaN },
    { minY: -2064 },
    { minY: 2032, samples: '!'.repeat(128) },
    { palette: null },
    { water: 'xx' },
    { water: waterRun(-1, 8, 0, 1) },
    { water: waterRun(1, 8, 0, 1) },
    { samples: '', minY: 2032, water: waterRun(1, 8, 0, 1) },
    { water: waterRun(0, 0, 0, 1) },
    { water: waterRun(0, 9, 0, 1) },
    { water: waterRun(0, 8, 0, 0) },
    { water: waterRun(0, 1, 4095, 2) },
    { water: waterRun(0, 8, 0, 4) + waterRun(0, 1, 3, 1) },
    { samples: '', water: waterRun(1, 1, 0, 1) + waterRun(0, 8, 4095, 1) },
  ]) {
    await db.put('meshes', { key, data: { ...data, column: { ...column, climate: { ...climate, ...change } } } });
    assert.equal(await getCachedMesh(parts), undefined);
  }
  await putCachedMesh(parts, { ...data, column });
  setMeshCacheEnabled(false);
  setMeshCacheEnabled(true);
  assert.deepEqual((await getCachedMesh(parts))?.column, column);
});

test('cold meshes preserve sparse grids, full palette codes and water in uniform or missing biomes', async (t) => {
  await import('fake-indexeddb/auto');
  await clearMeshCache();
  t.after(clearMeshCache);
  const full = waterRun(0, 8, 0, 4096);
  const palette = Array.from({ length: 256 }, (_, i) => 'test:biome_' + i);
  const samples = String.fromCharCode(...palette.map((_, i) => i + 33));
  for (const climate of [
    { minY: 0, samples: '', palette: [], water: '' },
    { minY: 0, samples: ' '.repeat(64), palette: [], water: full, biomesGenerated: false },
    { minY: 0, samples: '', palette: ['test:black'], water: '', biomesGenerated: true },
    { minY: -2048, samples: '', palette: ['ocean'], water: full + waterRun(255, 8, 0, 4096) },
    { minY: 2032, samples: ' '.repeat(64), palette: [], water: full },
    { minY: -64, samples: ' !'.repeat(64), palette: ['ocean'], water: full + waterRun(1, 1, 0, 1) },
    { minY: 0, samples, palette, water: waterRun(3, 1, 0, 4095) + waterRun(3, 8, 4095, 1) },
  ]) {
    const column = { surfaceY: 91, biome: 'minecraft:plains', climate };
    await putCachedMesh(parts, { ...data, column });
    setMeshCacheEnabled(false);
    setMeshCacheEnabled(true);
    assert.deepEqual((await getCachedMesh(parts))?.column, column);
  }
});

test('aborted requests and transactions are both observed without unhandled rejections', async () => {
  await clearMeshCache();
  const put = IDBObjectStore.prototype.put;
  const get = IDBObjectStore.prototype.get;
  try {
    IDBObjectStore.prototype.put = function (...args) {
      const request = put.apply(this, args);
      this.transaction.abort();
      return request;
    };
    await assert.rejects(putCachedMesh(parts, data), { name: 'AbortError' });
    setMeshCacheEnabled(false);
    setMeshCacheEnabled(true);
    IDBObjectStore.prototype.get = function (...args) {
      const request = get.apply(this, args);
      this.transaction.abort();
      return request;
    };
    assert.equal(await getCachedMesh(parts), undefined);
    await setImmediate();
  } finally {
    IDBObjectStore.prototype.put = put;
    IDBObjectStore.prototype.get = get;
    await clearMeshCache();
  }
});

test('refreshing access writes only usage metadata and extends cold-read TTL', async (t) => {
  await clearMeshCache();
  const start = Date.now();
  let now = start;
  t.mock.method(Date, 'now', () => now);
  await putCachedMesh(parts, data);
  const stores: string[] = [];
  const put = IDBObjectStore.prototype.put;
  const mocked = t.mock.method(IDBObjectStore.prototype, 'put', function (...args) {
    stores.push(this.name);
    return put.apply(this, args);
  });
  now += 7 * 24 * 60 * 60 * 1000 - 60000;
  assert.deepEqual(await getCachedMesh(parts), data);
  await getMeshCacheStats();
  assert.deepEqual(stores, ['usage']);
  mocked.mock.restore();
  setMeshCacheEnabled(false);
  setMeshCacheEnabled(true);
  now += 120000;
  assert.deepEqual(await getCachedMesh(parts), data, 'fresh usage survives an expired geometry creation time');
  await clearMeshCache();
});

test('cache quality is mandatory and cannot contradict the stored representation, even when caching is disabled', async () => {
  try {
    setMeshCacheEnabled(false);
    for (const step of [undefined, 0, 3, 16]) {
      await assert.rejects(getCachedMesh({ ...parts, step } as never), RangeError);
      await assert.rejects(putCachedMesh({ ...parts, step } as never, data), RangeError);
    }
    await assert.rejects(putCachedMesh(parts, { mode: 'lod', mesh: null }), /representation mismatch/);
  } finally {
    setMeshCacheEnabled(true);
  }
});
