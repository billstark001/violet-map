import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { test, type TestContext } from 'node:test';
import { deflateSync, gunzipSync } from 'node:zlib';
import { LocalStorage } from '@violet-map/storage/local';
import { ResourcePublisher } from '../src/publisher.js';
import { parsePublicationEntry, PublicationStore } from '../src/publication.js';
import { createWorldSource } from '../src/sources/worldChunks.js';
import { createTopMapSource } from '../src/topMapSource.js';
import {
  TOPMAP_COLOR_VERSION,
  TOPMAP_LIGHT_VERSION,
  topMapAction,
  topMapParameters,
  topMapTerrainDigest,
} from '../src/topMapDependencies.js';
import { SnapshotGate } from '../src/snapshotGate.js';
import { InvalidationCoordinator } from '../src/invalidation.js';
import { ResourceGenerator } from '../src/generator.js';
import { BlobRepository, ByteBudget, MemoryActionIndex, PublicTarget, Singleflight } from '../src/index.js';
import { artifactRef, sha256, verifyArtifact } from '@violet-map/storage';

const deferred = () => {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
};

const timerTurn = () => new Promise<void>((resolve) => setTimeout(resolve, 10));

async function fixture(
  t: TestContext,
  render: () => Promise<string | void> = async () => {},
  project?: ConstructorParameters<typeof ResourcePublisher>[0]['publicResult'],
) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-publisher-concurrency-'));
  const storage = new LocalStorage(root),
    store = new PublicationStore(storage, storage),
    gate = new SnapshotGate();
  const options: ConstructorParameters<typeof ResourcePublisher>[0] = {
    config: {
      resources: {
        roles: ['publish'],
        source: { consistency: 'snapshot', scope: 'test', revalidateMs: 5000 },
        cache: { metadataBytes: 8 * 1024 ** 2 },
        work: { maxTasks: 1, handoffMs: 30000 },
        publication: { debounceMs: 0, maxDelayMs: 1000, retainedMs: 604800000 },
        delivery: { mode: 'public', publicBaseUrl: 'https://fixture.invalid/' },
      },
      sourceIdentity: 'fixture',
    },
    store,
    sourceGate: gate,
    coordinator: new InvalidationCoordinator(),
    mounts: {},
    repository: undefined,
    target: {} as never,
    dynamic: { worldStore: { listWorlds: async () => [] }, assets: { textureIds: async () => [] } } as never,
    content: undefined,
    generator: { discard() {} } as never,
    sessions: { sourceScope: async () => 'test' } as never,
    rootEntries: () => [],
    renderRoot: async () => {
      const digest = await render();
      return { digest: typeof digest === 'string' ? digest : 'a'.repeat(64), entries: [] };
    },
    publicResult:
      project ??
      (async () => {
        throw new Error('background publication has no online result projection');
      }),
  };
  const publisher = new ResourcePublisher(options);
  t.after(async () => {
    publisher.close();
    await publisher.drain();
    await store.close();
    await fs.rm(root, { recursive: true, force: true });
  });
  return { publisher, store, gate, options };
}

