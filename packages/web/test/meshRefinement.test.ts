import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ChunkScheduler } from '../src/scheduling/chunkScheduler.js';
import type { ChunkSchedulerEntry, ReadyMeshTask } from '../src/scheduling/contracts.js';
import { planFixtureDemands } from './helpers/scheduling.js';

function entry(key: string, displayedLodStep = 8): ChunkSchedulerEntry {
  return {
    key,
    cx: 0,
    cz: 0,
    state: 'stored',
    workerPins: 0,
    displayed: 'lod',
    displayedLodStep,
    displayedVersion: 1,
    pendingFull: false,
    pendingLod: false,
    pendingLodStep: 0,
    dirty: false,
  };
}

function work(...chunks: ChunkSchedulerEntry[]) {
  return {
    now: 100,
    activeMeshTasks: 0,
    maxMeshTasks: chunks.length,
    activeHashBatches: 0,
    activeFetchBatches: 0,
    entries: new Map(chunks.map((e) => [e.key, e])),
  };
}

const downgrade = () => ({ tier: 2, score: 0, refinement: true, exactLod: true });

test('only an explicit coarsening replaces an already sufficient finer LOD', () => {
  const scheduler = new ChunkScheduler();
  const tile = entry('surface', 2);
  const input = work(tile);
  planFixtureDemands(scheduler, input.entries, 100, () => 4);
  assert.ok(scheduler.entrySatisfied(tile));
  assert.deepEqual(scheduler.nextWork(input).meshTasks, []);

  planFixtureDemands(scheduler, input.entries, 100, () => 4, downgrade);
  assert.equal(scheduler.entrySatisfied(tile), false);
  assert.equal(scheduler.isRefinement(tile.key), true);
  assert.deepEqual(scheduler.nextWork({ ...input, refinementSlots: 0 }).meshTasks, []);
  assert.equal(scheduler.queueStats(input.entries, 100).meshQueued, 1);
  assert.equal(scheduler.nextWork({ ...input, refinementSlots: 1 }).meshTasks[0].step, 4);
  const task: ReadyMeshTask = { entry: tile, kind: 'lod', step: 4, version: 2 };
  const result = { ...task, now: 100 };
  assert.ok(scheduler.shouldAcceptMeshResult(result));
  assert.equal(scheduler.shouldAcceptMeshResult({ ...result, step: 2 }), false);
  assert.equal(scheduler.shouldAcceptMeshResult({ ...result, step: 8 }), false);
  assert.equal(scheduler.shouldAcceptMeshResult({ ...result, now: 4000 }), false);
  assert.equal(scheduler.shouldAcceptMeshResult({ ...result, version: 0 }), false);
  tile.displayedLodStep = 4;
  scheduler.notify({ type: 'meshDisplayed', ...result });
  assert.ok(scheduler.entrySatisfied(tile));
  assert.deepEqual(scheduler.nextWork(input).meshTasks, []);
});

test('withdrawing a downgrade rejects its late worker and cache replies and releases the old retry delay', () => {
  const scheduler = new ChunkScheduler();
  const tile = entry('surface', 2);
  const input = work(tile);
  planFixtureDemands(scheduler, input.entries, 100, () => 4, downgrade);
  assert.equal(scheduler.nextWork(input).meshTasks.length, 1);
  const task: ReadyMeshTask = { entry: tile, kind: 'lod', step: 4, version: 2 };
  planFixtureDemands(scheduler, input.entries, 110, () => 8);
  assert.equal(scheduler.shouldAcceptMeshResult({ ...task, now: 110 }), false);
  const plan = scheduler.dispatchWorkers({
    now: 110,
    entries: input.entries,
    workerLoads: [0],
    maxTasks: 1,
    ready: [task],
  });
  assert.deepEqual(plan, { discard: [2], start: [] });
  planFixtureDemands(scheduler, input.entries, 120, () => 1);
  assert.equal(scheduler.nextWork({ ...input, now: 120, refinementSlots: 0 }).meshTasks[0].kind, 'full');
});

test('refinements fill spare slots in priority order and do not displace ordinary geometry', () => {
  const scheduler = new ChunkScheduler();
  const surface = entry('ordinary');
  const input = work(entry('far'), entry('near'), surface);
  planFixtureDemands(
    scheduler,
    input.entries,
    100,
    () => 4,
    (e) => ({
      tier: e === surface ? 3 : 1,
      score: e.key === 'near' ? 1 : 2,
      refinement: e !== surface,
    }),
  );
  const tasks = scheduler.nextWork({ ...input, refinementSlots: 1 }).meshTasks;
  assert.deepEqual(
    tasks.map((t) => t.key),
    ['ordinary', 'near'],
  );
  assert.deepEqual(scheduler.nextWork({ ...input, refinementSlots: 0 }).meshTasks, []);
  assert.deepEqual(
    scheduler.nextWork(input).meshTasks.map((t) => t.key),
    ['far'],
  );
  const ready = tasks.map(({ key, kind, step }, i) => ({ entry: input.entries.get(key)!, kind, step, version: i + 2 }));
  const plan = scheduler.dispatchWorkers({ now: 100, entries: input.entries, workerLoads: [0], maxTasks: 1, ready });
  assert.equal(plan.start[0].task.entry, surface);
});

