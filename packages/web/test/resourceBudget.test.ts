import assert from 'node:assert/strict';
import { test } from 'node:test';
import { resolveViewerResourceBudget, workerResidentColumnLimit } from '../src/scheduling/resourceBudget.js';
import { selectResidencyReleases, type WorkerResidencyEntry } from '../src/scheduling/chunkResidency.js';
import { selectChunkEvictions } from '../src/scheduling/chunkRetention.js';
import { resolveChunkScheduling } from '../src/scheduling/chunkPolicy.js';
import { displayedGeometryPrecision, validGeometryPrecision, precisionForStep } from '../src/scheduling/chunkPolicy.js';

const budget = resolveViewerResourceBudget({
  hardwareConcurrency: 16,
  deviceMemoryGiB: null,
  requestedMeshWorkers: null,
});

test('hardware budgets bound shared Worker copies without changing quality configuration', () => {
  assert.equal(budget.meshWorkers, 2);
  assert.equal(workerResidentColumnLimit(budget, 2), 384);
  assert.equal(
    resolveViewerResourceBudget({ hardwareConcurrency: 2, deviceMemoryGiB: 4, requestedMeshWorkers: 4 }).meshWorkers,
    1,
  );
  assert.equal(
    resolveViewerResourceBudget({ hardwareConcurrency: 16, deviceMemoryGiB: 4, requestedMeshWorkers: null })
      .topMapResidentTiles,
    48,
  );
  assert.throws(() => workerResidentColumnLimit(budget, 0), /live workers/);
});

test('mobile budgets use one Worker on small or unknown devices and leave desktop throughput intact', () => {
  const phone = (deviceMemoryGiB: number | null, hardwareConcurrency = 8, requestedMeshWorkers: number | null = null) =>
    resolveViewerResourceBudget({ mobile: true, hardwareConcurrency, deviceMemoryGiB, requestedMeshWorkers });
  for (const memory of [null, 2, 4]) {
    const small = phone(memory);
    assert.equal(small.meshWorkers, 1);
    assert.equal(small.workerBytes, 96 * 1024 ** 2);
    assert.equal(small.topMapResidentTiles, memory === null ? 96 : 48);
    assert.equal(small.meshFrameBytes, 1024 ** 2);
  }
  const large = phone(8);
  assert.equal(large.meshWorkers, 1);
  assert.equal(large.workerBytes, 160 * 1024 ** 2);
  assert.equal(large.topMapResidentTiles, 72);
  assert.equal(large.chunkDownloadConcurrency, 3);
  assert.equal(phone(8, 4).meshWorkers, 1);
  assert.equal(phone(8, 8, 2).meshWorkers, 2);
  assert.equal(budget.chunkDownloadConcurrency, 4);
  assert.equal(budget.meshFrameBytes, undefined);
  assert.equal(budget.workerNeighborHoldMs, undefined);
});

function resident(key: string): WorkerResidencyEntry {
  return {
    key,
    cx: 0,
    cz: 0,
    state: 'stored',
    displayed: 'full',
    displayedLodStep: 0,
    displayedVersion: 1,
    pendingFull: false,
    pendingLod: false,
    pendingLodStep: 0,
    dirty: false,
    workerPins: 0,
    workerKeepUntil: 0,
    contentDigest: 'digest',
    estimatedColumnBytes: 100,
    workerCopies: 2,
  };
}

test('residency pressure releases satisfied inputs while protecting in-flight dependencies and geometry', () => {
  const pinned = { ...resident('pinned'), workerPins: 1 };
  const plan = selectResidencyReleases({
    entries: [pinned, resident('complete')],
    keepKeys: new Set(['pinned', 'complete']),
    workers: 2,
    now: 100,
    budget: { ...budget, workerBytes: 200 },
    demandFor: () => undefined,
    isSatisfied: () => true,
  });
  assert.deepEqual(plan, { workerKeys: ['complete'], meshKeys: [] });
  assert.equal(pinned.displayed, 'full');
});

test('a Worker override shares the mobile copy budget across the entire pool', () => {
  const phone = resolveViewerResourceBudget({
    mobile: true,
    deviceMemoryGiB: 4,
    hardwareConcurrency: 8,
    requestedMeshWorkers: 4,
  });
  assert.equal(phone.meshWorkers, 4);
  const limit = phone.workerCopies / phone.meshWorkers;
  assert.equal(workerResidentColumnLimit(phone, phone.meshWorkers), limit);
  const entries = Array.from({ length: limit + 1 }, (_, i) => ({
    ...resident(String(i)),
    workerCopies: phone.meshWorkers,
  }));
  const plan = selectResidencyReleases({
    entries,
    keepKeys: new Set(entries.map((entry) => entry.key)),
    workers: phone.meshWorkers,
    now: 100,
    budget: phone,
    demandFor: () => undefined,
    isSatisfied: () => true,
  });
  assert.equal(plan.workerKeys.length, 1);
  assert.deepEqual(plan.meshKeys, []);
});

test('presentation quality and repair validity are explicit independent measurements', () => {
  const stale = { ...resident('stale'), dirty: true };
  assert.equal(displayedGeometryPrecision(stale), 1);
  assert.equal(validGeometryPrecision(stale), 0);
  assert.throws(() => precisionForStep(3), /invalid LOD/);
});

test('tracked-entry eviction protects actual dependency pins and pending tasks in the planner', () => {
  const pinned = { ...resident('pinned'), workerPins: 1 };
  const pending = { ...resident('pending'), pendingFull: true };
  const idle = resident('idle');
  const input = {
    entries: [pinned, pending, idle],
    keepKeys: new Set<string>(),
    protectedKeys: new Set<string>(),
    now: 10_000,
    reservedSlots: 0,
    config: resolveChunkScheduling(),
    center: { cx: 0, cz: 0 },
    demandFor: () => undefined,
  };
  assert.deepEqual(selectChunkEvictions(input), ['idle']);
  pinned.workerPins = 0;
  pending.pendingFull = false;
  assert.deepEqual(new Set(selectChunkEvictions(input)), new Set(['pinned', 'pending', 'idle']));
});