async function textureFixture(t: TestContext, count: number, handoffMiB = 64) {
  const { publisher, store, gate, options } = await fixture(t);
  const work = new ByteBudget(128 * 1024 ** 2);
  const repository = new BlobRepository({
    memoryBytes: 0,
    workBytes: work.capacity,
    workBudget: work,
    handoffBytes: handoffMiB * 1024 ** 2,
    handoffMs: 30000,
    maxTasks: 8,
    index: new MemoryActionIndex(65536),
    source: options.coordinator,
    async readPublishedDerived() {
      throw new Error('a prepared file must not be re-downloaded from the object backend');
    },
  });
  const ids = Array.from({ length: count }, (_, i) => 'minecraft:block/texture_' + i);
  const textures = new Map(ids.map((id, i) => [id, new TextEncoder().encode(i === 0 ? ids[1] : id)]));
  const assets = options.dynamic!.assets;
  assets.textureIds = async () => ids;
  assets.readTextureFile = async (id) => ({ bytes: textures.get(id)! });
  options.config.resources.work.maxTasks = 8;
  options.config.resources.cache.metadataBytes = 64 * 1024 ** 2;
  options.repository = repository;
  options.generator = new ResourceGenerator(
    repository,
    options.dynamic,
    undefined,
    gate,
    new Singleflight(10),
    new ByteBudget(0),
  );
  const objects = new Map<string, Uint8Array>();
  const channel = { active: 0, peak: 0, uploads: 0, checks: 0, verified: 0, async beforeGet() {} };
  // Keep all public objects in memory so the scale test needs neither
  // thousands of filesystem writes nor an external HTTP service.
  const target = new PublicTarget({} as never, undefined, 'https://fixture.invalid/', store, ['*'], work);
  options.target = target;
  target.ensure = async (ref, bytes) => {
    verifyArtifact(ref, bytes);
    if (!objects.has(ref.digest)) channel.uploads++;
    objects.set(ref.digest, bytes);
  };
  target.exists = async (ref) => {
    channel.checks++;
    return objects.has(ref.digest);
  };
  target.verify = async (ref, signal) => {
    const release = await work.waitReserve(ref.bytes * 2, 8, signal ?? new AbortController().signal);
    try {
      channel.active++;
      channel.verified++;
      channel.peak = Math.max(channel.peak, channel.active);
      await channel.beforeGet();
      verifyArtifact(ref, objects.get(ref.digest)!);
    } finally {
      channel.active--;
      release();
    }
  };
  t.after(() => repository.close());
  return { publisher, store, gate, options, repository, target, channel, textures, objects };
}

async function terrainFixture(t: TestContext) {
  const fixture = await textureFixture(t, 4);
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-incremental-terrain-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const source = new LocalStorage(root);
  const { options } = fixture;
  options.mounts.worlds = source;
  options.sessions.sourceScope = async () => sha256('terrain');
  options.dynamic!.topMap = { getTopMapManifest: async () => null, readTopMapTile: async () => null };
  options.dynamic!.worldStore = createWorldSource(source, {
    entities: false,
    cache: { worldListMs: 0, chunkNbtBytes: 0, regionBytes: 0 },
  });
  const regionDigests: Record<string, string> = {};
  const write = async (rx: number, records: Record<number, string>) => {
    const key = JSON.stringify(['world', 'minecraft:overworld', rx, 0]);
    const file = 'world/dimensions/minecraft/overworld/region/r.' + rx + '.0.mca';
    if (!Object.keys(records).length) {
      delete regionDigests[key];
      await source.delete(file);
      return;
    }
    const data = Buffer.alloc((2 + Object.keys(records).length) * 4096);
    let sector = 2;
    for (const [slot, content] of Object.entries(records)) {
      data.writeUInt32BE(sector * 256 + 1, Number(slot) * 4);
      const bytes = deflateSync(content);
      data.writeUInt32BE(bytes.length + 1, sector * 4096);
      data[sector * 4096 + 4] = 2;
      data.set(bytes, sector * 4096 + 5);
      sector++;
    }
    await source.write(file, data);
    regionDigests[key] = sha256(data);
  };
  await write(-1, { 0: 'one', 31: 'two', 1023: 'three' });
  await write(1, { 4: 'four' });
  return { ...fixture, write, source, snapshot: { regionDigests, targetIdentity: 'terrain-v1' } };
}

