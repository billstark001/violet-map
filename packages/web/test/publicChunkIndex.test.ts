import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { gzipSync } from 'node:zlib';
import { test, type TestContext } from 'node:test';
import { encode } from '@msgpack/msgpack';
import { fetchChunkSourceCoverage, readChunks, resolveChunks } from '../src/api.js';
import { decodeChunkCoverage } from '../src/resources/chunkCoverage.js';
import { resourceClient } from '../src/resources/client.js';
import { ResourceDownloader, resourceDownloader } from '../src/resources/download.js';
import { ChunkRuntime } from '../src/runtime/chunkRuntime.js';
import { chunkKey } from '../src/worker/protocol.js';

const world = 'indexed';
const dimension = 'mod:sky/islands';
const base = 'https://assets.example/maps/objects/';
const position = { cx: -1, cz: -1 };

const hash = (bytes: Uint8Array) => createHash('sha256').update(bytes).digest('hex');

const token = (byte: number) => new Uint8Array(32).fill(byte);

const body = encode({ schemaVersion: 1, ...position, data: Uint8Array.of(42) });
const mask = new Uint8Array(128);

mask[127] = 128;

const regions = [{ x: -1, z: -1, mask: Buffer.from(mask).toString('base64') }];
const row = [1023, body.length, token(1), Buffer.from(hash(body), 'hex'), token(2), token(3), token(4)];
const page = { schemaVersion: 1, world, dimension, rx: -1, rz: -1, chunks: [row] };

const binary = (bytes: Uint8Array) => new Response(bytes, { headers: { 'content-type': 'application/msgpack' } });

const url = (key: string, suffix = '.bin') => base + key.slice(0, 2) + '/' + key + suffix;

function fixture(t: TestContext) {
  const release = resourceClient.retainWorld(world);
  t.after(() => {
    release();
    resourceDownloader.clear();
  });
  let generation = 1;
  return {
    publish() {
      generation++;
    },
    head() {
      const viewId = generation.toString().repeat(64);
      return Response.json({
        schemaVersion: 1,
        viewId,
        mode: 'public',
        sourceScope: 'test',
        generation,
        renderRoot: 'c'.repeat(64),
        publicationId: viewId,
      });
    },
  };
}

function coverage(bytes = encode(page), suffix = '.bin') {
  return {
    regions,
    chunks: [] as { cx: number; cz: number }[],
    indexes: [
      {
        x: -1,
        z: -1,
        resource: {
          schemaVersion: 1,
          kind: 'region-index',
          artifact: {
            format: 'region-msgpack-v1',
            mediaType: 'application/msgpack',
            digest: hash(bytes),
            bytes: bytes.length,
          },
          url: url(hash(bytes), suffix),
        },
      },
    ],
    objectBaseUrl: base,
    objectSuffix: suffix,
  };
}

test('a packed chunk fetches just its gzip member and validates the decoded body', async (t) => {
  const source = fixture(t);
  const compressed = gzipSync(body);
  const p = encode({ ...page, chunks: [[...row.slice(0, 6), null, 35, compressed.length]] });
  let status = 206;
  t.mock.method(globalThis, 'fetch', async (input, options) => {
    const request = String(input);
    if (request.includes('/views/current')) return source.head();
    if (request.includes('/chunk-coverage?')) return Response.json(coverage(p));
    if (request === url(hash(p))) return binary(p);
    assert.equal(request, url('01'.repeat(32)));
    assert.equal(new Headers(options.headers).get('range'), `bytes=35-${34 + compressed.length}`);
    return new Response(compressed, { status, headers: { 'content-type': 'application/octet-stream' } });
  });
  const [selected] = await resolveChunks(world, dimension, [position]);
  assert.ok(!selected.missing);
  await assert.rejects(new ResourceDownloader(0, body.length).download(selected.resource), { code: 'RESOURCE_BUSY' });
  await assert.rejects(
    resourceDownloader.download({ ...selected.resource, range: { offset: 8 * 1024 ** 2, bytes: 1 } }),
    /pack range/,
  );
  const [result] = await readChunks([selected], 1);
  assert.ok('payload' in result);
  assert.deepEqual(result.payload.data, Uint8Array.of(42));
  await assert.rejects(
    resourceDownloader.download({
      ...selected.resource,
      artifact: { ...selected.resource.artifact, digest: 'a'.repeat(64) },
    }),
    /digest/,
  );
  resourceDownloader.clear();
  status = 200;
  await assert.rejects(resourceDownloader.download(selected.resource), /pack response/);
  await assert.rejects(
    resourceDownloader.download({ ...selected.resource, range: { offset: -1, bytes: 1 } }),
    /integer/,
  );
});

