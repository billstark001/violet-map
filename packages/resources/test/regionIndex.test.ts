import { decode } from '@msgpack/msgpack';
import type { PublicationEntry, PublicationManifest } from '@violet-map/core/resources';
import { artifactRef, representationKey, sha256 } from '@violet-map/storage';
import { LocalStorage } from '@violet-map/storage/local';
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { test, type TestContext } from 'node:test';
import {
  collectPublicationGarbage,
  InvalidationCoordinator,
  parsePublicationManifest,
  PublicationStore,
  PublicTarget,
  regionPage,
  ResourceEngine,
} from '../src/index.js';
import { projectionKey } from '../src/engineSupport.js';
import { publicRegionIndex } from '../src/regionIndex.js';

const world = 'example',
  dimension = 'minecraft:overworld',
  rx = -2,
  rz = -1;
const chunkBytes = new Uint8Array([1, 2, 3]);
const chunkRef = artifactRef(chunkBytes, 'application/msgpack', 'chunk-msgpack-v1');

function chunk(slot: number, entities = false): PublicationEntry {
  return {
    selector: { kind: 'chunk', world, dimension, cx: rx * 32 + (slot & 31), cz: rz * 32 + (slot >> 5) },
    artifact: chunkRef,
    actionKey: sha256('private action ' + slot),
    contentDigest: sha256('content ' + slot),
    terrainDigest: sha256('terrain ' + slot),
    ...(entities ? { entityDigest: sha256('entities ' + slot) } : {}),
  };
}

const page = regionPage(world, dimension, rx, rz, [chunk(1023, true), chunk(0)]);
const index = publicRegionIndex(page.page);
const region = { world, dimension, rx, rz, artifact: page.artifact };
const indexed = { ...region, index: index.artifact };

function manifest(regions: PublicationManifest['regions']): PublicationManifest {
  return {
    schemaVersion: 1,
    sourceScope: sha256('source'),
    archiveIds: {},
    sourceScopes: { [world]: sha256('example') },
    renderRoot: sha256('root'),
    worlds: [{ id: world, dimensions: [dimension] }],
    entries: [],
    regions,
    coverage: {
      [projectionKey(world, dimension)]: {
        regions: [],
        chunks: [
          { cx: -64, cz: -32 },
          { cx: -33, cz: -1 },
        ],
      },
    },
    topMaps: {},
    overlays: [],
  };
}

test('public rows use local slots, binary content identities and no private action keys', () => {
  const binary = (value: string) => Uint8Array.from(Buffer.from(value, 'hex'));
  const common = [chunkRef.bytes, binary(representationKey(chunkRef)), binary(chunkRef.digest)];
  assert.deepEqual(decode(index.bytes), {
    schemaVersion: 1,
    world,
    dimension,
    rx,
    rz,
    chunks: [
      [0, ...common, binary(sha256('content 0')), binary(sha256('terrain 0'))],
      [
        1023,
        ...common,
        binary(sha256('content 1023')),
        binary(sha256('terrain 1023')),
        binary(sha256('entities 1023')),
      ],
    ],
  });
  assert.deepEqual(index.artifact, artifactRef(index.bytes, 'application/msgpack', 'region-msgpack-v1'));
  const changedAction = regionPage(
    world,
    dimension,
    rx,
    rz,
    page.page.chunks.map((entry) => ({ ...entry, actionKey: sha256('new action') })),
  );
  assert.notEqual(changedAction.artifact.digest, page.artifact.digest);
  assert.deepEqual(publicRegionIndex(changedAction.page), index);
  const full = regionPage(
    world,
    dimension,
    rx,
    rz,
    Array.from({ length: 1024 }, (_, slot) => chunk(slot, true)),
  );
  assert.ok(publicRegionIndex(full.page).bytes.length <= 256 * 1024);
  for (const bad of [
    { ...chunk(0), contentDigest: undefined },
    { ...chunk(0), terrainDigest: undefined },
    { ...chunk(0), artifact: { ...chunkRef, mediaType: 'image/png' } },
    { ...chunk(0), artifact: { ...chunkRef, format: 'future' } },
  ])
    assert.throws(() => publicRegionIndex({ ...page.page, chunks: [bad] }), { code: 'UNSUPPORTED_RESOURCE_FORMAT' });
});