test('managed Top Maps reuse verified tiles, and changed tiles validate only their own filtered region', async (t) => {
  const { publisher, store, options, source, snapshot, write, channel } = await terrainFixture(t);
  const first = await publisher.publishIncremental(null, snapshot);
  let environment = sha256('initial environment');
  const topMap = createTopMapSource(
    source,
    () => {
      throw new Error('managed publication must not scan loose files');
    },
    async () => environment,
    async () => ({}),
  );
  options.dynamic!.topMap = topMap;
  const manifest = t.mock.method(topMap, 'getTopMapManifest');
  const dir = 'world/.violet-map/top-map';
  const tilePath = (x: number) => dir + '/minecraft%3Aoverworld/topmap/r.' + x + '.0.msgpack';
  const profile = {
    tileSizeBlocks: 512,
    sampleStride: 4,
    colorStride: 4,
    lightStride: 4,
    format: 'msgpack',
    colorVersion: TOPMAP_COLOR_VERSION,
    lightVersion: TOPMAP_LIGHT_VERSION,
    approach: 'top',
    lightMode: 'stored-first',
  };
  const tile = async (x: number, slots: Record<number, string>, body: string) => {
    const digest = topMapTerrainDigest(x, 0, new Map(Object.entries(slots).map(([i, v]) => [Number(i), sha256(v)])));
    const hash = topMapAction(digest, environment, topMapParameters(profile, true));
    const bytes = Buffer.from(body);
    await source.write(tilePath(x), bytes);
    return { x, z: 0, hash, artifact: artifactRef(bytes, 'application/msgpack', 'topmap-msgpack-v6') };
  };
  const left = { 0: 'one', 31: 'two', 1023: 'three' };
  const regions = [await tile(-1, left, 'west'), await tile(1, { 4: 'four' }, 'east')];
  const save = async () => {
    const top = {
      ...profile,
      dependency: { schemaVersion: 1, hasSkyLight: true, environment },
      regions,
      sources: regions.map((r) => ({ ...r, empty: false })),
    };
    await source.write(
      dir + '/manifest.json',
      Buffer.from(
        JSON.stringify({
          schema: 6,
          world: 'world',
          dimensions: { 'minecraft:overworld': { hasTopMap: true, topMap: top } },
        }),
      ),
    );
  };
  await save();
  const read = t.mock.method(source, 'readRange');
  const privatePage = t.mock.method(store, 'page');
  const bodies = () =>
    read.mock.calls
      .filter(
        ({ arguments: [path, , length] }) => path.endsWith('.msgpack') || (path.endsWith('.mca') && length > 4096),
      )
      .map(({ arguments: [path] }) => path);
  const before = channel.verified;
  const added = await publisher.publishIncremental(first.publicationId, snapshot);
  assert.equal(manifest.mock.callCount(), 1);
  assert.equal(channel.verified - before, 2);
  assert.equal(bodies().length, 4, 'only one local terrain and one tile read per new tile');
  assert.equal(privatePage.mock.callCount(), 0);
  read.mock.resetCalls();
  const unchanged = { ...channel };
  assert.deepEqual(await publisher.publishIncremental(added.publicationId, snapshot), added);
  assert.deepEqual(bodies(), []);
  assert.equal(privatePage.mock.callCount(), 0);
  assert.deepEqual(channel, unchanged);
  // Identical action, new output digest. Verify actual bytes before a commit.
  regions[0] = await tile(-1, left, 'recovered');
  await save();
  await source.write(tilePath(-1), Buffer.from('corrupted'));
  await assert.rejects(publisher.publishIncremental(added.publicationId, snapshot), {
    code: 'RESOURCE_INTEGRITY_FAILED',
  });
  assert.deepEqual(await store.head(), added);
  assert.deepEqual(
    bodies().filter((p) => p.endsWith('.msgpack')),
    [tilePath(-1)],
  );
  await source.write(tilePath(-1), Buffer.from('recovered'));
  const replaced = await publisher.publishIncremental(added.publicationId, snapshot);
  assert.equal(channel.verified - before, 3);
  // Neither matching old artifact bytes nor a matching old action is enough
  // when the source, environment or effective sampling profile changes.
  profile.sampleStride = 8;
  await save();
  await assert.rejects(publisher.publishIncremental(replaced.publicationId, snapshot), {
    code: 'TOPMAP_REBAKE_REQUIRED',
  });
  profile.sampleStride = 4;
  environment = sha256('different assets');
  await save();
  await assert.rejects(publisher.publishIncremental(replaced.publicationId, snapshot), {
    code: 'TOPMAP_REBAKE_REQUIRED',
  });
  environment = sha256('initial environment');
  await save();
  await write(1, { 4: 'updated' });
  await assert.rejects(publisher.publishIncremental(replaced.publicationId, snapshot), {
    code: 'TOPMAP_REBAKE_REQUIRED',
  });
  regions[1] = await tile(1, { 4: 'updated' }, 'east changed');
  await save();
  read.mock.resetCalls();
  privatePage.mock.resetCalls();
  const changed = await publisher.publishIncremental(replaced.publicationId, snapshot);
  assert.equal(privatePage.mock.callCount(), 1);
  assert.deepEqual(bodies(), ['world/dimensions/minecraft/overworld/region/r.1.0.mca', tilePath(1)]);
  assert.equal((await store.manifest(changed)).entries.filter((e) => e.selector.kind === 'top-map-tile').length, 2);
  assert.deepEqual(await publisher.publishIncremental(changed.publicationId, snapshot), changed);
  environment = sha256('new asset pack');
  regions[0] = await tile(-1, left, 'recovered');
  regions[1] = await tile(1, { 4: 'updated' }, 'new surface');
  await save();
  read.mock.resetCalls();
  const verified = channel.verified;
  const rebaked = await publisher.publishIncremental(changed.publicationId, snapshot);
  assert.notEqual(rebaked.publicationId, changed.publicationId);
  assert.equal(bodies().length, 4, 'a new asset profile invalidates both tile dependencies');
  assert.equal(channel.verified - verified, 1, 'an identical verified output survives a profile change');
  assert.deepEqual(await publisher.publishIncremental(rebaked.publicationId, snapshot), rebaked);
});

