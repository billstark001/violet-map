import { planFixtureDemands } from './helpers/scheduling.js';
import { ChunkScheduler } from '../src/scheduling/chunkScheduler.js';
import { LoadingMetrics } from '../src/diagnostics/loadingMetrics.js';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setImmediate as nextTurn } from 'node:timers/promises';
import { resourceClient } from '../src/resources/client.js';
import { resourceDownloader } from '../src/resources/download.js';
import { ChunkRuntime } from '../src/runtime/chunkRuntime.js';
import { encode } from '@msgpack/msgpack';
import { chunkKey } from '../src/worker/protocol.js';

test('preloading keeps scheduling until its buffer budget, first live view or disposal', (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  const ticks: string[] = [];
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    terrain: { setView() {}, meshBytes: 0, dispose() {} },
    budget: { workerBytes: 1024 },
    requests: new AbortController(),
    scheduler: new ChunkScheduler(),
    metrics: new LoadingMetrics(),
    chunks: new Map(),
    deferredMeshTimers: new Map(),
    meshJobs: new Map(),
    workers: [],
    tick(view: string) {
      ticks.push(view);
    },
  });
  runtime.preload('initial', assert.fail);
  t.mock.timers.tick(80);
  assert.deepEqual(ticks, ['initial', 'initial']);
  runtime.terrain.meshBytes = 128;
  t.mock.timers.tick(500);
  assert.equal(ticks.length, 2);
  runtime.update('live', performance.now(), true);
  runtime.terrain.meshBytes = 0;
  t.mock.timers.tick(500);
  assert.deepEqual(ticks, ['initial', 'initial', 'live']);
  runtime.preload('cancelled', assert.fail);
  runtime.dispose();
  t.mock.timers.tick(500);
  assert.equal(ticks.length, 4);
});

test('empty I/O wakeups skip dispatch and the worker scan', () => {
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    workers: [{}],
    scheduler: new ChunkScheduler(),
    workerExecution: () => assert.fail('scanned workers for empty queue'),
  });
  runtime.flushIoQueue('hash');
  runtime.flushIoQueue('fetch');
});

test('mobile mesh admission resumes on the next draw even before the next scheduler tick', () => {
  let dispatches = 0;
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    workers: [{}],
    meshJobs: new Map(),
    chunks: new Map(),
    budget: { meshFrameBytes: 1024 },
    frameMeshBytes: 1024,
    frameMeshCount: 1,
    flushIoQueue() {},
    lastUpdate: 100,
    terrain: { setView() {} },
    scheduler: {
      dispatchWorkers() {
        dispatches++;
        return { discard: [], start: [] };
      },
      nextWork() {
        return { meshTasks: [] };
      },
    },
  });
  runtime.flushMeshQueue();
  assert.equal(dispatches, 0);
  assert.equal(runtime.loading, true);
  runtime.update({}, 101);
  assert.equal(dispatches, 1);
  assert.equal(runtime.loading, false);
  runtime.frameMeshCount = 8;
  runtime.flushMeshQueue();
  assert.equal(dispatches, 1);
  runtime.update({}, 102);
  assert.equal(dispatches, 2);
  runtime.budget = {};
  runtime.frameMeshBytes = 4096;
  runtime.frameMeshCount = 16;
  runtime.flushMeshQueue();
  assert.equal(dispatches, 3, 'desktop has no admission cap');
});

test('a failing preload stops its timer and reports once', (t) => {
  t.mock.timers.enable({ apis: ['setInterval'] });
  let calls = 0;
  const failures: unknown[] = [];
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    terrain: { setView() {}, meshBytes: 0 },
    budget: { workerBytes: 1024 },
    tick() {
      if (++calls > 1) throw new Error('scheduler failed');
    },
  });
  runtime.preload('initial', (error: unknown) => failures.push(String(error)));
  t.mock.timers.tick(500);
  assert.equal(calls, 2);
  assert.deepEqual(failures, ['Error: scheduler failed']);
});

// Drive a mesh request through the real cache/error path, with only the worker
// boundary replaced. No browser globals or GPU device are needed.
test('a failed Worker send revokes the remaining dispatch plan and releases its execution slots', async (t) => {
  const entries = [0, 4].map((cx, index) => ({
    key: chunkKey('world', 'minecraft:overworld', cx, 0),
    cx,
    cz: 0,
    state: 'stored' as const,
    displayed: 'none' as const,
    displayedLodStep: 0,
    displayedVersion: -1,
    pendingFull: true,
    pendingLod: false,
    pendingLodStep: 0,
    pendingMeshVersion: index + 1,
    dirty: false,
    dirtyToken: 0,
    workerPins: 0,
  }));
  const chunks = new Map(entries.map((entry) => [entry.key, entry]));
  const scheduler = new ChunkScheduler();
  planFixtureDemands(scheduler, chunks, performance.now());
  let sends = 0,
    terminated = 0;
  const queued: string[] = [];
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    scheduler,
    chunks,
    metrics: new LoadingMetrics(),
    disposed: false,
    meshFlushing: false,
    meshFlushScheduled: false,
    activity: { meshRequests: 0 },
    workerRestarts: 0,
    budget: { meshWorkers: 2 },
    opts: { world: 'world', dimension: 'minecraft:overworld' },
    workers: [0, 1].map(() => ({
      postMessage() {
        sends++;
        throw new Error('Worker closed during mesh dispatch');
      },
      terminate() {
        terminated++;
      },
    })),
    meshJobs: new Map(
      entries.map((entry, index) => [
        index + 1,
        {
          entry,
          kind: 'full',
          step: 1,
          state: { phase: 'ready' },
          dependencies: [],
          startedAt: performance.now(),
        },
      ]),
    ),
    ensureNeighborhoodWorkerData: () => 'ready',
    neighborhoodCacheParts: () => ({ stable: false, parts: {} }),
    queueIo(_kind: string, key: string) {
      queued.push(key);
    },
  });
  t.after(() => {
    runtime.disposed = true;
    clearTimeout(runtime.workerRestartTimer);
  });
  assert.doesNotThrow(() => runtime.flushMeshQueue());
  clearTimeout(runtime.workerRestartTimer);
  await nextTurn();
  assert.equal(sends, 1, 'remaining decisions belong to the revoked Worker pool');
  assert.equal(terminated, 2);
  assert.equal(runtime.workerRestarts, 1);
  assert.equal(runtime.meshJobs.size, 0);
  assert.equal(runtime.workerExecution().activeTasks, 0);
  assert.equal(runtime.meshFlushing, false);
  assert.deepEqual(queued.sort(), entries.map((entry) => entry.key).sort());
  for (const entry of entries) {
    assert.equal(entry.pendingFull, false);
    assert.equal(entry.workerPins, 0);
    assert.equal(entry.state, 'hashed');
  }
});

