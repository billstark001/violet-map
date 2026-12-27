import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { PerspectiveCamera } from '../src/render/camera.js';
import type { Display } from '../src/render/display.js';
import { OverlayScene, type OverlayFrame } from '../src/render/overlayScene.js';
import { OverlayRuntime, type OverlayTransport } from '../src/runtime/overlayRuntime.js';
import { createOverlayMediaLoader, type OverlayMediaLoader } from '../src/runtime/overlayMediaLoader.js';
import { decodeOverlayMedia, type OverlayMediaResource, type MediaDevice } from '../src/render/overlayMedia.js';

function overlayFixture(
  dependencies: Pick<OverlayTransport, 'head' | 'manifest'> & {
    media?: OverlayMediaLoader<OverlayMediaResource, MediaDevice>;
  },
) {
  let next = 0;
  const removed: number[] = [];
  const gpu = {
    overlay_limit: () => 4096,
    overlay_visible(_enabled: boolean) {},
    overlay_frame() {},
    overlay_curve(_order: number, _feature: string, points: Float32Array) {
      assert.ok(points.length >= 6);
      return ++next;
    },
    overlay_remove(id: number) {
      removed.push(id);
    },
    overlay_order() {},
  } as unknown as Display['gpu'];
  const display = new OverlayScene(
    { gpu },
    dependencies.media === undefined ? createOverlayMediaLoader(decodeOverlayMedia) : dependencies.media,
  );
  const manager = new OverlayRuntime(display, {
    head: dependencies.head,
    manifest: dependencies.manifest,
    assertCurrent() {},
  });
  return { manager, display, removed };
}

const manifest = (id: string) => ({
  schemaVersion: 2,
  mapId: id,
  mapRevision: 1,
  dimension: 'minecraft:overworld',
  sourceStatus: 'verified',
  layers: [
    {
      binding: { bindingId: 'b', dimension: 'minecraft:overworld', layerId: 'l', enabled: true, order: 0 },
      document: {
        schemaVersion: 1,
        layerId: 'l',
        revision: 1,
        name: 'fixture',
        features: [
          {
            featureId: 'curve',
            kind: 'curve',
            nodes: [
              { anchor: [0, 0, 0], in: [0, 0, 0], out: [0, 2, 0] },
              { anchor: [4, 0, 0], in: [0, 2, 0], out: [0, 0, 0] },
            ],
            closed: false,
            style: { color: '#ff0000', opacity: 1, width: 2, widthUnit: 'pixels' },
          },
        ],
      },
    },
  ],
  media: [],
});

function frame(): OverlayFrame {
  const camera = new PerspectiveCamera(60, 1, 0.1, 100);
  camera.position.set(2, 2, 10);
  camera.lookAt(2, 0, 0);

  return {
    camera,
    topView: false,
    width: 512,
    height: 512,
    now: 1,
    dayFactor: 1,
    sky: 'normal',
    ambient: 0.18,
    surfaceMaxY: 384,
  };
}

test('context changes abort requests and ignore stale manifests, including after disable/dispose', async () => {
  const pending = new Map<string, (response: Response) => void>();
  let requests = 0;
  const { manager, display, removed } = overlayFixture({
    head: async () => ({
      schemaVersion: 1,
      viewId: '1'.repeat(64),
      mode: 'server',
      sourceScope: 'fixture',
      generation: 1,
      renderRoot: '2'.repeat(64),
    }),
    manifest: async (path) => {
      requests++;
      return new Promise((resolve) => pending.set(path, resolve));
    },
  });
  manager.configure(null, 'overworld', true);
  assert.equal(requests, 0);
  manager.configure('old', 'overworld', true);
  manager.configure('new', 'overworld', true);
  await Promise.resolve();
  for (const [path, resolve] of pending) resolve(Response.json(manifest(path.includes('/old/') ? 'old' : 'new')));
  await setImmediate();
  assert.equal(manager.diagnosticSnapshot().mapId, 'new');
  assert.equal(manager.diagnosticSnapshot().features, 1);
  display.render(frame());
  assert.equal(manager.diagnosticSnapshot().active, 1);
  const line = display.objects()[0].id;
  manager.configure('new', 'overworld', false);
  assert.equal(display.objects().length, 0);
  assert.deepEqual(removed, [line]);
  assert.equal(manager.diagnosticSnapshot().resourceBytes, 0);
  manager.dispose();
  manager.configure('another', 'overworld', true);
  assert.equal(requests, 2);
});