test('offline terrain publication inherits whole regions, pack slices and verified textures', async (t) => {
  const { publisher, snapshot, store, channel, write, objects, repository, textures } = await terrainFixture(t);
  const first = await publisher.publishIncremental(null, snapshot);
  const initial = await store.manifest(first);
  const previous = await store.page(initial.regions[0].artifact);
  assert.deepEqual(publisher.incrementalMetrics, {
    changedRegions: 2,
    reusedRegions: 0,
    changedChunks: 4,
    reusedChunks: 0,
    packs: 2,
  });
  assert.equal(previous.chunks.length, 3);
  assert.equal(new Set(previous.chunks.map((c) => c.pack!.artifact.digest)).size, 1);
  for (const entry of previous.chunks) {
    const { artifact, offset, bytes } = entry.pack!;
    const pack = objects.get(artifact.digest)!;
    verifyArtifact(entry.artifact, gunzipSync(pack.subarray(offset, offset + bytes)));
    assert.throws(() => parsePublicationEntry({ ...entry, pack: { artifact, offset: artifact.bytes, bytes } }), {
      code: 'UNSUPPORTED_RESOURCE_FORMAT',
    });
  }
  const before = { ...channel };
  const readPage = t.mock.method(store, 'page');
  assert.deepEqual(await publisher.publishIncremental(first.publicationId, snapshot), first);
  assert.equal(readPage.mock.callCount(), 0);
  assert.deepEqual(channel, before, 'a no-op must not probe any public artifact');
  assert.deepEqual(publisher.incrementalMetrics, {
    reusedRegions: 2,
    changedRegions: 0,
    reusedChunks: 4,
    changedChunks: 0,
    packs: 0,
  });
  await write(-1, { 0: 'changed', 31: 'two' });
  const second = await publisher.publishIncremental(first.publicationId, snapshot);
  assert.equal(readPage.mock.callCount(), 1);
  assert.deepEqual(publisher.incrementalMetrics, {
    reusedRegions: 1,
    changedRegions: 1,
    reusedChunks: 2,
    changedChunks: 1,
    packs: 1,
  });
  assert.equal(channel.uploads - before.uploads, 2, 'one compressed change and one public index');
  assert.equal(channel.verified - before.verified, 2);
  assert.equal(channel.checks - before.checks, 4, 'two commit barriers, no checks on inherited objects');
  const updated = await store.manifest(second);
  const current = await store.page(updated.regions[0].artifact);
  assert.equal(current.chunks.length, 2);
  assert.deepEqual(current.chunks[1], previous.chunks[1]);
  assert.notEqual(current.chunks[0].pack!.artifact.digest, previous.chunks[0].pack!.artifact.digest);
  assert.deepEqual(updated.regions[1], initial.regions[1]);
  await write(1, {});
  textures.set('minecraft:block/texture_1', new Uint8Array([1, 2, 3]));
  const third = await publisher.publishIncremental(second.publicationId, snapshot);
  assert.equal((await store.manifest(third)).regions.length, 1);
  assert.equal(channel.uploads - before.uploads, 3, 'deletion and a changed texture only upload that texture');
  assert.equal((await publisher.verify()).publicationId, third.publicationId);
  assert.equal(await publisher.reindex(), textures.size + 2);
  assert.equal(repository.work.bytes, 0);
  assert.equal(repository.handoff.budget.bytes, 0);
});