test('unavailable IndexedDB falls back to worker meshing for both full and LOD terrain', async () => {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'indexedDB');
  Object.defineProperty(globalThis, 'indexedDB', { configurable: true, value: undefined });
  try {
    for (const kind of ['full', 'lod'] as const) {
      const entry = {
        key: 'test',
        state: 'stored',
        dirtyToken: 0,
        contentDigest: 'nbt',
        pendingMeshVersion: null,
      };
      let resolve!: (value: { kind: string; version: number }) => void;
      const started = new Promise<{ kind: string; version: number }>((done) => {
        resolve = done;
      });
      const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
        metrics: new LoadingMetrics(),
        chunks: new Map([[entry.key, entry]]),
        meshJobs: new Map(),
        versionCounter: 0,
        workers: [{}],
        fullCacheMisses: 0,
        lodCacheMisses: 0,
        disposed: false,
        ensureNeighborhoodWorkerData: () => 'ready',

        neighborhoodCacheParts: () => ({
          stable: true,
          parts: {
            world: 'test',
            dimension: 'minecraft:overworld',
            renderKey: 'test',
            cx: 0,
            cz: 0,
            contentKey: 'nbt',
          },
        }),
        flushMeshQueue() {
          const [version, job] = [...this.meshJobs][0];
          assert.equal(job.state.phase, 'waiting-input', 'cache miss waits for scheduler dispatch');
          resolve({ kind: job.kind, version });
        },
      });
      assert.equal(manager.requestMesh(entry, kind, kind === 'full' ? 1 : 2), true);
      const worker = await Promise.race([
        started,
        new Promise<never>((_, reject) => {
          const timer = setTimeout(() => reject(new Error('cache failure stalled meshing')), 1000);
          timer.unref();
        }),
      ]);
      assert.deepEqual(worker, { kind, version: 1 });
      assert.equal(manager.workerExecution().activeTasks, 0, 'cache lookup never reserves a worker execution slot');
    }
  } finally {
    if (previous) Object.defineProperty(globalThis, 'indexedDB', previous);
    else delete (globalThis as { indexedDB?: IDBFactory }).indexedDB;
  }
});

test('Worker restart revokes an unresolved cache lookup without failing the recovering chunk', async (t) => {
  const entry = {
    key: 'chunk',
    state: 'stored',
    pendingFull: false,
    pendingLod: false,
    workerPins: 0,
    dirtyToken: 0,
  };
  const failures: unknown[] = [];
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    chunks: new Map([[entry.key, entry]]),
    meshJobs: new Map(),
    metrics: new LoadingMetrics(),
    versionCounter: 0,
    workerRestarts: 0,
    workers: [{ terminate() {} }],
    budget: { meshWorkers: 1 },
    disposed: false,
    meshFlushScheduled: false,
    neighborhoodCacheParts: () => ({ stable: false, parts: {} }),
    flushMeshQueue() {},
    queueIo() {},
    lastMeshFailure(_entry: unknown, error: unknown) {
      failures.push(error);
    },
  });
  t.after(() => {
    runtime.disposed = true;
    clearTimeout(runtime.workerRestartTimer);
  });
  runtime.requestMesh(entry, 'full', 1);
  runtime.recoverWorkers('restart while cache lookup is unresolved');
  clearTimeout(runtime.workerRestartTimer);
  await nextTurn();
  assert.deepEqual(failures, []);
  assert.equal(runtime.meshJobs.size, 0);
  assert.equal(entry.state, 'hashed');
  assert.equal(entry.pendingFull, false);
});

test('superseded cache completion cannot clear the replacement job or its dirty token', async () => {
  const entry = { key: 'chunk', pendingFull: false, pendingLod: false, dirtyToken: 1 };
  const prepared: number[] = [];
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    chunks: new Map([[entry.key, entry]]),
    meshJobs: new Map(),
    metrics: new LoadingMetrics(),
    versionCounter: 0,
    workers: [{}],
    disposed: false,
    meshFlushScheduled: false,
    fullCacheMisses: 0,
    neighborhoodCacheParts: () => ({ stable: false, parts: {} }),
    flushMeshQueue() {
      for (const [version, job] of this.meshJobs) {
        assert.equal(version, 2);
        assert.equal(job.dirtyToken, 2);
        prepared.push(version);
      }
    },
    lastMeshFailure() {
      assert.fail('an obsolete cache lookup failed the replacement');
    },
  });
  runtime.requestMesh(entry, 'full', 1);
  runtime.invalidatePendingMeshes(entry);
  entry.dirtyToken = 2;
  runtime.requestMesh(entry, 'full', 1);
  await nextTurn();
  assert.ok(prepared.length > 0);
  assert.equal(runtime.meshJobs.size, 1);
  assert.equal(entry.pendingFull, true);
  assert.equal(runtime.fullCacheMisses, 1);
  runtime.finishMeshJob(1);
  assert.equal(entry.pendingFull, true);
  runtime.finishMeshJob(2);
  await nextTurn();
  assert.equal(entry.pendingFull, false);
});

