import { captureView } from '../src/render/viewSnapshot.js';
import { UNCLIPPED_VIEW } from '../src/view/worldGeometry.js';
import assert from 'node:assert/strict';
import { setImmediate } from 'node:timers/promises';
import { test } from 'node:test';
import { OrthographicCamera } from '../src/render/camera.js';
import { RecordingDisplay, topTile } from './helpers/terrainDisplay.js';
import { TopMapScene } from '../src/render/topMapScene.js';
import { TopMapRuntime } from '../src/runtime/topMapRuntime.js';
import { TOP_MAP_MISSING_HEIGHT } from '@violet-map/core/formats/top-map';
import { ResourceError } from '@violet-map/core/resources';
import { resourceClient } from '../src/resources/client.js';
import { DownloadBudgetBusyError, ResourceDownloader } from '../src/resources/download.js';
import { testView } from './helpers/scheduling.js';

test('a rejected resident update falls back to chunks without stopping other tiles or retrying every draw', (t) => {
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  const manager = new TopMapRuntime(display, 96);
  t.after(() => manager.dispose());
  const state = manager as any;
  state.world = 'tile-update';
  state.topMapEnabled = state.manifestLoaded = true;
  for (const rx of [0, 1]) {
    const key = `${rx},0`;
    const tile = topTile(rx * 512, 0);
    state.regions.set(key, { key, rx, rz: 0, artifact: {} });
    state.tiles.set(key, tile);
    state.scheduler.loaded(key, 0);
    display.add(key, tile);
    display.update(key, 1, '', undefined);
  }
  t.mock.method(
    gpu,
    'upload',
    () => {
      throw new Error('rejected');
    },
    { times: 1 },
  );
  manager.update(testView, 1000, new Set());
  const snapshot = manager.diagnosticSnapshot();
  assert.equal(snapshot.residentTiles.length, 1);
  assert.equal(snapshot.residentTiles[0].visible, true);
  assert.equal(gpu.textures.size, 1);
  manager.update(testView, 1200, new Set());
  assert.equal(manager.loading, false);
});

test('only temporary local download pressure gets a short tile retry', async (t) => {
  const manager = new TopMapRuntime(new TopMapScene(new RecordingDisplay()), 96);
  t.after(() => manager.dispose());
  const state = manager as any;
  state.world = 'tile-retry';
  state.dimension = 'minecraft:overworld';
  state.topMapEnabled = state.manifestLoaded = true;
  state.regions.set('0,0', { key: '0,0', rx: 0, rz: 0, artifact: {} });
  let calls = 0;
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  t.mock.method(resourceClient, 'resolve', async () => {
    calls++;
    if (calls === 1) throw new DownloadBudgetBusyError();
    // Even when the server uses identical text and code it keeps its normal retry deadline.
    throw new ResourceError('RESOURCE_BUSY', 'resource download budget exhausted', true);
  });
  const update = async (time: number) => {
    now = time;
    manager.update(testView, now, new Set());
    await setImmediate();
    assert.equal(manager.loading, false);
    return calls;
  };
  assert.equal(await update(0), 1);
  assert.equal(await update(150), 1);
  assert.equal(await update(250), 2);
  assert.equal(await update(12150), 2);
  assert.equal(await update(12250), 3);
});

test('a download too large to fit cannot masquerade as temporary contention', async (t) => {
  const downloader = new ResourceDownloader(0, 1, 1);
  const tile = (hex: string, bytes: number) => ({
    schemaVersion: 1 as const,
    kind: 'top-map-tile' as const,
    url: 'https://tiles.example/tile',
    artifact: { digest: hex.repeat(64), bytes, mediaType: 'application/msgpack', format: 'topmap-msgpack-v6' },
  });
  await assert.rejects(
    downloader.download(tile('a', 2)),
    (error) =>
      error instanceof ResourceError && error.code === 'RESOURCE_BUSY' && !(error instanceof DownloadBudgetBusyError),
  );
  t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 500 }));
  const inFlight = downloader.download(tile('b', 1));
  await assert.rejects(downloader.download(tile('c', 1)), DownloadBudgetBusyError);
  await assert.rejects(inFlight, { code: 'RESOURCE_BACKEND_UNAVAILABLE' });
});

