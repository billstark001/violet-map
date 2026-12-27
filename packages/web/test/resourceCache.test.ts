import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { test } from 'node:test';
import { setImmediate } from 'node:timers/promises';
import 'fake-indexeddb/auto';
import { openDB } from 'idb';
import type { ResourceRef } from '@violet-map/core/resources';
import { ResourceCache } from '../src/resources/resourceCache.js';
import { ResourceDownloader } from '../src/resources/download.js';

const bytes = Uint8Array.of(1, 2, 3);
const digest = createHash('sha256').update(bytes).digest('hex');
const reference: ResourceRef = {
  schemaVersion: 1,
  kind: 'chunk',
  artifact: { bytes: bytes.length, mediaType: 'application/msgpack', digest, format: 'chunk-msgpack-v1' },
  url: '/api/resources/first/chunk/' + digest,
};
const replacement = { ...reference, url: 'https://public.example/objects/' + digest };

const response = () => new Response(bytes, { headers: { 'content-type': reference.artifact.mediaType } });

const page = (cache: ResourceCache) => new ResourceDownloader(1024, 1024, 8, cache);

const empty = { entries: 0, bytes: 0 };

test('a fresh page reuses the verified body across server and public URLs only for the same representation', async (t) => {
  const cache = new ResourceCache(t.name);
  const fetch = t.mock.method(globalThis, 'fetch', async () => response());
  assert.deepEqual(await page(cache).download(reference), bytes);
  assert.deepEqual(await cache.stats(), { entries: 1, bytes: 3 });
  const fresh = page(new ResourceCache(t.name));
  assert.deepEqual(await fresh.download(replacement), bytes);
  assert.equal(fetch.mock.callCount(), 1);
  await assert.rejects(fresh.download({ ...reference, url: 'file:///untrusted' }));
  for (const change of [{ bytes: 4 }, { mediaType: 'image/png' }, { digest: '0'.repeat(64) }])
    await assert.rejects(fresh.download({ ...reference, artifact: { ...reference.artifact, ...change } }), {
      code: 'RESOURCE_INTEGRITY_FAILED',
    });
  assert.equal(fetch.mock.callCount(), 4);
  assert.deepEqual(await cache.stats(), { entries: 1, bytes: 3 });
  await fresh.download({ ...reference, artifact: { ...reference.artifact, format: 'new-format' } });
  assert.equal(fetch.mock.callCount(), 5);
});

test('corrupt bytes are discarded and replaced from the selected URL exactly once for concurrent callers', async (t) => {
  const cache = new ResourceCache(t.name);
  const fetch = t.mock.method(globalThis, 'fetch', async () => response());
  await page(cache).download(reference);
  await cache.stats();
  const db = await openDB(t.name);
  t.after(() => db.close());
  const [key] = await db.getAllKeys('bodies');
  for (const damaged of [Uint8Array.of(1, 2, 4), Uint8Array.of(1), 'not bytes']) {
    await db.put('bodies', damaged, key);
    const n = fetch.mock.callCount();
    const fresh = page(cache);
    const results = await Promise.all(Array.from({ length: 8 }, () => fresh.download(replacement)));
    for (const data of results) assert.deepEqual(data, bytes);
    assert.equal(fetch.mock.callCount(), n + 1);
    assert.equal(fetch.mock.calls[n].arguments[0], replacement.url);
    assert.deepEqual(await db.get('bodies', key), bytes);
  }
});

test('disabling bypasses persistent storage and neither clear nor a toggle lets a late download write back', async (t) => {
  const cache = new ResourceCache(t.name);
  const fetch = t.mock.method(globalThis, 'fetch', async () => response());
  await page(cache).download(reference);
  await cache.stats();
  cache.setEnabled(false);
  assert.deepEqual(await page(cache).download(replacement), bytes);
  assert.equal(fetch.mock.callCount(), 2);
  cache.setEnabled(true);
  await page(cache).download(replacement);
  assert.equal(fetch.mock.callCount(), 2, 'disabling does not delete existing bodies');
  await cache.clear();
  for (const action of ['clear', 'toggle']) {
    const started = Promise.withResolvers<void>();
    const pending = Promise.withResolvers<Response>();
    fetch.mock.mockImplementationOnce(() => {
      started.resolve();
      return pending.promise;
    });
    const request = page(cache).download(reference);
    await started.promise;
    if (action === 'clear') await cache.clear();
    else {
      cache.setEnabled(false);
      cache.setEnabled(true);
    }
    pending.resolve(response());
    assert.deepEqual(await request, bytes);
    assert.deepEqual(await cache.stats(), empty);
  }
});