test('invalid Worker precision or ownership replies rebuild the pool without stranding pending work', async (t) => {
  for (const [returnedStep, workerIndex] of [
    [1, 0],
    [3, 0],
    [8, 0],
    [2, 1],
  ]) {
    const entry = {
      key: 'chunk',
      state: 'stored',
      displayed: 'none',
      displayedLodStep: 0,
      displayedVersion: -1,
      dirty: false,
      dirtyToken: 0,
      workerPins: 1,
      pendingFull: false,
      pendingLod: true,
      pendingLodStep: 2,
      pendingMeshVersion: 1,
    };
    const queued: string[] = [];
    const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
      chunks: new Map([[entry.key, entry]]),
      disposed: false,
      workerRestarts: 0,
      metrics: new LoadingMetrics(),
      budget: { meshWorkers: 2 },
      meshFlushScheduled: false,
      meshJobs: new Map([
        [
          1,
          {
            entry,
            kind: 'lod',
            step: 2,
            state: { phase: 'worker', workerIndex: 0 },
            dependencies: [entry],
            startedAt: performance.now(),
          },
        ],
      ]),
      workers: [{ terminate() {} }, { terminate() {} }],
      queueIo(_kind: string, key: string) {
        queued.push(key);
      },
    });
    t.after(() => {
      runtime.disposed = true;
      clearTimeout(runtime.workerRestartTimer);
    });
    runtime.handleMessage(
      { type: 'lodResult', key: entry.key, version: 1, step: returnedStep, mesh: null },
      workerIndex,
    );
    clearTimeout(runtime.workerRestartTimer);
    await nextTurn();
    assert.equal(runtime.workerRestarts, 1);
    assert.equal(runtime.meshJobs.size, 0);
    assert.equal(runtime.workerExecution().activeTasks, 0);
    assert.equal(entry.pendingLod, false);
    assert.equal(entry.pendingLodStep, 0);
    assert.equal(entry.workerPins, 0);
    assert.equal(entry.state, 'hashed');
    assert.deepEqual(queued, ['chunk']);
  }
});

test('disposing a manager cancels pending IO and ignores even an unabortable late response', async (t) => {
  const original = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = original;
  });
  for (const kind of ['hash', 'chunk'] as const) {
    for (const abortable of [true, false]) {
      let calls = 0;
      let signal!: AbortSignal;
      let finish!: (response: Response) => void;
      globalThis.fetch = (_input, init) => {
        calls++;
        signal = init!.signal!;
        return new Promise((resolve, reject) => {
          finish = resolve;
          if (abortable)
            signal.addEventListener('abort', () => reject(new DOMException('cancelled', 'AbortError')), { once: true });
        });
      };
      const entry = { key: 'test', state: kind === 'hash' ? 'checking' : 'hashed', cx: 0, cz: 0 };
      const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
        metrics: new LoadingMetrics(),
        opts: { world: 'test', dimension: 'minecraft:overworld' },
        requests: new AbortController(),
        disposed: false,
        coverageSeq: 0,
        chunks: new Map([[entry.key, entry]]),
        checking: 0,
        fetching: 0,

        markUnavailable: () => {
          throw new Error('late IO mutated a disposed chunk');
        },
        reportStats: () => {
          throw new Error('late IO reported stats');
        },

        scheduler: { clear() {} },
        terrain: { dispose() {} },

        hashTimer: null,
        fetchTimer: null,
        deferredMeshTimers: new Map(),
        meshJobs: new Map(),

        workers: [],
      });
      const request = kind === 'hash' ? manager.fetchHashBatch([entry.key]) : manager.fetchBatch([entry.key]);
      await (kind === 'hash' ? manager.fetchHashBatch([entry.key]) : manager.fetchBatch([entry.key]));
      assert.equal(calls, 1, 'an in-flight entry cannot start a duplicate request');
      manager.dispose();
      manager.dispose();
      assert.equal(signal.aborted, true);
      if (!abortable) finish(new Response(encode({ chunks: [{ cx: 0, cz: 0, missing: true }] })));
      await request;
      assert.equal(manager.chunks.size, 0);
      assert.equal(manager.checking, 0);
      assert.equal(manager.fetching, 0);
      assert.equal(manager.hashTimer, null);
      assert.equal(manager.fetchTimer, null);
    }
  }
});

test('the first resolved hash starts an idle Full mesh without waiting for a camera tick', async (t) => {
  t.mock.method(resourceClient, 'head', async () => ({ mode: 'server', renderRoot: 'root' }));
  t.mock.method(resourceClient, 'assertCurrent', () => {});
  t.mock.method(resourceClient, 'resolve', async () => ({
    resources: [{ resource: {}, contentDigest: 'known', terrainDigest: 'known' }],
  }));
  const scheduler = new ChunkScheduler();
  const requests: string[] = [];
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    opts: { world: 'first-frame', dimension: 'minecraft:overworld', renderRoot: 'root', dimensionDef: {} },
    scheduler,
    requests: new AbortController(),
    metrics: new LoadingMetrics(),
    checking: 0,
    fetching: 0,
    chunks: new Map(),
    workers: [{}],
    meshJobs: new Map(),
    budget: {},
    requestMesh(entry: { key: string }, kind: string) {
      assert.equal(kind, 'full');
      requests.push(entry.key);
      return false;
    },
  });
  const entry = runtime.ensureEntry(0, 0);
  planFixtureDemands(scheduler, runtime.chunks, performance.now());
  await runtime.fetchHashBatch([entry.key]);
  assert.equal(entry.state, 'hashed');
  assert.deepEqual(requests, [entry.key]);
});

test('eviction cancels only a batch with no surviving leases and ignores reused keys', async (t) => {
  const world = 'eviction';
  const dimension = 'minecraft:overworld';
  const head = { mode: 'server', renderRoot: 'root' };
  t.mock.method(resourceClient, 'head', async () => head);
  t.mock.method(resourceClient, 'assertCurrent', () => {});
  let gate: PromiseWithResolvers<void>;
  let transport: AbortSignal;
  t.mock.method(resourceClient, 'resolve', async (selectors, _world, signal) => {
    transport = signal!;
    await gate.promise; // This resolve ignores cancellation and finishes late.
    return { resources: selectors.map(() => ({ missing: true })) };
  });
  t.mock.method(resourceDownloader, 'download', async (ref, signal) => {
    transport = signal!;
    await gate.promise;
    transport.throwIfAborted();
    return encode({ schemaVersion: 1, cx: Number(ref.url), cz: 0, data: Uint8Array.of(1) });
  });

  for (const stage of ['hash', 'renewal', 'body']) {
    for (const keepSecond of [false, true]) {
      gate = Promise.withResolvers<void>();
      const entries = [0, 1].map((cx) => ({
        key: chunkKey(world, dimension, cx, 0),
        cx,
        cz: 0,
        state: stage === 'hash' ? 'checking' : 'hashed',
        workerPins: 0,
        contentDigest: 'same',
        resolution:
          stage === 'body'
            ? {
                head,
                world,
                cx,
                cz: 0,
                validUntil: Date.now() + 30000,
                contentDigest: 'same',
                resource: { url: String(cx) },
              }
            : undefined,
      }));
      const accepted: number[] = [];
      const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
        opts: { world, dimension, renderRoot: head.renderRoot },
        chunks: new Map(entries.map((entry) => [entry.key, entry])),
        scheduler: new ChunkScheduler(),
        metrics: new LoadingMetrics(),
        budget: { chunkDownloadConcurrency: 2 },
        requests: new AbortController(),
        terrain: { remove() {} },
        workers: [],
        checking: 0,
        fetching: 0,
        retryIo: assert.fail,
        markUnavailable(entry: { cx: number; state: string }) {
          entry.state = 'absent';
          accepted.push(entry.cx);
        },
        handleFetchedChunk(payload: { cx: number }) {
          accepted.push(payload.cx);
        },
      });
      const keys = entries.map((e) => e.key);
      const request = stage === 'hash' ? runtime.fetchHashBatch(keys) : runtime.fetchBatch(keys);
      await nextTurn();
      runtime.dropEntry(keys[0], entries[0]);
      runtime.chunks.set(keys[0], { ...entries[0] });
      assert.equal(transport!.aborted, false);
      if (!keepSecond) runtime.dropEntry(keys[1], entries[1]);
      assert.equal(transport!.aborted, !keepSecond, stage);
      assert.equal(runtime.requests.signal.aborted, false);
      gate.resolve();
      await request;
      assert.deepEqual(accepted, keepSecond ? [1] : []);
      assert.equal(runtime.checking + runtime.fetching, 0);
    }
  }
});

