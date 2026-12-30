import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ChunkViewPlanner } from '../src/scheduling/chunkView.js';
import { ViewportDetail } from '../src/scheduling/viewportDetail.js';
import { schedulerTuningForPreset } from '../src/scheduling/profiles.js';
import type { ChunkCandidate, ChunkSchedulerEntry, SchedulerViewInput } from '../src/scheduling/contracts.js';
import { testView } from './helpers/scheduling.js';

function flight(mobile: boolean): SchedulerViewInput {
  return {
    now: 1000,
    keyFor: (i, j) => i + ',' + j,
    options: { scheduling: mobile ? schedulerTuningForPreset('low', 4, 8) : schedulerTuningForPreset('medium', 8, 12) },
    view: {
      ...testView,
      position: { x: 8, y: 227, z: 8 },
      direction: { x: 0, y: -0.84, z: -0.543 },
      projection: {
        kind: 'perspective',
        fovYRadians: (75 * Math.PI) / 180,
        near: 0.1,
        aspect: mobile ? 390 / 764 : 1.7,
        zoom: 1,
      },
    },
    viewport: { pixelHeight: mobile ? 764 : 800, fogFar: mobile ? 192 : 320, mobile },
    entries: new Map(),
    demands: new Map(),
    cellInfoFor: () => ({ topMapSurfaceY: 64, hasChunkSource: true }),
    surfaceDetailAt: () => ({ minY: 64, maxY: 70, complexity: 0.5 }),
  };
}

for (const mobile of [true, false]) {
  const device = mobile ? 'mobile' : 'desktop';
  test(device + ' reserves the entire near disk and refines visible off-axis surfaces after settling', () => {
    const input = flight(mobile);
    const planner = new ChunkViewPlanner();
    const initial = planner.plan(input);
    const intermediate = planner.plan({ ...input, now: 1350 });
    const settled = planner.plan({ ...input, now: 2000 });
    const count = (frame: typeof initial, step: number) => frame.demands.filter((d) => d.targetStep <= step).length;
    assert.ok(count(intermediate, 2) > count(initial, 2));
    assert.ok(count(settled, 1) > count(intermediate, 1));
    assert.ok(count(settled, 1) - count(initial, 1) <= (mobile ? 32 : 28));
    assert.equal(settled.fullDetailKeys.size, mobile ? 49 : 197);
    assert.equal(settled.demands.length, mobile ? 256 : 384);
    for (const key of settled.fullDetailKeys) {
      assert.equal(settled.demands.find((d) => d.key === key)?.targetStep, 1);
    }
    const edge = mobile ? '3,-8' : '7,-8';
    assert.ok(settled.demands.some((d) => d.key === edge && d.targetStep <= 2));
    const turned = planner.plan({
      ...input,
      now: 2100,
      view: { ...input.view, direction: { x: 0, y: -0.84, z: 0.543 } },
    });
    assert.ok(count(turned, 1) < count(settled, 1));
    assert.ok(!turned.demands.some((d) => d.key === edge && d.targetStep <= 2));
  });

  test(device + ' near, top and full-only modes preserve the original plan without surface scans', () => {
    const input = flight(mobile);
    input.surfaceDetailAt = () => assert.fail('unneeded terrain sample');
    const near = { ...input.view, position: { x: 49, y: 104, z: 59 } };
    for (const frame of [
      { ...input, view: near },
      { ...input, view: { ...input.view, mode: 'top' as const } },
      { ...input, options: { ...input.options, disableLod: true } },
      { ...input, cellInfoFor: () => ({ topMapSurfaceY: 205, hasChunkSource: true }) },
    ]) {
      const original = new ChunkViewPlanner().plan({ ...frame, viewport: undefined });
      assert.deepEqual(new ChunkViewPlanner().plan(frame), original);
    }
  });
}

test('complex surfaces receive more detail than equidistant flat terrain, absent sources are ignored', () => {
  const input = flight(true);
  input.cellInfoFor = (i) => ({ hasChunkSource: i !== 0, topMapSurfaceY: 64 });
  input.surfaceDetailAt = (i) => ({ minY: 64, maxY: 64, complexity: i > 0 ? 1 : 0 });
  const planner = new ViewportDetail();
  const project = planner.begin(input, 0, 0, new Set(), false)!;
  for (const i of [-2, 0, 2]) project(i, -9, String(i));
  const flat = planner.visible.get('-2')!,
    relief = planner.visible.get('2')!;
  assert.ok(relief.score > flat.score && relief.error > flat.error);
  assert.ok(!planner.visible.has('0'));
});

test('paid detail survives a brief turn, then downgrades only while data is resident', () => {
  const planner = new ViewportDetail();
  const input = flight(true);
  const key = '3,-8';
  const entry: ChunkSchedulerEntry = {
    key,
    cx: 3,
    cz: -8,
    state: 'stored',
    displayed: 'lod',
    displayedLodStep: 8,
    dirty: false,
    workerPins: 0,
    pendingFull: false,
    pendingLod: false,
    pendingLodStep: 0,
    displayedVersion: 1,
  };
  input.entries = new Map([[key, entry]]);
  const plan = (now: number, away: boolean) => {
    input.now = now;
    const project = planner.begin(input, 0, 0, new Set(), false)!;
    if (!away) project(3, -8, key);
    planner.allocate(input, new Set([key]), new Set());
    const candidate: ChunkCandidate = {
      key,
      cx: 3,
      cz: -8,
      updatedAt: now,
      targetStep: 8,
      importance: 0,
      tier: 2,
      score: 0,
      gap: 0,
      satisfaction: 0,
    };
    planner.apply(input, candidate, entry);
    return candidate;
  };
  assert.equal(plan(1000, false).targetStep, 2);
  entry.displayedLodStep = 2;
  assert.equal(plan(1900, true).targetStep, 2);
  const released = plan(2400, true);
  assert.equal(released.targetStep, 8);
  assert.ok(released.refinement && released.exactLod);
  assert.equal(plan(2500, false).targetStep, 1);
  // Turn before that full mesh arrives. The actual paid-for surface is LOD2.
  entry.pendingFull = true;
  assert.equal(plan(2600, true).targetStep, 2);
  entry.pendingFull = false;
  assert.ok(plan(3800, true).exactLod);
  assert.equal(plan(3900, false).targetStep, 1);
  entry.displayed = 'full';
  entry.state = 'hashed';
  assert.equal(plan(5300, true).targetStep, 1);
  entry.state = 'stored';
  const neighbor: ChunkSchedulerEntry = { ...entry, key: '4,-8', cx: 4, state: 'hashed' };
  input.entries = new Map([
    [key, entry],
    [neighbor.key, neighbor],
  ]);
  assert.equal(plan(5400, true).targetStep, 1);
  neighbor.state = 'stored';
  assert.equal(plan(5500, true).targetStep, 8);
});
