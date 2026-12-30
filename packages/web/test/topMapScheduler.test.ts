import assert from 'node:assert/strict';
import { test } from 'node:test';
import { TopMapScheduler } from '../src/scheduling/topMapScheduler.js';
import { testView } from './helpers/scheduling.js';
import type { ViewState } from '../src/view/state.js';
import type { RegionCoordinate } from '../src/view/topMapCoverage.js';

const topView: ViewState = {
  ...testView,
  mode: 'top',
  position: { x: 256, y: 100, z: 256 },
  projection: { kind: 'orthographic', left: -256, right: 256, top: 256, bottom: -256, near: 0.1, zoom: 1 },
};
const regions = new Map<string, RegionCoordinate>([
  ['0,0', { key: '0,0', rx: 0, rz: 0 }],
  ['1,0', { key: '1,0', rx: 1, rz: 0 }],
  ['10,0', { key: '10,0', rx: 10, rz: 0 }],
]);

test('Top Map async completion reads the latest authoritative demand and retention is planned separately', () => {
  const scheduler = new TopMapScheduler(1);
  const input = {
    view: topView,
    now: 0,
    regions,
    pending: new Set<string>(),
    failed: new Map<string, number>(),
    onlineChunks: new Set<string>(),
  };
  assert.deepEqual(
    scheduler.plan(input)!.load.map((tile) => [tile.key, tile.step]),
    [['0,0', 8]],
  );
  assert.equal(scheduler.plan({ ...input, now: 50 }), null);
  scheduler.plan({ ...input, now: 100, view: { ...topView, projection: { ...topView.projection, zoom: 3 } } });
  assert.equal(scheduler.demandFor('0,0')!.step, 2);
  scheduler.loaded('0,0', 100);
  const moved = scheduler.plan({
    ...input,
    now: 200,
    pending: new Set(['0,0']),
    view: { ...topView, position: { x: 5376, y: 100, z: 256 } },
  })!;
  assert.deepEqual(moved.cancel, ['0,0']);
  assert.deepEqual(
    moved.load.map((tile) => tile.key),
    ['10,0'],
  );
  scheduler.loaded('10,0', 200);
  assert.deepEqual(
    scheduler.plan({
      ...input,
      now: 300,
      view: { ...topView, position: { x: 5376, y: 100, z: 256 } },
    })!.evict,
    ['0,0'],
  );
  scheduler.clear();
  assert.equal(scheduler.demandFor('10,0'), undefined);
  assert.throws(() => scheduler.residentSince('10,0'), /not registered/);
});

test('full online coverage avoids downloads and failure deadlines do not change demanded quality', () => {
  const scheduler = new TopMapScheduler(1);
  const input = {
    view: topView,
    now: 0,
    regions,
    pending: new Set<string>(),
    failed: new Map([['0,0', 0]]),
    onlineChunks: new Set<string>(),
  };
  assert.deepEqual(scheduler.plan(input)!.load, []);
  assert.equal(scheduler.demandFor('0,0')!.step, 8);
  assert.equal(scheduler.plan({ ...input, now: 12000 })!.load.length, 1);
  const online = new Set<string>();
  for (let x = 0; x < 32; x++) for (let z = 0; z < 32; z++) online.add(x + ',' + z);
  const covered = scheduler.plan({ ...input, now: 12100, onlineChunks: online })!;
  assert.equal(covered.wanted.has('0,0'), false);
  assert.deepEqual(
    covered.load.map((tile) => tile.key),
    ['1,0'],
    'the covered region must not consume a slot',
  );
});

test('local download contention backs off once per burst and probes the current viewport', () => {
  const scheduler = new TopMapScheduler(3);
  const input = {
    view: testView,
    regions,
    pending: new Set<string>(),
    failed: new Map<string, number>(),
    onlineChunks: new Set<string>(),
  };
  const load = (now: number) => scheduler.plan({ ...input, now })!.load.map((tile) => tile.key);
  assert.equal(load(0).length, 3);
  scheduler.downloadBusy(10);
  scheduler.downloadBusy(12);
  scheduler.downloadBusy(14);
  assert.deepEqual(load(150), []);
  input.view = { ...testView, position: { x: 5376, y: 100, z: 256 } };
  assert.deepEqual(load(260), ['10,0']);
  scheduler.downloadBusy(300);
  assert.deepEqual(load(650), []);
  assert.deepEqual(load(800), ['10,0']);
  scheduler.downloadBusy(810);
  assert.deepEqual(load(1660), []);
  assert.deepEqual(load(1810), ['10,0']);
  scheduler.downloadBusy(1820);
  assert.deepEqual(load(2820), ['10,0'], 'admission delay is capped');
  scheduler.loaded('10,0', 2825);
  assert.equal(load(2920).length, 2, 'success restores normal concurrency');
  scheduler.downloadBusy(2930);
  scheduler.clear();
  assert.equal(load(2940).length, 3, 'a replacement map starts with a clean budget');
});