test('reloaded identical columns do not invalidate neighbors, and stale worker replies cannot change readiness', () => {
  const key = (cx: number) => chunkKey('world', 'minecraft:overworld', cx, 0);
  const center = {
    key: key(0),
    cx: 0,
    cz: 0,
    state: 'decoding',
    contentDigest: 'same',
    workerReadyMask: 0,
    estimatedColumnBytes: 0,
  };
  const neighbor = {
    key: key(1),
    cx: 1,
    cz: 0,
    displayed: 'full',
    state: 'stored',
    dirty: false,
    dirtyToken: 0,
  };
  const requested: boolean[] = [];
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
    metrics: new LoadingMetrics(),
    opts: { world: 'world', dimension: 'minecraft:overworld' },
    chunks: new Map([
      [center.key, center],
      [neighbor.key, neighbor],
    ]),
    workers: [0, 1].map(() => ({
      postMessage: (message: { includeClimate: boolean }) => requested.push(message.includeClimate),
    })),
    terrain: { updateSurface() {} },
    scheduler: { notify() {} },
    flushMeshQueue() {},
    reportStats() {},
  });
  manager.sendChunkToWorkers({ type: 'chunk', key: center.key }, new ArrayBuffer(1));
  assert.deepEqual(requested, [true, false]);
  const climate = { minY: 0, samples: '', water: '', palette: ['minecraft:plains'] };
  const ready = (contentDigest: string, index: number) =>
    manager.handleMessage(
      {
        type: 'chunkReady',
        key: center.key,
        contentDigest,
        surfaceY: 64,
        biome: 'minecraft:plains',
        climate: requested[index] ? climate : undefined,
      },
      index,
    );
  ready('same', 0);
  ready('same', 1);
  assert.equal(manager.climateAt(0, 0), climate, 'a later worker acknowledgement must preserve the camera grid');
  assert.equal(neighbor.dirtyToken, 1);
  center.state = 'decoding';
  center.workerReadyMask = 0;
  neighbor.dirty = false;
  ready('same', 0);
  ready('same', 1);
  assert.equal(neighbor.dirtyToken, 1, 're-residency alone is not a content change');
  center.state = 'decoding';
  center.workerReadyMask = 0;
  center.contentDigest = 'changed';
  ready('same', 0);
  assert.equal(center.workerReadyMask, 0);
  ready('changed', 0);
  ready('changed', 1);
  assert.equal(neighbor.dirtyToken, 2);
});

test('active neighborhood pins prevent eviction and settle exactly once', async () => {
  const dependency = {
    key: 'dependency',
    state: 'stored',
    contentDigest: 'same',
    workerKeepUntil: 0,
    workerPins: 1,
    workerReadyMask: 1,
  };
  const drops: unknown[] = [];
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
    metrics: new LoadingMetrics(),
    chunks: new Map([[dependency.key, dependency]]),
    meshJobs: new Map([
      [1, { entry: dependency, dependencies: [dependency], state: { phase: 'worker', workerIndex: 0 } }],
    ]),
    workers: [{}],
    meshFlushScheduled: false,
    disposed: false,
    broadcast(message: unknown) {
      drops.push(message);
    },
    flushMeshQueue() {},
  });
  assert.equal(manager.releaseWorkerData(dependency), false);
  manager.finishMeshJob(1);
  manager.finishMeshJob(1);
  await Promise.resolve();
  assert.equal(dependency.workerPins, 0);
  assert.equal(manager.workerExecution().activeTasks, 0);
  assert.deepEqual(manager.workerExecution().loads, [0]);
  assert.equal(manager.releaseWorkerData(dependency), true);
  assert.equal(dependency.state, 'hashed');
  assert.equal(drops.length, 1);
});