test('only wanted, verified per-block Top Map samples can cover orthographic LOD', (t) => {
  const manager = new TopMapRuntime(new TopMapScene(new RecordingDisplay()), 96);
  t.after(() => manager.dispose());
  const state = manager as any;
  const tile = topTile(-512, 0);
  tile.payload.colorStride = 1;
  state.tiles.set('-1,0', tile);
  state.manifestLoaded = true;
  assert.equal(manager.surfaceYAtChunk(-32, 0), 10);
  assert.equal(manager.surfaceYAtChunk(-32, 0, true), null, 'retained outside the current map');
  state.scheduler.plan({
    view: captureView(new OrthographicCamera(), true, UNCLIPPED_VIEW),
    now: 0,
    regions: new Map([['-1,0', { key: '-1,0', rx: -1, rz: 0 }]]),
    pending: new Set(),
    failed: new Map(),
    onlineChunks: new Set(),
  });
  assert.equal(manager.surfaceYAtChunk(-32, 0, true), 10);
  tile.payload.colorStride = 4;
  assert.equal(manager.surfaceYAtChunk(-32, 0, true), null);
  tile.payload.colorStride = 1;
  tile.heights.fill(TOP_MAP_MISSING_HEIGHT);
  assert.equal(manager.surfaceYAtChunk(-32, 0, true), null);
  tile.heights.fill(10);
  state.manifestLoaded = false;
  assert.equal(manager.surfaceYAtChunk(-32, 0, true), null);
});

test('surface hints use both sample grids and distinguish flat ground, roads and buildings', (t) => {
  const manager = new TopMapRuntime(new TopMapScene(new RecordingDisplay()), 96);
  t.after(() => manager.dispose());
  const state = manager as any;
  const tile = topTile(-512, -512);
  tile.payload.size = { blocks: 512, samples: 128, colorSamples: 512, lightSamples: 4 };
  tile.payload.sampleStride = 4;
  tile.heights = new Int16Array(128 * 128).fill(-12);
  tile.colors = new Uint8Array(512 * 512 * 4).fill(255);
  // A one-block road in the last chunk of a negative region, a transparent
  // gap in the next, and a high roof in the first sample of the third.
  for (let z = 496; z < 512; z++) {
    tile.colors.set([60, 60, 60, 255], (z * 512 + 501) * 4);
    tile.colors.set([0, 0, 0, 0], (z * 512 + 484) * 4);
  }
  tile.heights[124 * 128 + 116] = 8;
  tile.heights[124 * 128 + 117] = TOP_MAP_MISSING_HEIGHT;
  state.tiles.set('-1,-1', tile);
  assert.equal(manager.surfaceDetailAtChunk(-1, -1), null, 'unverified region');
  state.manifestLoaded = true;
  const flat = manager.surfaceDetailAtChunk(-32, -32)!;
  const road = manager.surfaceDetailAtChunk(-1, -1)!;
  const roof = manager.surfaceDetailAtChunk(-3, -1)!;
  assert.deepEqual(flat, { minY: -12, maxY: -12, complete: true, complexity: 0 });
  assert.equal(manager.surfaceDetailAtChunk(-2, -1)?.complexity, 0);
  assert.equal(road.minY, flat.minY);
  assert.equal(road.maxY, flat.maxY);
  assert.ok(road.complexity > flat.complexity && road.complexity < roof.complexity);
  assert.deepEqual(roof, { minY: -12, maxY: 8, complete: false, complexity: 1 });
  assert.equal(manager.surfaceDetailAtChunk(-1, -1), road, 'same verified tile reuses its hint');
  assert.equal(manager.surfaceDetailAtChunk(0, -1), null, 'outside this tile');
  assert.equal(manager.surfaceDetailAtChunk(-33, -1), null);
  const empty = { ...tile, heights: new Int16Array(tile.heights.length).fill(TOP_MAP_MISSING_HEIGHT) };
  state.tiles.set('-1,-1', empty);
  assert.equal(manager.surfaceDetailAtChunk(-1, -1), null, 'replacement with no valid height');
  state.tiles.set('-1,-1', { ...tile, heights: new Int16Array(tile.heights.length).fill(45) });
  assert.equal(manager.surfaceDetailAtChunk(-1, -1)?.minY, 45, 'miss does not survive a replacement');
});