test('activated repairs and dependencies bypass a zero refinement budget', () => {
  const scheduler = new ChunkScheduler();
  const repair = entry('repair'),
    neighbor = entry('neighbor');
  const input = work(repair, neighbor, entry('other'));
  planFixtureDemands(
    scheduler,
    input.entries,
    100,
    () => 2,
    () => ({ tier: 4, score: 0, refinement: true }),
  );
  repair.dirty = true;
  scheduler.notify({ type: 'meshInvalidated', entry: repair, now: 100 });
  scheduler.notify({ type: 'dependencyNeeded', centerKey: repair.key, key: neighbor.key, now: 100 });
  assert.equal(scheduler.isRefinement(repair.key), false);
  assert.equal(scheduler.isRefinement(neighbor.key), false);
  assert.deepEqual(
    scheduler.nextWork({ ...input, refinementSlots: 0 }).meshTasks.map((t) => t.key),
    ['repair', 'neighbor'],
  );
  scheduler.notify({ type: 'chunkStored', entry: neighbor, now: 101 });
  assert.equal(scheduler.isRefinement(neighbor.key), true);
});

test('paused surface work does not shrink read batches for missing terrain', () => {
  const scheduler = new ChunkScheduler();
  const missing = Array.from({ length: 12 }, (_, n) => ({
    ...entry('missing' + n, 0),
    displayed: 'none' as const,
    state: 'checking' as const,
  }));
  const input = work(...missing, ...Array.from({ length: 16 }, (_, n) => entry('surface' + n)));
  planFixtureDemands(
    scheduler,
    input.entries,
    100,
    () => 4,
    (e) => ({ tier: 1, score: 0, refinement: e.displayed === 'lod' }),
  );
  const batch = scheduler.nextWork({ ...input, includeMesh: false, refinementSlots: 0 });
  assert.equal(batch.hashBatches[0].length, missing.length);
  assert.equal(scheduler.queueStats(input.entries, 100).meshQueued, 16);
});

test('an obsolete refinement stops immediately but its column remains available for neighboring jobs', () => {
  const scheduler = new ChunkScheduler();
  const center = entry('center'),
    neighbor = entry('neighbor', 2);
  neighbor.state = 'hashed';
  const input = work(center, neighbor);
  planFixtureDemands(scheduler, input.entries, 100, () => 4, downgrade);
  scheduler.notify({ type: 'fetchNeeded', key: neighbor.key });
  planFixtureDemands(scheduler, work(center).entries, 110, () => 8);
  const dropped = scheduler.nextWork({ ...input, now: 110 });
  assert.deepEqual(dropped.fetchBatches, []);
  assert.deepEqual(dropped.meshTasks, []);
  assert.equal(
    scheduler.shouldAcceptMeshResult({ entry: neighbor, kind: 'lod', step: 4, version: 2, now: 110 }),
    false,
  );

  scheduler.notify({ type: 'dependencyNeeded', centerKey: center.key, key: neighbor.key, now: 120 });
  scheduler.notify({ type: 'fetchNeeded', key: neighbor.key });
  const reloaded = scheduler.nextWork({ ...input, now: 120 });
  assert.deepEqual(reloaded.fetchBatches, [[neighbor.key]]);
  assert.deepEqual(reloaded.meshTasks, []);
  neighbor.state = 'stored';
  scheduler.notify({ type: 'chunkStored', entry: neighbor, now: 150 });
  assert.ok(scheduler.entrySatisfied(neighbor));
  assert.deepEqual(scheduler.nextWork({ ...input, now: 150 }).meshTasks, []);
});

test('withdrawing forecast work still permits a later full-disk mesh to reload that neighbor', () => {
  const scheduler = new ChunkScheduler();
  const center = entry('center'),
    neighbor = entry('neighbor');
  neighbor.cx = 1;
  neighbor.state = 'hashed';
  const input = work(center, neighbor);
  planFixtureDemands(
    scheduler,
    input.entries,
    100,
    () => 1,
    (e) => ({ tier: 0, score: 0, predicted: e === neighbor }),
  );
  planFixtureDemands(scheduler, work(center).entries, 110, () => 1, undefined, input.entries);
  assert.equal(
    scheduler.shouldAcceptMeshResult({ entry: neighbor, kind: 'full', step: 1, version: 2, now: 110 }),
    false,
  );
  scheduler.notify({ type: 'dependencyNeeded', centerKey: center.key, key: neighbor.key, now: 120 });
  scheduler.notify({ type: 'fetchNeeded', key: neighbor.key });
  const batch = scheduler.nextWork({ ...input, now: 120 });
  assert.deepEqual(batch.fetchBatches, [[neighbor.key]]);
  assert.ok(batch.meshTasks.every((t) => t.key !== neighbor.key));
});