test('ETag refresh retains pinned revision objects and transient errors remain local to overlays', async () => {
  let calls = 0;
  const { manager, display } = overlayFixture({
    head: async () => ({
      schemaVersion: 1,
      viewId: '1'.repeat(64),
      mode: 'server',
      sourceScope: 'fixture',
      generation: 1,
      renderRoot: '2'.repeat(64),
    }),
    manifest: async (_path, init) => {
      calls++;
      if (calls === 1) return Response.json(manifest('m'), { headers: { etag: '"v1"' } });
      assert.equal(new Headers(init?.headers).get('if-none-match'), '"v1"');
      if (calls === 2) return new Response(null, { status: 304 });
      throw new Error('offline');
    },
  });
  manager.configure('m', 'overworld', true);
  await setImmediate();
  display.render(frame());
  const object = display.objects()[0].id;
  await manager.refresh();
  assert.equal(display.objects()[0].id, object);
  await manager.refresh();
  assert.equal(manager.diagnosticSnapshot().features, 1);
  assert.match(manager.diagnosticSnapshot().errors[0].message, /offline/);
  manager.dispose();
  assert.equal(display.objects().length, 0);
});

test('a stalled manifest times out, releases loading state and can be retried', async (t) => {
  let timeout = new AbortController();
  t.mock.method(AbortSignal, 'timeout', (milliseconds: number) => {
    assert.equal(milliseconds, 30_000);
    return timeout.signal;
  });
  let calls = 0;
  const { manager } = overlayFixture({
    head: async () => ({
      schemaVersion: 1,
      viewId: '1'.repeat(64),
      mode: 'server',
      sourceScope: 'fixture',
      generation: 1,
      renderRoot: '2'.repeat(64),
    }),
    manifest: async (_path, init) => {
      if (++calls > 1) return Response.json(manifest('m'));
      return new Promise((_resolve, reject) => {
        init!.signal!.addEventListener('abort', () => reject(init!.signal!.reason), { once: true });
      });
    },
  });
  t.after(() => manager.dispose());
  manager.configure('m', 'overworld', true);
  assert.equal(manager.diagnosticSnapshot().loading, true);
  await Promise.resolve();
  timeout.abort(new DOMException('overlay manifest timed out', 'TimeoutError'));
  await setImmediate();
  assert.equal(manager.diagnosticSnapshot().loading, false);
  assert.match(manager.diagnosticSnapshot().errors[0].message, /timed out/);
  timeout = new AbortController();
  await manager.refresh();
  assert.equal(manager.diagnosticSnapshot().features, 1);
  assert.deepEqual(manager.diagnosticSnapshot().errors, []);
});

test('unknown and failed media leave unrelated curves active and identify the failing feature', async () => {
  const versionId = 'a'.repeat(64);
  const base = manifest('m');
  const mediaFeature = {
    featureId: 'unknown',
    kind: 'media',
    assetId: 'asset',
    versionId,
    placement: 'plane',
    position: [2, 0, 0],
    rotation: [0, 0, 0],
    scale: [1, 1, 1],
    size: [4, 2],
    anchor: [0.5, 0.5],
    views: ['player'],
  };
  const document = {
    ...base,
    layers: [
      {
        ...base.layers[0],
        document: { ...base.layers[0].document, features: [...base.layers[0].document.features, mediaFeature] },
      },
    ],
  };
  let known = false;
  const { manager, display } = overlayFixture({
    head: async () => ({
      schemaVersion: 1,
      viewId: '1'.repeat(64),
      mode: 'server',
      sourceScope: 'fixture',
      generation: 1,
      renderRoot: '2'.repeat(64),
    }),
    manifest: async () =>
      Response.json({
        ...document,
        media: known
          ? [
              {
                version: {
                  schemaVersion: 1,
                  assetId: 'asset',
                  versionId,
                  digest: versionId,
                  bytes: 10,
                  mediaType: 'image/png',
                  width: 4,
                  height: 2,
                  dependencies: [],
                  blob: `sha256/aa/${versionId}`,
                },
                resource: {
                  schemaVersion: 1,
                  kind: 'overlay-media',
                  artifact: { digest: versionId, bytes: 10, mediaType: 'image/png', format: 'png' },
                  url: `https://resources.example/${versionId}`,
                },
              },
            ]
          : [],
      }),
    media: async () => {
      throw new Error('HTTP 503');
    },
  });
  manager.configure('m', 'overworld', true);
  await setImmediate();
  display.render(frame());
  assert.equal(display.objects().length, 1);
  assert.match(manager.diagnosticSnapshot().errors[0].feature, /unknown/);
  assert.match(manager.diagnosticSnapshot().errors[0].message, /unknown media/);
  known = true;
  await manager.refresh();
  display.render(frame());
  await setImmediate();
  assert.equal(display.objects().length, 1);
  assert.match(manager.diagnosticSnapshot().errors[0].message, /HTTP 503/);
  manager.dispose();
});