test('a replaced or deleted column retires its climate and all worker copies before neighbor repairs', () => {
  for (const missing of [false, true]) {
    const drops: string[] = [];
    const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
      metrics: new LoadingMetrics(),
      opts: {
        world: 'world',
        dimension: 'minecraft:overworld',
        renderRoot: 'root',
        dimensionDef: { defaultBiome: 'minecraft:plains' },
      },
      chunks: new Map(),
      workers: [0, 1].map(() => ({
        postMessage(message: { type: string; key: string }) {
          assert.equal(message.type, 'drop');
          drops.push(message.key);
        },
      })),
      terrain: { remove() {}, updateSurface() {} },
      scheduler: { notify() {} },
      flushMeshQueue() {},
      reportStats() {},
    });
    const center = runtime.ensureEntry(0, 0);
    const neighbor = runtime.ensureEntry(-1, 1);
    neighbor.displayed = 'full';
    const climate = { minY: 0, samples: '', water: String.fromCharCode(32, 8 * 4096, 33), palette: ['ocean'] };
    Object.assign(center, {
      state: missing ? 'stored' : 'hashed',
      contentDigest: 'old',
      workerReadyMask: missing ? 3 : 0,
      estimatedColumnBytes: 4000,
      biome: 'ocean',
      surfaceY: 120,
      climate,
    });
    assert.equal(runtime.climateAt(0, 0), climate);
    if (missing) {
      runtime.markUnavailable(center, 'absent', true);
      assert.deepEqual(drops, [center.key, center.key], 'absent neighbors must be absent from every worker snapshot');
      runtime.markUnavailable(center, 'absent', true);
    } else {
      runtime.handleFetchedResolution({ head: { renderRoot: 'root' }, cx: 0, cz: 0, contentDigest: 'new' });
      assert.equal(center.state, 'hashed');
    }
    assert.equal(runtime.climateAt(0, 0), undefined);
    assert.equal(center.climate, undefined);
    assert.equal(center.biome, 'minecraft:plains');
    assert.equal(center.surfaceY, 64);
    assert.equal(center.workerReadyMask, 0);
    assert.equal(center.estimatedColumnBytes, 0);
    if (!missing) {
      center.state = 'decoding';
      for (const index of [1, 0])
        runtime.handleMessage({ type: 'chunkReady', key: center.key, contentDigest: 'new', surfaceY: 90 }, index);
    }
    assert.equal(neighbor.dirtyToken, 1, 'one source change only needs one neighbor repair');
  }
});

test('a known neighborhood hits cached geometry before restoring any worker columns', async () => {
  await import('fake-indexeddb/auto');
  const { putCachedMesh, clearMeshCache, setMeshCacheEnabled } = await import('../src/resources/meshCache.js');
  setMeshCacheEnabled(true);
  await clearMeshCache();
  const entries = Array.from({ length: 9 }, (_, i) => {
    const cx = (i % 3) - 1,
      cz = Math.floor(i / 3) - 1;
    return {
      key: chunkKey('world', 'minecraft:overworld', cx, cz),
      cx,
      cz,
      state: 'hashed',
      contentDigest: 'unchanged',
      pendingFull: false,
      pendingLod: false,
      dirtyToken: 0,
      dirty: true,
    };
  });
  const center = entries[4];
  let displays = 0;
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
    metrics: new LoadingMetrics(),
    chunks: new Map(entries.map((e) => [e.key, e])),
    opts: {
      sourceScope: 'scope',
      world: 'world',
      dimension: 'minecraft:overworld',
      dimensionDef: { defaultBiome: 'minecraft:plains' },
      renderRoot: 'r',
    },
    workers: [{}],
    meshJobs: new Map(),
    versionCounter: 0,
    fullCacheHits: 0,
    disposed: false,
    scheduler: { shouldAcceptMeshResult: () => true, notify() {} },
    terrain: { remove() {} },
    flushMeshQueue() {},
    ensureNeighborhoodWorkerData() {
      throw Error('cached geometry must not require resident NBT');
    },
    applyMesh() {
      displays++;
    },
  });
  const cache = manager.neighborhoodCacheParts(center);
  assert.equal(cache.stable, true, 'digests stay known when columns are evicted');
  const climate = { minY: 0, samples: '', water: '', palette: ['minecraft:crimson_forest'] };
  await putCachedMesh(
    { ...cache.parts, step: 1 },
    { mode: 'full', sections: [], column: { climate, biome: 'minecraft:plains', surfaceY: 128 } },
  );
  assert.equal(manager.requestMesh(center, 'full', 1), true);
  await new Promise<void>((resolve) => setImmediate(resolve));
  assert.equal(displays, 1);
  assert.deepEqual(manager.climateAt(center.cx, center.cz), climate);
  assert.equal(center.surfaceY, 128);
  assert.equal(manager.meshJobs.size, 0);
  assert.equal(manager.workerExecution().activeTasks, 0);
  // Change a diagonal after the lookup begins, before the cached promise settles.
  assert.ok(manager.requestMesh(center, 'full', 1));
  manager.markUnavailable(entries[0], 'absent', true);
  await nextTurn();
  assert.equal(displays, 1, 'stale cached geometry must not replace a visible mesh');
  assert.equal(center.dirty, true);
  assert.equal(center.pendingFull, false);
  assert.notEqual(manager.neighborhoodCacheParts(center).parts.contentKey, cache.parts.contentKey);
  await clearMeshCache();
});