test('startup shares coverage and index reads, keeps request order and uses the exact public URL on the first body', async (t) => {
  const source = fixture(t);
  const direct = { cx: 0, cz: 1 };
  const p = encode(page);
  const q = encode({ ...page, rx: 0, rz: 0, chunks: [[32, ...row.slice(1, 6)]] });
  const document = coverage(p);
  document.chunks.push(direct);
  document.indexes.push({ ...coverage(q).indexes[0], x: 0, z: 0 });
  const started = Promise.withResolvers<void>();
  const wait = Promise.withResolvers<void>();
  const calls: string[] = [];
  t.mock.method(globalThis, 'fetch', async (input) => {
    const request = String(input);
    if (request.includes('/views/current')) return source.head();
    calls.push(request);
    if (request.includes('/chunk-coverage?')) {
      started.resolve();
      await wait.promise;
      return Response.json(document);
    }
    if (request === url(hash(p))) return binary(p);
    if (request === url(hash(q))) return binary(q);
    if (request === url('01'.repeat(32))) return binary(body);
    throw new Error('unexpected request ' + request);
  });
  const controller = new AbortController();
  const loading = fetchChunkSourceCoverage(world, dimension, controller.signal);
  const first = resolveChunks(world, dimension, [direct, position, { cx: 40, cz: 1 }, position]);
  const second = resolveChunks(world, dimension, [position]);
  await started.promise;
  assert.equal(calls.length, 1);
  assert.ok(calls[0].includes('/mod%3Asky%2Fislands/chunk-coverage?'));
  controller.abort();
  await assert.rejects(loading, { name: 'AbortError' });
  wait.resolve();
  const rows = await first;
  assert.deepEqual(await second, [rows[1]]);
  assert.equal(calls.length, 3, 'one coverage GET and two distinct region downloads');
  assert.deepEqual(
    rows.map(({ cx, cz }) => ({ cx, cz })),
    [direct, position, { cx: 40, cz: 1 }, position],
  );
  assert.equal(rows[2].missing, true);
  assert.ok(!rows[0].missing && !rows[1].missing);
  assert.equal(rows[0].entityDigest, undefined);
  assert.equal(rows[1].contentDigest, '02'.repeat(32));
  assert.equal(rows[1].terrainDigest, '03'.repeat(32));
  assert.equal(rows[1].entityDigest, '04'.repeat(32));
  assert.equal(rows[1].resource.artifact.digest, hash(body));
  assert.equal(rows[1].resource.url, url('01'.repeat(32)));
  assert.ok(rows[1].validUntil > Date.now() + 60_000);
  const [result] = await readChunks([rows[1]], 1);
  assert.ok('payload' in result);
  assert.deepEqual(result.payload.data, Uint8Array.of(42));
  assert.equal(calls.length, 4);
  assert.deepEqual(await resolveChunks(world, dimension, [position]), [rows[1]]);
  assert.equal(calls.length, 4);
});

test('only legacy coverage without an index directory uses POST resolution', async (t) => {
  const source = fixture(t);
  let resolves = 0;
  t.mock.method(globalThis, 'fetch', async (input, init) => {
    if (String(input).includes('/views/current')) return source.head();
    if (String(input).includes('/chunk-coverage?')) return Response.json({ regions, chunks: [] });
    assert.ok(String(input).endsWith('/resolve'));
    resolves++;
    const { viewId, selectors } = JSON.parse(init.body);
    return Response.json({
      viewId,
      validUntil: Date.now() + 30_000,
      resources: [{ selector: selectors[0], missing: true }],
    });
  });
  const [result] = await resolveChunks(world, dimension, [position]);
  assert.equal(result.missing, true);
  assert.equal(resolves, 1);
});