test('incremental snapshots fail closed on drift, target changes and public integrity errors', async (t) => {
  const { publisher, store, snapshot, channel, target, write, repository } = await terrainFixture(t);
  const first = await publisher.publishIncremental(null, snapshot);
  await assert.rejects(publisher.publishIncremental(null, snapshot), { code: 'PUBLICATION_CONFLICT' });
  await assert.rejects(publisher.publishIncremental(first.publicationId, { ...snapshot, regionDigests: {} }), {
    code: 'SOURCE_SNAPSHOT_CHANGED',
  });
  const more = { ...snapshot.regionDigests, unexpected: sha256('not in source') };
  await assert.rejects(publisher.publishIncremental(first.publicationId, { ...snapshot, regionDigests: more }), {
    code: 'SOURCE_SNAPSHOT_CHANGED',
  });
  const before = { ...channel };
  const next = await publisher.publishIncremental(first.publicationId, {
    ...snapshot,
    targetIdentity: 'another bucket',
  });
  assert.equal(channel.verified - before.verified, before.verified, 'changing targets requires full verification');
  const stale = { ...snapshot.regionDigests };
  await write(1, { 4: 'four', 5: 'new' });
  await assert.rejects(publisher.publishIncremental(next.publicationId, { ...snapshot, regionDigests: stale }), {
    code: 'SOURCE_SNAPSHOT_CHANGED',
  });
  target.exists = async () => false;
  await assert.rejects(publisher.publishIncremental(next.publicationId, snapshot), { code: 'RESOURCE_NOT_PUBLISHED' });
  assert.deepEqual(await store.head(), next);
  assert.equal(repository.work.bytes, 0);
});

test('a large texture catalog is deterministic, bounded and reuses unchanged public artifacts', async (t) => {
  const count = 3664;
  const { publisher, store, channel, textures, repository } = await textureFixture(t, count);
  channel.beforeGet = () => new Promise<void>((resolve) => setImmediate(resolve));
  const head = await publisher.publish(null);
  assert.equal((await store.manifest(head)).entries.length, count);
  assert.ok(channel.peak > 1 && channel.peak <= 8);
  assert.equal(channel.uploads, count - 1);
  assert.equal(channel.checks, 2 * (count - 1), 'each commit barrier independently verifies all distinct objects');
  assert.equal(channel.verified, count - 1);
  const generations = repository.metrics.generation;
  assert.deepEqual(await publisher.publish(head.publicationId), head);
  assert.equal(repository.metrics.generation, generations);
  assert.equal(channel.uploads, count - 1);
  assert.equal(channel.verified, 2 * (count - 1), 'a fresh publication rechecks the public channel');
  textures.set('minecraft:block/texture_1', new Uint8Array([0, 1, 2]));
  const next = await publisher.publish(head.publicationId);
  assert.notEqual(next.publicationId, head.publicationId);
  assert.equal(channel.uploads, count);
  assert.equal(repository.metrics.generation, generations + 1);
  assert.equal(repository.handoff.budget.bytes, 0);
  assert.equal(repository.work.bytes, 0);
});