test('a publication either indexes every region once or retains the legacy resolve-only contract', () => {
  for (const input of [manifest([region]), manifest([indexed])])
    assert.deepEqual(parsePublicationManifest(input), input);
  for (const invalid of [
    [indexed, indexed],
    [indexed, { ...region, rx: rx + 1 }],
    [region, { ...indexed, rz: rz + 1 }],
    [{ ...region, index: page.artifact }],
    ...[{ bytes: 0 }, { bytes: 256 * 1024 + 1 }, { mediaType: 'text/plain' }, { format: 'chunk-msgpack-v1' }].map(
      (change) => [{ ...region, index: { ...index.artifact, ...change } }],
    ),
  ])
    assert.throws(() => parsePublicationManifest(manifest(invalid)), { code: 'UNSUPPORTED_RESOURCE_FORMAT' });
});

async function publicReader(t: TestContext) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-region-index-'));
  const control = new LocalStorage(path.join(root, 'control'));
  const objects = new LocalStorage(path.join(root, 'objects'));
  const store = new PublicationStore(control, control);
  const base = 'https://objects.test/map/';
  const target = new PublicTarget(objects, objects, base, store, ['*'], undefined, '.bin');
  const reader = new PublicationStore(control);
  const engine = new ResourceEngine(
    {
      sourceIdentity: 'example',
      resources: {
        roles: ['serve'],
        delivery: { mode: 'public', publicBaseUrl: base },
        source: { scope: 'example', consistency: 'snapshot', revalidateMs: 5000 },
        work: { maxTasks: 2, handoffMs: 30000 },
        cache: { metadataBytes: 8 * 1024 ** 2 },
        publication: { debounceMs: 100, maxDelayMs: 1000, retainedMs: 604800000 },
      },
    },
    { resourceTarget: objects },
    new InvalidationCoordinator(),
    undefined,
    reader,
    new PublicTarget(objects, undefined, base, reader, ['*'], undefined, '.bin'),
    undefined,
    undefined,
  );
  t.after(async () => {
    await engine.close();
    await reader.close();
    await store.close();
    await fs.rm(root, { recursive: true, force: true });
  });
  await store.ensureIndex(page.artifact, page.bytes);
  await target.ensure(index.artifact, index.bytes);
  await target.ensure(chunkRef, chunkBytes);
  const commit = async (value: PublicationManifest) =>
    store.commit(
      value,
      (await store.head())?.publicationId ?? null,
      async () => {},
      async () => {},
    );
  return { root, control, store, target, engine, commit };
}

test('direct atlas reads reject old representations without blocking republication', async (t) => {
  const { engine, commit, target } = await publicReader(t);
  const image = artifactRef(chunkBytes, 'image/png', 'png');
  await target.ensure(image, chunkBytes);
  const id = 'test:block/stone';
  const publish = async (format: string, schemaVersion: number, fields: Record<string, unknown> = {}) => {
    const bytes = new TextEncoder().encode(
      JSON.stringify({
        schemaVersion,
        image,
        width: 1,
        height: 1,
        index: { [id]: { u0: 0, v0: 0, u1: 1, v1: 1 } },
        avgColors: { [id]: schemaVersion === 2 ? [1, 0, 0, 0.5] : [1, 0, 0] },
        hasAlpha: { [id]: true },
        ...fields,
      }),
    );
    const artifact = artifactRef(bytes, 'application/json', format);
    await target.ensure(artifact, bytes);
    const snapshot = manifest([]);
    snapshot.renderRoot = artifact.digest;
    snapshot.entries.push({
      selector: { kind: 'atlas', textureSetId: 'default' },
      artifact,
      image,
      actionKey: sha256(format),
    });
    await commit(snapshot);
  };
  await publish('atlas-manifest-v1', 1);
  await assert.rejects(engine.atlas([id]), { code: 'UNSUPPORTED_RESOURCE_FORMAT' });
  await publish('atlas-manifest-v2', 1);
  await assert.rejects(engine.atlas([id]), { code: 'RESOURCE_INTEGRITY_FAILED' });
  for (const fields of [
    { avgColors: { [id]: [1, 0, 0] } },
    { avgColors: { [id]: [1, 0, 0, 1.1] } },
    { hasAlpha: {} },
    { width: 0 },
    { index: { [id]: { u0: 0, v0: 0, u1: 1, v1: 2 } } },
  ]) {
    await publish('atlas-manifest-v2', 2, fields);
    await assert.rejects(engine.atlas([id]), { code: 'RESOURCE_INTEGRITY_FAILED' });
  }
  await publish('atlas-manifest-v2', 2);
  assert.deepEqual((await engine.atlas([id])).avgColors[id], [1, 0, 0, 0.5]);
});