test('index directories exactly cover mask and override regions and only reference bounded public objects', () => {
  const valid = coverage();
  const item = valid.indexes[0];
  const ref = item.resource;
  const withRef = (changes: object) => ({ indexes: [{ ...item, resource: { ...ref, ...changes } }] });
  assert.throws(() => decodeChunkCoverage(valid));
  for (const change of [
    { indexes: null },
    { indexes: [] },
    { indexes: [item, item] },
    { indexes: [{ ...item, x: 1 }] },
    { chunks: [{ cx: 0, cz: 1 }] },
    { objectSuffix: '.zip' },
    { objectBaseUrl: 'file:///objects/' },
    withRef({ url: 'https://other.example/objects/aa/' + 'a'.repeat(64) + '.bin' }),
    withRef({ kind: 'chunk' }),
    withRef({ artifact: { ...ref.artifact, bytes: 256 * 1024 + 1 } }),
    withRef({ artifact: { ...ref.artifact, format: 'chunk-msgpack-v1' } }),
  ])
    assert.throws(() => decodeChunkCoverage({ ...valid, ...change }, true), { code: 'UNSUPPORTED_RESOURCE_FORMAT' });
});

test('corrupt or unavailable index pages never produce missing chunks or fallback POSTs', async (t) => {
  const source = fixture(t);
  let encoded = encode(page);
  let response = () => binary(encoded);
  let posts = 0;
  t.mock.method(globalThis, 'fetch', async (input, init) => {
    if (init?.method === 'POST') posts++;
    if (String(input).includes('/views/current')) return source.head();
    if (String(input).includes('/chunk-coverage?')) return Response.json(coverage(encoded));
    return response();
  });
  for (const change of [
    { world: 'wrong' },
    { dimension: 'wrong' },
    { rx: 0 },
    { rz: 0 },
    { schemaVersion: 2 },
    { chunks: [] },
    { chunks: [row, row] },
    { chunks: [[0, ...row.slice(1)]] },
    { chunks: [[1024, ...row.slice(1)]] },
    { chunks: [[1023, 0, ...row.slice(2)]] },
    { chunks: [[1023, 2, Uint8Array.of(1), ...row.slice(3)]] },
    { chunks: [row.slice(0, 5)] },
    { chunks: new Array(1025).fill(1) },
  ]) {
    encoded = encode({ ...page, ...change });
    await resourceClient.head(world, true);
    await assert.rejects(resolveChunks(world, dimension, [position]), { code: 'UNSUPPORTED_RESOURCE_FORMAT' });
  }
  encoded = encode(page);
  await resourceClient.head(world, true);
  response = () => binary(new Uint8Array(encoded.length));
  await assert.rejects(resolveChunks(world, dimension, [position]), { code: 'RESOURCE_INTEGRITY_FAILED' });
  response = () => new Response(null, { status: 503 });
  await assert.rejects(resolveChunks(world, dimension, [position]), { code: 'RESOURCE_BACKEND_UNAVAILABLE' });
  assert.equal(posts, 0);
});

test('publication refresh reads the new directory before updating tracked chunks and discards late old indexes', async (t) => {
  const source = fixture(t);
  const old = encode(page);
  const current = encode({ ...page, chunks: [[1023, body.length, token(5), token(6), token(7), token(8)]] });
  let version = old;
  const started = Promise.withResolvers<void>();
  const pending = Promise.withResolvers<Response>();
  let directories = 0;
  t.mock.method(globalThis, 'fetch', async (input) => {
    const request = String(input);
    if (request.includes('/views/current')) return source.head();
    if (request.includes('/chunk-coverage?')) {
      directories++;
      return Response.json(coverage(version, ''));
    }
    if (request === url(hash(old), '')) {
      started.resolve();
      return pending.promise;
    }
    if (request === url(hash(current), '')) return binary(current);
    throw Error('unexpected request ' + request);
  });
  const late = resolveChunks(world, dimension, [position]);
  await started.promise;
  version = current;
  source.publish();
  const newHead = await resourceClient.head(world, true);
  const key = chunkKey(world, dimension, position.cx, position.cz);
  const entry = { ...position, key, state: 'stored', contentDigest: '02'.repeat(32) };
  const requests: string[] = [];
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    refreshSeq: 0,
    coverageSeq: 0,
    requests: new AbortController(),
    opts: { world, dimension, renderRoot: newHead.renderRoot },
    chunks: new Map([[key, entry]]),
    resetAfterSourceChange() {},
    queueIo(kind: string) {
      requests.push(kind);
    },
    reportStats() {},
  });
  await runtime.refreshResources();
  assert.equal(entry.contentDigest, '07'.repeat(32));
  assert.equal(runtime.chunks.get(key).resolution.resource.url, url('05'.repeat(32), ''));
  assert.deepEqual(requests, ['fetch']);
  pending.resolve(binary(old));
  await assert.rejects(late, { code: 'RESOURCE_VIEW_EXPIRED' });
  assert.equal(directories, 2);
});
