// pnpm exec tsx --conditions=development scripts/bench/chunk-flight.ts > flight.json
// Run on each revision. The scheduler, queues and acceptance checks are real.
// The clock, flat terrain, cache misses and service times are synthetic. This
// isolates scheduling from network jitter, neighbor repairs and GPU frame time.
import assert from 'node:assert/strict';
import { ChunkScheduler } from '../../packages/web/src/scheduling/chunkScheduler.js';
import { MESH_PREPARATIONS_PER_WORKER } from '../../packages/web/src/scheduling/chunkPolicy.js';
import { schedulerTuningForPreset } from '../../packages/web/src/scheduling/profiles.js';
import { resolveViewerResourceBudget } from '../../packages/web/src/scheduling/resourceBudget.js';
import type { ChunkSchedulerEntry, ReadyMeshTask } from '../../packages/web/src/scheduling/contracts.js';
import { CHUNK_SIZE_BLOCKS, UNCLIPPED_VIEW } from '../../packages/web/src/view/worldGeometry.js';

const tickMs = 80;
const keyFor = (x: number, z: number) => `${x},${z}`;

function simulate(mobile: boolean) {
  const radius = mobile ? 4 : 8;
  const aspect = mobile ? 390 / 844 : 1360 / 800;
  const scheduling = schedulerTuningForPreset(mobile ? 'low' : 'medium', radius, mobile ? 8 : 12);
  const budget = resolveViewerResourceBudget({
    mobile,
    hardwareConcurrency: 8,
    deviceMemoryGiB: mobile ? 4 : 8,
    requestedMeshWorkers: null,
  });
  const scheduler = new ChunkScheduler();
  const entries = new Map<string, ChunkSchedulerEntry>();
  const loads = Array<number>(budget.meshWorkers).fill(0);
  const waiting = new Map<number, ReadyMeshTask>();
  const events: { at: number; run: (stats: ReturnType<typeof counters>) => void }[] = [];
  const fetched = new Set<string>();
  const completedAt = new Map<string, number>();
  let now = 0,
    version = 0,
    hashing = 0,
    fetching = 0;
  let x = 8,
    z = 8;
  let lastDisk = new Set<string>();

  // Hash lookup takes one RTT. Fetch batches wait for the last wave of
  // concurrent range reads. Mesh workers execute at most one job apiece.
  function pump(stats: ReturnType<typeof counters>) {
    const active = loads.reduce((a, b) => a + b, 0);
    const work = scheduler.nextWork({
      entries,
      now,
      activeHashBatches: hashing,
      activeFetchBatches: fetching,
      activeMeshTasks: active + waiting.size,
      maxMeshTasks: budget.meshWorkers * MESH_PREPARATIONS_PER_WORKER,
    });
    for (const keys of work.hashBatches) {
      hashing++;
      const batch = keys.map((key) => entries.get(key)!);
      for (const e of batch) e.state = 'resolving';
      events.push({
        at: now + 80,
        run() {
          hashing--;
          for (const e of batch) {
            if (entries.get(e.key) !== e) continue;
            e.state = 'hashed';
            scheduler.notify({ type: 'fetchNeeded', key: e.key });
          }
        },
      });
    }
    for (const keys of work.fetchBatches) {
      fetching++;
      const batch = keys.map((key) => entries.get(key)!);
      for (const e of batch) {
        stats.reads++;
        if (fetched.has(e.key)) stats.repeatReads++;
        fetched.add(e.key);
        e.state = 'fetching';
      }
      const waves = Math.ceil(keys.length / budget.chunkDownloadConcurrency);
      events.push({
        at: now + 80 + 56 * waves,
        run() {
          fetching--;
          for (const e of batch) {
            if (entries.get(e.key) !== e) continue;
            e.state = 'stored';
            scheduler.notify({ type: 'chunkStored', entry: e, now });
          }
        },
      });
    }
    for (const { key, kind, step } of work.meshTasks) {
      const entry = entries.get(key)!;
      entry.pendingFull = kind === 'full';
      entry.pendingLod = kind === 'lod';
      entry.pendingLodStep = kind === 'lod' ? step : 0;
      waiting.set(++version, { entry, kind, step, version });
    }
    const plan = scheduler.dispatchWorkers({
      now,
      entries,
      workerLoads: loads,
      maxTasks: loads.length,
      ready: [...waiting.values()],
    });
    for (const id of plan.discard) {
      const { entry } = waiting.get(id)!;
      entry.pendingFull = entry.pendingLod = false;
      waiting.delete(id);
    }
    for (const { task, workerIndex } of plan.start) {
      waiting.delete(task.version);
      loads[workerIndex]++;
      events.push({
        at: now + (task.kind === 'full' ? 12 : 4),
        run(completion) {
          loads[workerIndex]--;
          const { entry, kind, step, version } = task;
          entry.pendingFull = entry.pendingLod = false;
          if (entries.get(entry.key) !== entry || !scheduler.shouldAcceptMeshResult({ ...task, now })) return;
          completion.meshes++;
          entry.displayed = kind;
          entry.displayedLodStep = kind === 'lod' ? step : 0;
          entry.displayedVersion = version;
          completedAt.set(entry.key, now);
          scheduler.notify({ type: 'meshDisplayed', ...task, now });
        },
      });
    }
    // Runtime pumps both I/O queues until their concurrency caps are hit.
    if (work.hashBatches.length || work.fetchBatches.length) pump(stats);
  }

  function counters() {
    return {
      reads: 0,
      repeatReads: 0,
      evicted: 0,
      evictedBeforeDisplay: 0,
      meshes: 0,
      peakTracked: 0,
      entrants: 0,
      readyOnEntry: 0,
      leadMs: 0,
      missingFull: 0,
      missingAnyMesh: 0,
      visibleSamples: 0,
      visibleMissingFull: 0,
    };
  }

  // Independently enumerate promised disk coordinates. The visibility sample
  // is the terrain point at the center of each column projected into the
  // camera frustum. An LOD cover still counts as missing full geometry.
  function segment(name: string, ticks: number, dx: number, dz: number, facing: number) {
    const stats = counters();
    const start = now;
    const fovYRadians = (75 * Math.PI) / 180;
    const pitch = Math.PI / 6;
    const cos = Math.cos(pitch),
      sin = Math.sin(pitch);
    let lastMissing = 0,
      lastGapMs = 0;
    for (let i = 0; i < ticks; i++) {
      const tick = start + (i + 1) * tickMs;
      while (events.length) {
        events.sort((a, b) => a.at - b.at);
        if (events[0].at > tick) break;
        const event = events.shift()!;
        now = event.at;
        event.run(stats);
        pump(stats);
      }
      now = tick;
      x += (dx * tickMs) / 1000;
      z += (dz * tickMs) / 1000;
      const frame = scheduler.tick({
        viewport: { mobile, pixelHeight: mobile ? 844 : 800, fogFar: (mobile ? 12 : 20) * CHUNK_SIZE_BLOCKS },
        view: {
          mode: 'perspective',
          clip: UNCLIPPED_VIEW,
          position: { x, y: 96, z },
          direction: { x: 0, y: -sin, z: facing * cos },
          projection: { kind: 'perspective', fovYRadians, aspect, near: 0.1, zoom: 1 },
        },
        now,
        keyFor,
        entries,
        options: { scheduling },
        cellInfoFor: () => ({ topMapSurfaceY: 64, hasChunkSource: true }),
      });
      for (const action of frame.actions) {
        if (action.type === 'dropChunk') {
          const e = entries.get(action.key)!;
          stats.evicted++;
          if ((e.state === 'fetching' || e.state === 'stored') && e.displayed === 'none') stats.evictedBeforeDisplay++;
          entries.delete(action.key);
          completedAt.delete(action.key);
          scheduler.notify({ type: 'chunkDropped', key: action.key });
        } else {
          const { key, cx, cz } = action;
          entries.set(key, {
            key,
            cx,
            cz,
            surfaceY: 64,
            state: 'checking',
            workerPins: 0,
            pendingFull: false,
            pendingLod: false,
            pendingLodStep: 0,
            displayed: 'none',
            displayedLodStep: 0,
            displayedVersion: -1,
            dirty: false,
          });
        }
      }
      stats.peakTracked = Math.max(stats.peakTracked, entries.size);
      const disk = new Set<string>();
      lastMissing = 0;
      for (let a = -radius; a <= radius; a++)
        for (let b = -radius; b <= radius; b++) {
          if (a * a + b * b > radius * radius) continue;
          const cx = Math.floor(x / CHUNK_SIZE_BLOCKS) + a,
            cz = Math.floor(z / CHUNK_SIZE_BLOCKS) + b;
          const key = keyFor(cx, cz);
          disk.add(key);
          assert.ok(frame.fullDetailKeys.has(key));
          assert.equal(scheduler.demandFor(key)?.targetStep, 1);
          const shown = entries.get(key)?.displayed ?? 'none';
          if (!lastDisk.has(key)) {
            stats.entrants++;
            if (shown === 'full') {
              stats.readyOnEntry++;
              stats.leadMs += now - completedAt.get(key)!;
            }
          }
          if (shown !== 'full') lastMissing++;
          if (shown === 'none') stats.missingAnyMesh++;
          const side = (cx + 0.5) * CHUNK_SIZE_BLOCKS - x;
          const along = ((cz + 0.5) * CHUNK_SIZE_BLOCKS - z) * facing;
          const depth = along * cos + 32 * sin;
          const halfHeight = depth * Math.tan(fovYRadians / 2);
          if (Math.abs(side) <= halfHeight * aspect && Math.abs(along * sin - 32 * cos) <= halfHeight) {
            stats.visibleSamples++;
            if (shown !== 'full') stats.visibleMissingFull++;
          }
        }
      lastDisk = disk;
      stats.missingFull += lastMissing;
      if (lastMissing) lastGapMs = now - start;
      pump(stats);
    }
    return { name, ticks, lastMissing, lastGapMs, retained: entries.size, ...stats };
  }

  const warm = segment('warm', 125, 0, 0, 1);
  assert.equal(warm.lastMissing, 0);
  const forward = segment('forward', 50, 0, 48, 1);
  const strafe = segment('strafe', 30, 48, 0, 1);
  const reverse = segment('reverse', 30, -48, 0, -1);
  x -= 4096;
  z -= 4096;
  const jump = segment('teleport', 125, 0, 0, -1);
  const rest = segment('rest', 50, 0, 0, -1);
  assert.equal(rest.missingFull, 0);
  assert.equal(rest.reads + rest.evicted + rest.meshes, 0, 'stationary view must settle');
  const movement = counters();
  for (const part of [forward, strafe, reverse]) {
    for (const field of Object.keys(movement) as Array<keyof typeof movement>)
      movement[field] =
        field === 'peakTracked' ? Math.max(movement[field], part[field]) : movement[field] + part[field];
  }
  return {
    mobile,
    radius,
    tickMs,
    workers: budget.meshWorkers,
    downloadConcurrency: budget.chunkDownloadConcurrency,
    trackedLimit: scheduling.maxTrackedChunks,
    diskSize: lastDisk.size,
    movement,
    segments: [warm, forward, strafe, reverse, jump, rest],
  };
}

console.log(JSON.stringify([simulate(true), simulate(false)], null, 2));