test('old retained views stay resolve-only, and verification rejects an index from another page', async (t) => {
  const { engine, commit, target } = await publicReader(t);
  const old = await commit(manifest([region]));
  const current = await commit(manifest([indexed]));
  const legacy = await engine.coverage(world, dimension, old.publicationId);
  assert.deepEqual(legacy, manifest([region]).coverage[projectionKey(world, dimension)]);
  const result = await engine.resolve(old.publicationId, [chunk(1023).selector]);
  const first = result.resources[0];
  assert.ok('resource' in first);
  assert.deepEqual(first.resource.artifact, chunkRef);
  const coverage = await engine.coverage(world, dimension, current.publicationId);
  assert.ok('indexes' in coverage);
  assert.equal(coverage.objectBaseUrl, 'https://objects.test/map/objects/');
  assert.equal(coverage.objectSuffix, '.bin');
  assert.deepEqual(coverage.indexes, [
    {
      x: rx,
      z: rz,
      resource: {
        schemaVersion: 1,
        kind: 'region-index',
        artifact: index.artifact,
        url: 'https://objects.test/map/' + target.key(index.artifact),
      },
    },
  ]);
  const checked: string[] = [];
  t.mock.method(engine.target!, 'verify', async (ref: typeof index.artifact) => {
    checked.push(ref.digest);
  });
  assert.deepEqual(await engine.publication.verify(), { publicationId: current.publicationId, objects: 3 });
  assert.deepEqual(checked, [index.artifact.digest, chunkRef.digest]);
  const another = publicRegionIndex(regionPage(world, dimension, rx, rz, [chunk(1)]).page);
  await commit(manifest([{ ...region, index: another.artifact }]));
  await assert.rejects(engine.publication.verify(), { code: 'RESOURCE_INTEGRITY_FAILED' });
  await commit(manifest([{ ...indexed, rx: 0 }]));
  await assert.rejects(engine.publication.verify(), { code: 'RESOURCE_INTEGRITY_FAILED' });
  assert.equal(checked.length, 2, 'bad control references must fail before requesting unrelated public bytes');
});

test('GC keeps retired public region indexes until their last retention pin is released', async (t) => {
  const { root, control, store, target, commit } = await publicReader(t);
  const previous = await commit(manifest([indexed]));
  await store.pin('snapshot', previous.publicationId);
  await commit(manifest([region]));
  for (const ref of [index.artifact, chunkRef])
    await fs.utimes(path.join(root, 'objects', target.key(ref)), new Date(0), new Date(0));
  const collect = () => collectPublicationGarbage(store, target, { metadataBytes: 65536, retainedMs: 604800000 });
  assert.equal((await collect()).deleted, 0);
  const key = 'retained/' + previous.publicationId + '.json';
  const record = JSON.parse(new TextDecoder().decode((await control.read(key))!));
  record.retiredAt = Date.now() - 8 * 86400000;
  await control.replace(key, new TextEncoder().encode(JSON.stringify(record)));
  assert.equal((await collect()).deleted, 0);
  assert.ok(await target.exists(index.artifact));
  await store.unpin('snapshot');
  assert.equal((await collect()).deleted, 1);
  assert.equal(await target.exists(index.artifact), false);
  assert.ok(await target.exists(chunkRef), 'the remaining publication still owns its chunks');
});