test('late neighbor digests repair provisional full and LOD boundaries even without a chunkReady', async (t) => {
  await import('fake-indexeddb/auto');
  const { clearMeshCache, putCachedMesh, setMeshCacheEnabled } = await import('../src/resources/meshCache.js');
  setMeshCacheEnabled(true);
  await clearMeshCache();
  t.after(clearMeshCache);
  for (const kind of ['full', 'lod'] as const) {
    const step = kind === 'full' ? 1 : 2;
    const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
      opts: {
        world: 'world',
        dimension: 'minecraft:overworld',
        renderRoot: 'r',
        sourceScope: kind,
        dimensionDef: { defaultBiome: 'minecraft:plains' },
      },
      chunks: new Map(),
      meshJobs: new Map(),
      metrics: new LoadingMetrics(),
      workers: [{ postMessage() {} }],
      activity: { meshRequests: 0, meshApplications: 0 },
      budget: {},
      versionCounter: 0,
      fullCacheHits: 0,
      lodCacheHits: 0,
      scheduler: { notify() {}, shouldAcceptMeshResult: () => true, demandFor: () => ({ targetStep: step }) },
      terrain: {
        replace: () => ({ displayed: kind, displayedLodStep: step }),
        updateSurface() {},
      },
      flushMeshQueue() {},
      reportStats() {},
    });
    for (let dz = -2; dz <= 1; dz++) for (let dx = -1; dx <= 2; dx++) runtime.ensureEntry(dx, dz).state = 'absent';
    const center = runtime.ensureEntry(0, 0);
    Object.assign(center, { state: 'stored', contentDigest: 'center' });
    const late = runtime.ensureEntry(1, kind === 'full' ? 0 : -1);
    late.state = 'resolving';
    const warm = runtime.ensureEntry(1, 1 + late.cz);
    Object.assign(warm, { state: 'stored', contentDigest: 'warm', displayed: 'full' });
    const partial = runtime.neighborhoodCacheParts(center);
    assert.equal(partial.stable, false);
    const version = runtime.beginPendingMesh(center, kind, step, partial);
    runtime.dispatchWorkerMesh(center, kind, step, version, 0);
    assert.equal(runtime.meshJobs.get(version).cacheParts, null);
    const finish = () =>
      runtime.handleMessage(
        kind === 'full'
          ? { type: 'meshResult', version, key: center.key, sections: [] }
          : { type: 'lodResult', version, key: center.key, step, mesh: null },
        0,
      );
    if (kind === 'full') finish();
    const resolution = { head: { renderRoot: 'r' }, cx: late.cx, cz: late.cz, contentDigest: 'late' };
    runtime.handleFetchedResolution(resolution);
    if (kind === 'lod') finish();
    assert.equal(center.dirty, true, 'the provisional result cannot clear a later invalidation');
    assert.equal(center.dirtyToken, 1);
    assert.equal(warm.dirtyToken, 0);
    assert.equal(late.state, 'hashed');
    runtime.handleFetchedResolution(resolution);
    assert.equal(center.dirtyToken, 1, 'duplicate metadata must not repeat the repair');
    const complete = runtime.neighborhoodCacheParts(center);
    assert.equal(complete.stable, true);
    const column = {
      surfaceY: 90,
      biome: 'minecraft:plains',
      climate: { minY: 0, palette: ['minecraft:plains'], samples: '', water: '' },
    };
    await putCachedMesh(
      { ...complete.parts, step },
      kind === 'full' ? { mode: kind, sections: [], column } : { mode: kind, mesh: null, column },
    );
    runtime.requestMesh(center, kind, step);
    await nextTurn();
    assert.equal(center.dirty, false);
    assert.equal(center.surfaceY, 90);
    assert.deepEqual(runtime.climateAt(0, 0), column.climate);
    assert.equal(center.displayedUnknownMask, 0);
    assert.equal(runtime.activity.meshRequests, 1, 'the repaired mesh was cached and required no Worker input');
    assert.equal(runtime.activity.meshApplications, 2);
    late.state = 'decoding';
    runtime.handleMessage({ type: 'chunkReady', key: late.key, contentDigest: 'late', surfaceY: 64 }, 0);
    assert.equal(center.dirtyToken, 1, 'restoring the same column must not dirty a complete mesh');
  }
});

test('transient IO backs off without discarding displayed terrain; a worker deadline initiates recovery', async () => {
  const { ResourceError } = await import('@violet-map/core/resources');
  const entry = { key: 'chunk', contentDigest: 'known', retryAttempts: 0, state: 'fetching', displayed: 'full' };
  let queued = 0;
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
    metrics: new LoadingMetrics(),
    activity: { retries: 0 },
    queueIo(kind: string) {
      assert.equal(kind, 'fetch');
      queued++;
    },
    meshJobs: new Map(),
    chunks: new Map(),
    disposed: false,
    recoverWorkers() {
      queued++;
    },
  });
  manager.retryIo(entry, new ResourceError('RESOURCE_BUSY', 'busy', true));
  assert.equal(entry.state, 'hashed');
  assert.equal(entry.displayed, 'full');
  assert.equal(entry.retryAttempts, 1);
  assert.equal(queued, 1);
  manager.meshJobs.set(1, { state: { phase: 'worker', workerIndex: 0 }, startedAt: performance.now() - 30001 });
  manager.checkWorkerHealth();
  assert.equal(queued, 2);
  manager.meshJobs.clear();
  manager.chunks.set('invalid-decode', { state: 'decoding' });
  manager.checkWorkerHealth();
  assert.equal(queued, 3, 'a missing decode timestamp cannot reset its deadline to now forever');
});

test('late coverage keeps a released neighbor readable for the next Full mesh after the old view expires', async (t) => {
  t.mock.method(globalThis, 'fetch', async (input) => {
    if (String(input).includes('/views/current'))
      return Response.json({
        schemaVersion: 1,
        viewId: 'a'.repeat(64),
        mode: 'server',
        sourceScope: 'delayed-coverage',
        generation: 0,
        renderRoot: 'b'.repeat(64),
      });
    return Response.json({
      regions: [],
      chunks: [
        { cx: 0, cz: -8 },
        { cx: 0, cz: -9 },
      ],
    });
  });
  const scheduler = new ChunkScheduler();
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    opts: { world: 'delayed-coverage', dimension: 'minecraft:overworld', dimensionDef: {} },
    scheduler,
    requests: new AbortController(),
    coverageSeq: 0,
    chunks: new Map(),
    budget: {},
    terrain: { remove() {} },
    reportStats() {},
    scheduleIoFlush() {},
  });
  const center = runtime.ensureEntry(0, -8);
  const neighbor = runtime.ensureEntry(0, -9);
  const missing = runtime.ensureEntry(0, 0);
  Object.assign(center, { state: 'stored', contentDigest: 'center', pendingFull: true });
  Object.assign(neighbor, { state: 'hashed', contentDigest: 'neighbor', displayed: 'lod', displayedLodStep: 2 });
  planFixtureDemands(scheduler, runtime.chunks, 1000);
  await runtime.loadChunkSourceCoverage();
  assert.equal(runtime.coverageError, null);
  assert.equal(missing.state, 'absent');
  assert.equal(scheduler.demandFor(missing.key), undefined);
  const now = 5000;
  planFixtureDemands(scheduler, new Map([[center.key, center]]), now, () => 1, undefined, runtime.chunks);
  assert.equal(runtime.ensureNeighborhoodWorkerData(center, now, 1), 'waiting-input');
  const batch = scheduler.nextWork({
    entries: runtime.chunks,
    now,
    activeHashBatches: 0,
    activeFetchBatches: 0,
    activeMeshTasks: 0,
    maxMeshTasks: 2,
  });
  assert.deepEqual(batch.fetchBatches, [[neighbor.key]]);
  assert.deepEqual(batch.meshTasks, [], 'reloading the body must not revive the old mesh request');
  neighbor.state = 'stored';
  scheduler.notify({ type: 'chunkStored', entry: neighbor, now: now + 20 });
  assert.equal(runtime.ensureNeighborhoodWorkerData(center, now + 20, 1), 'ready');
  scheduler.clear();
  assert.equal(scheduler.demandFor(neighbor.key), undefined);
});