test('a failed public verification drains sibling workers before releasing the snapshot', async (t) => {
  const { publisher, store, gate, repository, channel } = await textureFixture(t, 24);
  const blocked = deferred(),
    unblock = deferred();
  let next = 0;
  channel.beforeGet = async () => {
    if (++next === 1) {
      blocked.resolve();
      await unblock.promise;
    } else throw new Error('injected verification failure');
  };
  const failed = assert.rejects(publisher.publish(null), /injected verification failure/);
  await blocked.promise;
  let entered = false;
  const write = gate.write(async () => {
    entered = true;
  });
  await timerTurn();
  assert.equal(entered, false);
  unblock.resolve();
  await Promise.all([failed, write]);
  assert.equal(await store.head(), null);
  assert.equal(repository.handoff.budget.bytes, 0);
  assert.equal(repository.work.bytes, 0);
  assert.equal(channel.active, 0);
});

test(
  'eight publication workers make progress with capacity for one handoff and drain under metadata pressure',
  { timeout: 5000 },
  async (t) => {
    const { publisher, store, repository, options } = await textureFixture(t, 40, 16);
    const head = await publisher.publish(null);
    options.config.resources.cache.metadataBytes = 16 * 1024;
    await assert.rejects(publisher.publish(head.publicationId), { code: 'RESOURCE_BUSY' });
    assert.deepEqual(await store.head(), head);
    assert.equal(repository.handoff.budget.bytes, 0);
    assert.equal(repository.work.bytes, 0);
  },
);

test('public HTTP verification waits for work capacity, cancels queued reads and releases failed reads', async (t) => {
  const { store } = await fixture(t);
  const payload = new Uint8Array([1, 2, 3, 4]);
  const ref = artifactRef(payload, 'image/png', 'png');
  const work = new ByteBudget(2 * payload.byteLength);
  const target = new PublicTarget({} as never, undefined, 'https://fixture.invalid/', store, ['*'], work);
  const started = deferred(),
    release = deferred();
  let fetches = 0;
  t.mock.method(globalThis, 'fetch', async () => {
    assert.equal(work.bytes, work.capacity);
    if (++fetches === 1) {
      started.resolve();
      await release.promise;
    }
    if (fetches === 2) return new Response(null, { status: 503 });
    return new Response(fetches === 4 ? new Uint8Array(4) : payload, {
      headers: {
        'cache-control': 'public, max-age=31536000, immutable',
        'access-control-allow-origin': '*',
        'content-type': ref.mediaType,
      },
    });
  });
  const first = target.verify(ref);
  await started.promise;
  const canceled = new AbortController();
  const abandoned = target.verify(ref, canceled.signal);
  const surviving = target.verify(ref);
  assert.equal(work.queuedTasks, 2);
  canceled.abort(new Error('no longer requested'));
  await assert.rejects(abandoned, /no longer requested/);
  assert.equal(fetches, 1);
  release.resolve();
  await Promise.all([first, surviving]);
  assert.equal(fetches, 3);
  await assert.rejects(target.verify(ref), { code: 'RESOURCE_INTEGRITY_FAILED' });
  assert.equal(target.metrics.verifyGet, 4, 'the transient retry is counted, the canceled queue entry is not');
  assert.equal(work.bytes, 0);
  assert.equal(work.queuedTasks, 0);
});

test('automatic reconciliation waits for foreground preparation and still publishes the complete closure', async (t) => {
  const entered = deferred(),
    release = deferred();
  let first = true;
  const { publisher, store } = await fixture(t, async () => {
    if (first) {
      first = false;
      entered.resolve();
      await release.promise;
    }
  });
  const preparing = publisher.prepare();
  await entered.promise;
  publisher.schedule();
  await timerTurn();
  assert.equal(await store.publicationState(), null);
  release.resolve();
  await preparing;
  await publisher.drain();
  assert.ok(await store.head());
  assert.equal(publisher.state.publication, 'ready');
});