test('aborting the last owner during a shared disk lookup prevents fallback fetch and memory insertion', async (t) => {
  const cache = new ResourceCache(t.name);
  const fetch = t.mock.method(globalThis, 'fetch', async () => response());
  const pending = Promise.withResolvers<Uint8Array<ArrayBuffer>>();
  const read = t.mock.method(cache, 'get', () => pending.promise);
  const downloader = page(cache);
  const a = new AbortController();
  const b = new AbortController();
  const one = downloader.download(reference, a.signal);
  const two = downloader.download(replacement, b.signal);
  assert.equal(read.mock.callCount(), 1);
  a.abort();
  await assert.rejects(one, { name: 'AbortError' });
  b.abort();
  await assert.rejects(two, { name: 'AbortError' });
  pending.resolve(bytes);
  await setImmediate();
  assert.equal(fetch.mock.callCount(), 0);
  read.mock.restore();
  await downloader.download(reference);
  assert.equal(fetch.mock.callCount(), 1);
});

test('serialized writes and metadata-only eviction bound byte and entry totals across tabs', async (t) => {
  let now = Date.now();
  t.mock.method(Date, 'now', () => now);
  const a = new ResourceCache(t.name, 7, 2);
  const b = new ResourceCache(t.name, 7, 2);
  const gen = a.generation;
  await Promise.all([a.put('a', bytes, gen), b.put('a', bytes, gen)]);
  assert.deepEqual(await a.stats(), { entries: 1, bytes: 3 });
  now++;
  await b.put('b', bytes, gen);
  now += 6 * 60_000;
  assert.deepEqual(await a.get('a', gen), bytes);
  await a.stats();
  now++;
  const get = t.mock.method(IDBObjectStore.prototype, 'get');
  const scan = t.mock.method(IDBObjectStore.prototype, 'getAll');
  await b.put('c', Uint8Array.of(1), gen);
  assert.deepEqual(await a.stats(), { entries: 2, bytes: 4 });
  assert.equal(scan.mock.callCount(), 0);
  assert.ok(get.mock.calls.every((c) => c.this.name !== 'bodies'));
  assert.equal(await b.get('b', gen), undefined);
  await b.put('a', new Uint8Array(7), gen);
  await b.put('oversize', new Uint8Array(8), gen);
  assert.deepEqual(await a.stats(), { entries: 1, bytes: 7 });
  assert.equal(await a.get('c', gen), undefined);
  await b.remove('a', gen);
  assert.deepEqual(await a.stats(), empty);
});

test('failed writes roll back partial eviction and quota errors do not break downloads', async (t) => {
  const cache = new ResourceCache(t.name, 3, 1);
  await cache.put('prior', bytes, cache.generation);
  const put = t.mock.method(IDBObjectStore.prototype, 'put', () => {
    throw new DOMException('storage full', 'QuotaExceededError');
  });
  t.mock.method(globalThis, 'fetch', async () => response());
  assert.deepEqual(await page(cache).download(reference), bytes);
  assert.deepEqual(await cache.stats(), { entries: 1, bytes: 3 });
  assert.deepEqual(await cache.get('prior', cache.generation), bytes);
  await cache.put('test', bytes, cache.generation);
  assert.equal(put.mock.callCount(), 1, 'storage pressure suppresses more immediate writes');
  put.mock.restore();
  await cache.clear();
  assert.deepEqual(await cache.stats(), empty);
});

test(
  'a newer schema can take over and the old page falls back to a verified download',
  { timeout: 2000 },
  async (t) => {
    const cache = new ResourceCache(t.name);
    await cache.put('old', bytes, cache.generation);
    const newer = await openDB(t.name, 2);
    t.after(() => newer.close());
    assert.equal(await cache.get('old', cache.generation), undefined);
    t.mock.method(globalThis, 'fetch', async () => response());
    assert.deepEqual(await page(cache).download(reference), bytes);
  },
);