test('known neighbors are restored before first display and cancelled read admission remains retryable', () => {
  const center = {
    key: chunkKey('world', 'minecraft:overworld', 0, 0),
    cx: 0,
    cz: 0,
    state: 'stored',
    workerReadyMask: 1,
    displayed: 'none',
    displayedLodStep: 0,
    dirty: false,
  };
  const neighbor = {
    ...center,
    key: chunkKey('world', 'minecraft:overworld', 1, 0),
    cx: 1,
    state: 'hashed',
    displayed: 'none',
    contentDigest: 'known',
    workerKeepUntil: 0,
  };
  const queued: string[] = [];
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
    budget: { workerNeighborHoldMs: 650 },
    metrics: new LoadingMetrics(),
    opts: { world: 'world', dimension: 'minecraft:overworld' },
    chunks: new Map([
      [center.key, center],
      [neighbor.key, neighbor],
    ]),
    scheduler: {
      notify(event: { type: string; key: string }) {
        if (event.type === 'fetchNeeded') queued.push(event.key);
      },
    },
    scheduleIoFlush() {},
  });
  assert.equal(manager.ensureNeighborhoodWorkerData(center, 100, 1), 'waiting-input');
  assert.equal(neighbor.workerKeepUntil, 750);
  assert.deepEqual(queued, [neighbor.key]);
  // Admission may disappear when the camera changes before a body request
  // starts. The next mesh attempt must be able to request its dependency again.
  queued.length = 0;
  assert.equal(manager.ensureNeighborhoodWorkerData(center, performance.now(), 1), 'waiting-input');
  assert.deepEqual(queued, [neighbor.key]);
  assert.equal(neighbor.state, 'hashed');
  // A Worker eviction between scheduling and cache lookup must not turn a
  // discretionary downgrade into a new network dependency.
  queued.length = 0;
  for (const displayed of ['full', 'lod']) {
    center.displayed = displayed;
    center.displayedLodStep = displayed === 'lod' ? 2 : 0;
    assert.equal(manager.ensureNeighborhoodWorkerData(center, performance.now(), 4), 'withdraw');
    assert.deepEqual(queued, []);
    center.dirty = true;
    assert.equal(manager.ensureNeighborhoodWorkerData(center, performance.now(), 4), 'waiting-input');
    assert.deepEqual(queued, [neighbor.key]);
    queued.length = 0;
    // A late missing-input reply must also retire the coarsening without
    // creating a new dependency. The existing display remains valid.
    center.dirty = false;
    manager.recoverMissingWorkerInput(center, 4);
    assert.equal(center.state, 'hashed');
    assert.equal(center.displayed, displayed);
    assert.equal(center.workerReadyMask, 0);
    assert.deepEqual(queued, []);
    center.state = 'stored';
    center.workerReadyMask = 1;
  }
});

test('a body arriving during a Worker restart stays queued for an actual decode', () => {
  const key = chunkKey('world', 'minecraft:overworld', 0, 0);
  const entry = { key, cx: 0, cz: 0, state: 'fetching', contentDigest: 'digest' };
  let queued = 0,
    restarts = 0;
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
    opts: { world: 'world', dimension: 'minecraft:overworld', dimensionDef: {} },
    chunks: new Map([[key, entry]]),
    workers: [],
    chunkBytesDecoded: 0,
    activity: { chunkDispatches: 0 },
    queueIo(kind: string, requestKey: string) {
      assert.equal(kind, 'fetch');
      assert.equal(requestKey, key);
      queued++;
    },
    recoverWorkers() {
      restarts++;
      entry.state = 'hashed';
    },
  });
  const payload = { cx: 0, cz: 0, contentDigest: 'digest', data: new Uint8Array([1]) };
  manager.handleFetchedChunk(payload);
  assert.equal(entry.state, 'hashed');
  assert.equal(manager.activity.chunkDispatches, 0);
  assert.equal(queued, 1);
  manager.workers = [
    {
      postMessage() {
        throw Error('worker terminated during transfer');
      },
    },
  ];
  entry.state = 'fetching';
  manager.handleFetchedChunk(payload);
  assert.equal(restarts, 1);
  assert.equal(entry.state, 'hashed');
  assert.equal(queued, 2);
});

test('new work preempts a later retry timer without retaining a duplicate wake', async (t) => {
  let flushes = 0;
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
    disposed: false,
    hashTimer: null,
    fetchTimer: null,
    ioWakeAt: { hash: Infinity, fetch: Infinity },
    flushIoQueue() {
      flushes++;
    },
  });
  t.after(() => {
    if (manager.hashTimer) clearTimeout(manager.hashTimer);
  });
  manager.scheduleIoFlush('hash', 5000);
  const old = manager.hashTimer;
  manager.scheduleIoFlush('hash', 0);
  assert.notEqual(manager.hashTimer, old);
  await new Promise<void>((done) => setTimeout(done, 30));
  assert.equal(flushes, 1);
  assert.equal(manager.hashTimer, null);
});

test('repair promotes work priority while preserving the current LOD target', () => {
  const entry = {
    key: 'chunk',
    cx: 0,
    cz: 0,
    state: 'stored' as const,
    displayed: 'full' as const,
    displayedVersion: -1,
    displayedLodStep: 0,
    pendingLodStep: 0,
    dirty: false,
    dirtyToken: 0,
    pendingFull: false,
    pendingLod: false,
  };
  const scheduler = new ChunkScheduler();
  planFixtureDemands(
    scheduler,
    new Map([[entry.key, entry]]),
    performance.now(),
    () => 4,
    () => ({ tier: 3, score: 100 }),
  );
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), { scheduler });
  manager.markDirty(entry);
  assert.equal(scheduler.demandFor(entry.key)!.targetStep, 4);
  assert.equal(entry.dirtyToken, 1);
  assert.ok(scheduler.demandFor(entry.key)!.boost!.tier <= 0);
  assert.equal('lastTargetStep' in entry, false, 'the executor never mirrors camera demand');
});

