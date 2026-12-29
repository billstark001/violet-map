import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ChunkPrediction } from '../src/scheduling/chunkPrediction';
import { ChunkScheduler } from '../src/scheduling/chunkScheduler';
import { ChunkViewPlanner } from '../src/scheduling/chunkView';
import type { ChunkDemand, ChunkSchedulerEntry } from '../src/scheduling/contracts';
import { schedulerTuningForPreset } from '../src/scheduling/profiles';
import { testView } from './helpers/scheduling';

const keyFor = (x: number, z: number) => `${x},${z}`;

const camera = (x: number, z = 8) => ({ ...testView, position: { x, y: 78, z } });

function full(cx: number, cz: number): ChunkSchedulerEntry {
  return {
    key: keyFor(cx, cz),
    cx,
    cz,
    displayed: 'full',
    displayedVersion: 1,
    displayedLodStep: 0,
    state: 'stored',
    dirty: false,
    workerPins: 0,
    pendingFull: false,
    pendingLod: false,
    pendingLodStep: 0,
  };
}

test('prediction follows lateral motion through negative coordinates, reverses immediately and resets on discontinuities', () => {
  const prediction = new ChunkPrediction();
  assert.deepEqual(prediction.advance(camera(4), 0), []);
  assert.deepEqual(prediction.advance(camera(0), 80), [
    { cx: -1, cz: 0 },
    { cx: -2, cz: 0 },
  ]);
  assert.deepEqual(prediction.advance(camera(4), 160), [{ cx: 1, cz: 0 }]);
  assert.deepEqual(prediction.advance(camera(4), 240), []);
  assert.deepEqual(prediction.advance(camera(10004), 320), []);
  assert.deepEqual(prediction.advance(camera(10008), 1300), []);
  assert.deepEqual(prediction.advance({ ...camera(10012), mode: 'top' }, 1380), []);
  assert.deepEqual(prediction.advance(camera(10016), 1460), []);
  prediction.clear();
  assert.deepEqual(prediction.advance(camera(10020), 1540), []);
});

test('first display latency adjusts the projection without following replacement meshes or unlimited cold starts', () => {
  function predictedCenters(delay: number) {
    const prediction = new ChunkPrediction();
    for (let i = 0; i < 48; i++) {
      const entry: ChunkSchedulerEntry = { ...full(0, 0), displayed: 'none' };
      prediction.dispatched(entry, 0);
      prediction.displayed({ ...entry }, 1);
      prediction.displayed(entry, i % 4 === 0 ? delay : 20);
      prediction.displayed(entry, 4000);
    }
    prediction.advance(camera(4), 0);
    return prediction.advance(camera(8), 80);
  }
  assert.equal(predictedCenters(80).length, 1);
  assert.equal(predictedCenters(500).length, 2);
  assert.equal(predictedCenters(4500).length, 3);
});

for (const [preset, radius, lod] of [
  ['low', 4, 8],
  ['medium', 8, 12],
] as const) {
  test(`${preset} protects current detail, respects capacity and briefly retains paid-for meshes on the return path`, () => {
    const planner = new ChunkViewPlanner();
    const tuning = schedulerTuningForPreset(preset, radius, lod);
    const behind = full(-radius, 0);
    const entries = new Map([[behind.key, behind]]);
    const demands = new Map<string, ChunkDemand>();
    const plan = (x: number, now: number) => {
      const result = planner.plan({
        view: camera(x),
        now,
        keyFor,
        entries,
        options: { scheduling: tuning },
        demands,
        cellInfoFor: (cx, cz) => ({ hasChunkSource: !(cx === radius + 2 && cz === 0), topMapSurfaceY: 64 }),
      });
      for (const d of result.demands)
        demands.set(d.key, { ...d, wantedAt: now, priority: d, boost: null, meshRetryAt: 0 });
      return result;
    };
    plan(14, 0);
    const moving = plan(18, 80);
    const predicted = moving.demands.filter((d) => d.predicted);
    assert.ok(predicted.length > 0 && predicted.length <= Math.floor(tuning.maxTrackedChunks! / 12));
    assert.ok(predicted.every((d) => d.cx > 1 && !moving.fullDetailKeys.has(d.key) && d.targetStep === 1));
    assert.ok(moving.demands.length <= tuning.maxTrackedChunks!);
    assert.ok(!moving.demands.some((d) => d.key === keyFor(radius + 2, 0)));
    for (const key of moving.fullDetailKeys) assert.equal(moving.demands.find((d) => d.key === key)?.targetStep, 1);
    assert.equal(moving.demands.find((d) => d.key === behind.key)?.targetStep, 1);
    const rest = plan(18, 800);
    assert.ok(!rest.demands.some((d) => d.predicted));
    assert.notEqual(rest.demands.find((d) => d.key === behind.key)?.targetStep, 1);
  });
}

test('a jump discards stale IO and mesh results even before the ordinary grace period ends', () => {
  const scheduler = new ChunkScheduler();
  const entries = new Map<string, ChunkSchedulerEntry>();
  const tick = (x: number, now: number) =>
    scheduler.tick({
      view: camera(x),
      now,
      entries,
      keyFor,
      options: { scheduling: schedulerTuningForPreset('low', 4, 8) },
    });
  tick(4, 0);
  const result = tick(8, 80);
  const lead = result.actions.find((a) => a.type === 'wantChunk' && scheduler.demandFor(a.key)?.predicted);
  assert.ok(lead?.type === 'wantChunk');
  const entry: ChunkSchedulerEntry = { ...full(lead.cx, lead.cz), displayed: 'none', state: 'checking' };
  entries.set(lead.key, entry);
  const mesh = { entry, now: 160, kind: 'full' as const, step: 1 as const, version: 2 };
  assert.equal(scheduler.shouldAcceptMeshResult(mesh), true);
  tick(-4096, 160);
  assert.equal(scheduler.shouldAcceptMeshResult(mesh), false);
  assert.ok(!scheduler.diagnosticSnapshot(160, entries).queues.hash.includes(lead.key));
});