test('shutdown during online link projection cannot report a newly ready task', async (t) => {
  const entered = deferred(),
    release = deferred();
  const { publisher, store } = await fixture(t, undefined, async () => {
    entered.resolve();
    await release.promise;
    return {
      head: { mode: 'public', publicationId: (await store.head())!.publicationId } as never,
      resources: [],
    };
  });
  publisher.start(null);
  await entered.promise;
  publisher.close();
  release.resolve();
  await publisher.drain();
  assert.ok(await store.head(), 'the completed conditional commit remains authoritative');
  assert.equal(publisher.taskStatus()?.state, 'failed');
  assert.equal(publisher.taskStatus()?.result, undefined);
});

test('an already canceled reviewed publication performs no new source preparation', async (t) => {
  let renders = 0;
  const { publisher, store } = await fixture(t, async () => {
    renders++;
  });
  const prepared = await publisher.prepare();
  const controller = new AbortController();
  controller.abort(new Error('canceled before preparation'));
  await assert.rejects(publisher.publish(null, prepared, controller.signal), /canceled before preparation/);
  assert.equal(renders, 1);
  assert.equal(await store.head(), null);
});

test('a completed stable readiness intent does not suppress a later source publication with the same parent', async (t) => {
  let digest = 'a'.repeat(64);
  const { publisher, store } = await fixture(
    t,
    async () => digest,
    async () => ({
      head: { mode: 'public', publicationId: (await store.head())!.publicationId } as never,
      resources: [],
    }),
  );
  const original = await publisher.publish(null);
  const stable = publisher.start(original.publicationId);
  await publisher.drain();
  assert.equal(publisher.taskStatus(stable.id)?.state, 'ready');
  assert.equal((await store.head())?.publicationId, original.publicationId);
  digest = 'b'.repeat(64);
  const changed = publisher.start(original.publicationId);
  assert.notEqual(changed.id, stable.id);
  await publisher.drain();
  const ready = publisher.taskStatus(changed.id)!;
  assert.equal(ready.state, 'ready');
  assert.ok(ready.result && ready.result.head.mode === 'public');
  assert.notEqual(ready.result.head.publicationId, original.publicationId);
  assert.equal(ready.result.head.publicationId, (await store.head())?.publicationId);
});

test('an automatic publisher queued before a source mutation rechecks the durable snapshot requirement on admission', async (t) => {
  let rendered = false;
  const { publisher, gate, store } = await fixture(t, async () => {
    rendered = true;
  });
  const release = deferred();
  const mutation = gate.write(async () => {
    await release.promise;
    publisher.state.requiresSourceSnapshot = true;
    publisher.state.publication = 'pending';
    await store.pending('pending', undefined, true);
  });
  publisher.schedule();
  await timerTurn();
  release.resolve();
  await mutation;
  await publisher.drain();
  assert.equal(rendered, false);
  assert.equal(await store.head(), null);
  assert.equal(publisher.state.publication, 'pending');
  assert.equal((await store.publicationState())?.requiresSourceSnapshot, true);
});

test('failed background status is serialized before a following source snapshot marker', async (t) => {
  const { publisher, store, gate } = await fixture(t, async () => {
    throw new Error('injected build failure');
  });
  const pending = store.pending.bind(store),
    failed = deferred(),
    release = deferred();
  t.mock.method(store, 'pending', async (...args: Parameters<typeof pending>) => {
    if (args[0] === 'failed') {
      failed.resolve();
      await release.promise;
    }
    return pending(...args);
  });
  publisher.schedule();
  await failed.promise;
  let entered = false;
  const mutation = gate.write(async () => {
    entered = true;
    publisher.state.requiresSourceSnapshot = true;
    publisher.state.publication = 'pending';
    await store.pending('pending', undefined, true);
  });
  await timerTurn();
  assert.equal(entered, false);
  release.resolve();
  await mutation;
  await publisher.drain();
  assert.equal((await store.publicationState())?.requiresSourceSnapshot, true);
  assert.equal(publisher.state.publication, 'pending');
});