test('a transient manifest failure is retried on a later update', async () => {
  const originalFetch = globalThis.fetch;
  let calls = 0;
  globalThis.fetch = async (input) => {
    if (String(input).includes('/views/current'))
      return Response.json({
        schemaVersion: 1,
        viewId: 'a'.repeat(64),
        mode: 'server',
        sourceScope: 'fixture',
        generation: 0,
        renderRoot: 'b'.repeat(64),
      });
    calls++;
    if (calls === 1) throw new Error('temporary outage');
    return Response.json({ hasTopMap: false, world: 'world', dimension: 'minecraft:overworld' });
  };
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  const manager = new TopMapRuntime(display, 96);
  try {
    manager.configure('world', 'minecraft:overworld', true);
    await setImmediate();
    assert.equal(manager.diagnosticSnapshot().manifestLoaded, false);
    const camera = new OrthographicCamera(-10, 10, 10, -10);
    camera.position.set(0, 100, 0);
    manager.update(captureView(camera, true, UNCLIPPED_VIEW), performance.now() + 6000, new Set());
    await setImmediate();
    assert.equal(calls, 2);
    assert.equal(manager.diagnosticSnapshot().manifestLoaded, true);
  } finally {
    manager.dispose();
    globalThis.fetch = originalFetch;
  }
});

test('digest and archive scope switches abort pending tiles and dispose prior GPU residents', async (t) => {
  const { resourceClient } = await import('../src/resources/client.js');
  const originalFetch = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = originalFetch;
  });
  let generation = 0;
  let digest = 'c'.repeat(64);
  let scope = 'archive-A';
  let releaseManifest: (() => void) | undefined;
  globalThis.fetch = async (input) => {
    const url = new URL(String(input), 'http://localhost');
    if (url.pathname.endsWith('/views/current'))
      return Response.json({
        schemaVersion: 1,
        viewId: String(generation + 1).repeat(64),
        mode: 'server',
        sourceScope: url.searchParams.get('world') === 'archive' ? scope : 'fixture',
        generation,
        renderRoot: 'b'.repeat(64),
      });
    if (generation === 1)
      await new Promise<void>((resolve) => {
        releaseManifest = resolve;
      });
    return Response.json({
      hasTopMap: true,
      world: 'archive',
      dimension: 'minecraft:overworld',
      topMap: {
        regions: [
          {
            x: 0,
            z: 0,
            hash: digest,
            artifact: { digest, bytes: 1, mediaType: 'application/msgpack', format: 'topmap-msgpack-v6' },
          },
        ],
      },
    });
  };
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  const manager = new TopMapRuntime(display, 96);
  t.after(() => manager.dispose());
  manager.configure('archive', 'minecraft:overworld', true);
  await setImmediate();
  const state = manager as any;
  const resident = () => {
    const data = topTile();
    display.add('0,0', data);
    display.update('0,0', 1, '*', undefined);
    state.scheduler.loaded('0,0', 0);
    state.tiles.set('0,0', data);
    const abort = new AbortController();
    state.tileRequests.set('0,0', abort);
    return abort;
  };
  const oldDownload = resident();
  assert.equal(manager.surfaceDetailAtChunk(0, 0)?.maxY, 10);
  digest = 'd'.repeat(64);
  generation++;
  await resourceClient.refresh();
  await setImmediate();
  assert.equal(manager.diagnosticSnapshot().manifestLoaded, false);
  assert.equal(manager.diagnosticSnapshot().residentTiles[0].visible, false);
  assert.equal(gpu.meshes.get(0)?.visible, false);
  assert.equal(manager.surfaceYAtChunk(0, 0), null);
  assert.equal(manager.surfaceDetailAtChunk(0, 0), null);
  assert.ok(releaseManifest);
  releaseManifest();
  await setImmediate();
  assert.equal(oldDownload.signal.aborted, true);
  assert.equal(state.tiles.has('0,0'), false);
  assert.equal(manager.surfaceDetailAtChunk(0, 0), null);
  assert.deepEqual(gpu.removed, [0]);
  assert.deepEqual(gpu.removedTextures, [0]);
  const priorArchive = resident();
  assert.equal(manager.surfaceDetailAtChunk(0, 0)?.maxY, 10);
  scope = 'archive-B';
  generation++;
  await resourceClient.refresh();
  await setImmediate();
  assert.equal(priorArchive.signal.aborted, true);
  assert.equal(manager.surfaceDetailAtChunk(0, 0), null);
  assert.equal(state.tiles.has('0,0'), false);
  assert.deepEqual(gpu.removed, [0, 1]);
  assert.deepEqual(gpu.removedTextures, [0, 1]);
});