test('a tall phone viewport admits both visible ends before the nearer offscreen margin', () => {
  const scheduler = new TopMapScheduler(5);
  const grid = new Map<string, RegionCoordinate>();
  for (let rz = -3; rz <= 3; rz++)
    for (let rx = -1; rx <= 1; rx++) {
      const key = rx + ',' + rz;
      grid.set(key, { key, rx, rz });
    }
  const plan = scheduler.plan({
    view: {
      ...topView,
      projection: { kind: 'orthographic', left: -240, right: 240, top: 1200, bottom: -1200, near: 0.1, zoom: 1 },
    },
    now: 0,
    regions: grid,
    pending: new Set(),
    failed: new Map(),
    onlineChunks: new Set(),
  })!;
  assert.deepEqual([...plan.wanted.keys()], ['0,0', '0,-1', '0,1', '0,-2', '0,2']);
});

test('height slices immediately cancel surface tiles even between scheduled updates', () => {
  const scheduler = new TopMapScheduler(1);
  const input = {
    view: topView,
    now: 0,
    regions,
    pending: new Set<string>(),
    failed: new Map<string, number>(),
    onlineChunks: new Set<string>(),
  };
  assert.equal(scheduler.plan(input)!.load.length, 1);
  const plan = scheduler.plan({
    ...input,
    view: { ...topView, clip: { minY: 16, maxY: 64 } },
    now: 16,
    pending: new Set(['0,0']),
  })!;
  assert.equal(plan.wanted.size, 0);
  assert.deepEqual(plan.load, []);
  assert.deepEqual(plan.cancel, ['0,0']);
  assert.equal(scheduler.plan({ ...input, now: 32 })!.load.length, 1);
});

test('an orthographic tile can fill a hidden LOD column in the same frame', () => {
  const scheduler = new TopMapScheduler(1);
  const input = {
    view: topView,
    now: 0,
    regions,
    pending: new Set<string>(),
    failed: new Map<string, number>(),
    onlineChunks: new Set(['0,0']),
  };
  assert.equal(scheduler.plan(input)!.wanted.get('0,0')?.mask?.[0], 1);
  scheduler.loaded('0,0', 1);
  assert.equal(scheduler.plan({ ...input, now: 16, onlineChunks: new Set() })!.wanted.get('0,0')?.mask, undefined);
});

test('bounded flight keeps fog-edge tiles and a small return cache without a full padding ring', () => {
  const scheduler = new TopMapScheduler(96);
  const grid = new Map<string, RegionCoordinate>();
  for (let rz = -4; rz < 4; rz++)
    for (let rx = -4; rx < 4; rx++) {
      const key = rx + ',' + rz;
      grid.set(key, { key, rx, rz });
    }
  const position = { x: 49, y: 104, z: 59 };
  const input = {
    view: { ...testView, position },
    now: 0,
    regions: grid,
    pending: new Set<string>(),
    failed: new Map<string, number>(),
    onlineChunks: new Set<string>(),
  };
  assert.equal(scheduler.plan(input)!.wanted.size, 64, 'uncapped legacy callers retain the full view');
  for (const key of grid.keys()) scheduler.loaded(key, 1);
  const phone = { ...input, perspectiveRadiusBlocks: 192 };
  const plan = scheduler.plan({ ...phone, now: 16 })!;
  assert.equal(plan.wanted.size, 4);
  for (const key of ['-1,-1', '-1,0', '0,-1', '0,0']) assert.equal(plan.wanted.get(key)?.step, 2);
  assert.equal(plan.wanted.has('1,0'), false);
  assert.equal(plan.wanted.has('2,0'), false);
  assert.equal(plan.evict.length, 54);
  assert.ok(plan.evict.every((key) => !plan.wanted.has(key)));
  const map = scheduler.plan({
    ...phone,
    now: 32,
    view: { ...topView, position, projection: { ...topView.projection, zoom: 0.1 } },
  })!;
  assert.equal(map.wanted.size, 64, 'a zoomed-out map uses the full viewport immediately');
});

test('flight clips the back of the frustum, separates manifest gaps and capacity, and unmasks on this draw', () => {
  const scheduler = new TopMapScheduler(2);
  const grid = new Map<string, RegionCoordinate>();
  for (let rz = -4; rz <= 4; rz++)
    for (let rx = -4; rx <= 4; rx++) {
      const key = rx + ',' + rz;
      if (key !== '0,2') grid.set(key, { key, rx, rz });
    }
  const input = {
    view: { ...testView, position: { x: 256, y: 110, z: 256 } },
    now: 0,
    regions: grid,
    pending: new Set<string>(),
    failed: new Map<string, number>(),
    onlineChunks: new Set(['0,0']),
    perspectiveRadiusBlocks: 1536,
  };
  const plan = scheduler.plan(input)!;
  assert.equal(plan.wanted.size, 2);
  assert.equal(plan.wanted.get('0,0')?.coverageKey, '0');
  const stats = scheduler.diagnostics();
  assert.equal(stats.missing, 1);
  assert.ok(stats.overBudget > 0);
  assert.equal(stats.waiting, 2);
  const replan = scheduler.plan({ ...input, now: 5, onlineChunks: new Set() })!;
  assert.equal(replan.wanted.get('0,0')?.mask, undefined);
  const roomy = new TopMapScheduler(96);
  const demands = roomy.plan(input)!.wanted;
  assert.ok(demands.has('0,3'));
  assert.ok(!demands.has('0,-3'));
  const turn = roomy.plan({ ...input, now: 200, view: { ...input.view, direction: { x: 0, y: 0, z: -1 } } })!;
  assert.ok(turn.wanted.has('0,-3'));
});
