import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { test, type TestContext } from 'node:test';
import { LocalStorage } from '@violet-map/storage/local';
import { ResourcePublisher } from '../src/publisher.js';
import { PublicationStore } from '../src/publication.js';
import { SnapshotGate } from '../src/snapshotGate.js';
import { InvalidationCoordinator } from '../src/invalidation.js';
import { ResourceGenerator } from '../src/generator.js';
import { BlobRepository, ByteBudget, MemoryActionIndex, PublicTarget, Singleflight } from '../src/index.js';
import { artifactRef, verifyArtifact } from '@violet-map/storage';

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
  return { publisher, store, gate, options, repository, target, channel, textures };
}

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