test('a recovered resolve or explicit absence clears obsolete retry state even without a body download', () => {
  const key = chunkKey('world', 'minecraft:overworld', 0, 0);
  const entry = {
    key,
    cx: 0,
    cz: 0,
    state: 'resolving',
    contentDigest: 'digest',
    retryAt: 5000,
    retryAttempts: 1,
    lastError: 'temporary outage',
  };
  const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
    opts: { world: 'world', dimension: 'minecraft:overworld', renderRoot: 'root' },
    chunks: new Map([[key, entry]]),
  });
  const resolution = { head: { renderRoot: 'root' }, cx: 0, cz: 0, contentDigest: 'digest' };
  manager.handleFetchedResolution(resolution);
  assert.equal(entry.state, 'hashed');
  assert.equal(entry.retryAttempts, 0, 'a later geometry cache hit must not remain falsely retrying');
  assert.equal(entry.lastError, undefined);
  entry.state = 'fetching';
  entry.retryAttempts = 2;
  manager.handleFetchedResolution(resolution);
  assert.equal(entry.retryAttempts, 2, 'metadata renewal alone cannot reset a body failure streak');
  manager.markUnavailable(entry, 'absent', false, false);
  assert.equal(entry.retryAttempts, 0);
  assert.equal(entry.retryAt, 0);
});

test('display residency is observed from geometry even during transport failure or input release', () => {
  const full = { key: 'full', state: 'stored', displayed: 'full', meshBytes: 1024 };
  const lod = { key: 'lod', state: 'hashed', displayed: 'lod', meshBytes: 128 };
  const empty = { key: 'empty', state: 'stored', displayed: 'full', meshBytes: 0 };
  const runtime = Object.assign(Object.create(ChunkRuntime.prototype), {
    chunks: new Map([full, lod, empty].map((entry) => [entry.key, entry])),
    workers: [],
    terrain: { hasVisibleMesh: (key: string) => key === full.key },
  });
  runtime.markUnavailable(full, 'error', false, false);
  assert.deepEqual(runtime.collectRenderStats(), {
    trackedChunks: 3,
    nbt: 1,
    fullReady: 1,
    fullRendered: 1,
    lodReady: 1,
    lodRendered: 0,
  });
});

test('resource refresh ignores replacement entries, newer IO and out-of-order refresh results', async (t) => {
  const originalFetch = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = originalFetch;
  });
  const head = resourceClient.current('world') ?? {
    schemaVersion: 1,
    viewId: 'a'.repeat(64),
    mode: 'server',
    sourceScope: 'fixture',
    generation: 0,
    renderRoot: 'b'.repeat(64),
  };
  const pending: ((digest?: string) => void)[] = [];
  globalThis.fetch = async (input, init) => {
    if (String(input).includes('/views/current')) return Response.json(head);
    assert.ok(String(input).endsWith('/resolve'));
    const request = JSON.parse(init!.body as string);
    return new Promise<Response>((resolve) =>
      pending.push((digest) =>
        resolve(
          Response.json({
            viewId: head.viewId,
            validUntil: Date.now() + 30000,
            resources: request.selectors.map((selector: unknown) =>
              digest
                ? {
                    selector,
                    contentDigest: digest,
                    terrainDigest: digest,
                    resource: {
                      schemaVersion: 1,
                      kind: 'chunk',
                      artifact: { digest, bytes: 1, mediaType: 'application/msgpack', format: 'chunk-msgpack-v1' },
                      url: 'https://resources.example/chunk',
                    },
                  }
                : { selector, missing: true },
            ),
          }),
        ),
      ),
    );
  };
  const fixture = () => {
    const entry = {
      key: chunkKey('refresh-races', 'minecraft:overworld', 0, 0),
      cx: 0,
      cz: 0,
      contentDigest: 'c'.repeat(64),
      resolution: {},
      ioRequest: Symbol('body'),
      state: 'fetching',
      retryAt: 10000,
      retryAttempts: 3,
      lastError: 'temporary outage',
    };
    const queued: string[] = [];
    const manager = Object.assign(Object.create(ChunkRuntime.prototype), {
      refreshSeq: 0,
      disposed: false,
      requests: new AbortController(),
      opts: { world: 'refresh-races', dimension: 'minecraft:overworld', renderRoot: head.renderRoot },
      chunks: new Map([[entry.key, entry]]),
      resetAfterSourceChange() {},
      markUnavailable() {
        throw new Error('obsolete absence must not remove current terrain');
      },
      queueIo(kind: string) {
        queued.push(kind);
      },
      async loadChunkSourceCoverage() {},
    });
    return { entry, manager, queued };
  };
  for (const change of ['replacement', 'request', 'resolution']) {
    pending.length = 0;
    const { entry, manager, queued } = fixture();
    const refreshing = manager.refreshResources();
    await nextTurn();
    assert.equal(pending.length, 1);
    const replacement = { ...entry, contentDigest: 'e'.repeat(64) };
    if (change === 'replacement') manager.chunks.set(entry.key, replacement);
    if (change === 'request') entry.ioRequest = Symbol('new request');
    if (change === 'resolution') entry.resolution = { renewed: true };
    pending[0]();
    await refreshing;
    assert.equal(manager.chunks.get(entry.key).state, 'fetching');
    assert.deepEqual(queued, []);
    assert.equal(replacement.contentDigest, 'e'.repeat(64));
  }
  pending.length = 0;
  const { entry, manager, queued } = fixture();
  const older = manager.refreshResources();
  const newer = manager.refreshResources();
  await nextTurn();
  assert.equal(pending.length, 2);
  pending[1]('f'.repeat(64));
  await newer;
  assert.equal(entry.contentDigest, 'f'.repeat(64));
  assert.equal(entry.ioRequest, undefined, 'the old body loses its lease when a newer revision wins');
  assert.equal(entry.state, 'hashed');
  assert.equal(entry.retryAttempts, 0);
  assert.deepEqual(queued, ['fetch']);
  pending[0]();
  await older;
  assert.equal(entry.contentDigest, 'f'.repeat(64));
  assert.deepEqual(queued, ['fetch']);

  for (const mode of ['disposed', 'superseded', 'current']) {
    const { manager } = fixture();
    const failure = new Error('refresh failed');
    let fail!: () => void;
    globalThis.fetch = async () =>
      new Promise<Response>((_, reject) => {
        fail = () => reject(failure);
      });
    const refresh = manager.refreshResources();
    await nextTurn();
    if (mode === 'disposed') {
      manager.disposed = true;
      manager.requests.abort();
    }
    if (mode === 'superseded') manager.refreshSeq++;
    fail();
    if (mode === 'current') await assert.rejects(refresh, /refresh failed/);
    else await refresh;
  }
});