test('an obsolete tile failure cannot poison the replacement request or release its slot', async (t) => {
  const originalFetch = globalThis.fetch;
  const { resourceClient } = await import('../src/resources/client.js');
  const generation = resourceClient.current('archive')?.generation ?? 0;
  let fail!: (error: Error) => void;
  globalThis.fetch = async (input) => {
    const url = String(input);
    if (url.includes('/views/current'))
      return Response.json({
        schemaVersion: 1,
        viewId: '7'.repeat(64),
        mode: 'server',
        sourceScope: 'old-tile-error',
        generation,
        renderRoot: 'b'.repeat(64),
      });
    if (url.endsWith('/resolve'))
      return new Promise<Response>((_, reject) => {
        fail = reject;
      });
    return Response.json({
      hasTopMap: true,
      world: 'old-tile-error',
      dimension: 'minecraft:overworld',
      topMap: {
        regions: [
          {
            x: 0,
            z: 0,
            hash: 'c'.repeat(64),
            artifact: {
              digest: 'c'.repeat(64),
              bytes: 1,
              mediaType: 'application/msgpack',
              format: 'topmap-msgpack-v6',
            },
          },
        ],
      },
    });
  };
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  const manager = new TopMapRuntime(display, 96);
  t.after(() => {
    manager.dispose();
    globalThis.fetch = originalFetch;
  });
  manager.configure('old-tile-error', 'minecraft:overworld', true);
  await setImmediate();
  assert.equal(manager.diagnosticSnapshot().manifestLoaded, true);
  const state = manager as any;
  let load!: Promise<void>;
  const loadTile = state.loadTile.bind(state);
  state.loadTile = (...args: unknown[]) => (load = loadTile(...args));
  const camera = new OrthographicCamera(-10, 10, 10, -10);
  camera.position.set(0, 100, 0);
  manager.update(captureView(camera, true, UNCLIPPED_VIEW), performance.now(), new Set());
  assert.deepEqual(manager.diagnosticSnapshot().wantedTiles, ['0,0']);
  await setImmediate();
  assert.ok(fail, 'the original resolve must be in flight');
  const previous = state.tileRequests.get('0,0');
  previous.abort();
  const replacement = new AbortController();
  state.tileRequests.set('0,0', replacement);
  const region = state.regions.get('0,0');
  state.regions.set('0,0', { ...region, artifact: { ...region.artifact, digest: 'd'.repeat(64) } });
  fail(new Error('late transport error from an obsolete request'));
  await load;
  assert.equal(state.failedTiles.has('0,0'), false);
  assert.equal(state.tileRequests.get('0,0'), replacement);
});
