import assert from 'node:assert/strict';
import { test } from 'node:test';
import { setImmediate } from 'node:timers/promises';
import { buildAtlas } from '../src/atlas.js';
import { loadBrowserImage } from '../src/browserImage.js';
import { ViewerController, type ViewerOptions } from '../src/render/viewerEngine.js';
import { resourceClient } from '../src/resources/client.js';
import { resourceDownloader } from '../src/resources/download.js';
import { TOP_MAP_MANIFEST_RETRY_MS } from '../src/scheduling/topMapPolicy.js';

function imageFixture(t: { after(callback: () => void): void }) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, 'Image');
  const instances: ImageDouble[] = [];
  class ImageDouble {
    onload: (() => void) | null = null;
    onerror: (() => void) | null = null;
    crossOrigin = '';
    src = '';
    constructor() {
      instances.push(this);
    }
    removeAttribute(name: string) {
      if (name === 'src') this.src = '';
    }
  }
  Object.defineProperty(globalThis, 'Image', { configurable: true, value: ImageDouble });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, 'Image', previous);
    else delete (globalThis as { Image?: unknown }).Image;
  });
  return instances;
}

test('image completion, failure and abort release handlers; pre-aborted loads create no image', async (t) => {
  const images = imageFixture(t);
  const ready = loadBrowserImage('https://assets.test/ok');
  assert.equal(images[0].crossOrigin, 'anonymous');
  images[0].onload!();
  assert.equal(await ready, images[0]);
  assert.equal(images[0].onload, null);
  const failed = loadBrowserImage('https://assets.test/fail');
  images[1].onerror!();
  await assert.rejects(failed, /failed:/);
  assert.equal(images[1].onerror, null);
  const controller = new AbortController();
  const pending = loadBrowserImage('https://assets.test/slow', controller.signal);
  controller.abort();
  await assert.rejects(pending, { name: 'AbortError' });
  assert.equal(images[2].src, '');
  assert.equal(images[2].onload, null);
  await assert.rejects(loadBrowserImage('https://assets.test/not-started', controller.signal), { name: 'AbortError' });
  await assert.rejects(buildAtlas([], controller.signal), { name: 'AbortError' });
  assert.equal(images.length, 3);
});

test('atlas image dimensions must match the cropped manifest before allocating a canvas', async (t) => {
  const images = imageFixture(t);
  const image = { artifact: { format: 'png', bytes: 1, mediaType: 'image/png', digest: 'a'.repeat(64) } };
  const manifest = { artifact: { format: 'atlas-manifest-v2', digest: 'b'.repeat(64) } };
  const doc = {
    schemaVersion: 2,
    image: image.artifact,
    width: 2048,
    height: 1904,
    index: {},
    avgColors: {},
    hasAlpha: {},
  };
  t.mock.method(resourceClient, 'resolve', async () => ({ resources: [{ manifest, image }] }));
  t.mock.method(resourceClient, 'assertCurrent', () => {});
  t.mock.method(resourceDownloader, 'download', async (ref) =>
    ref === manifest ? new TextEncoder().encode(JSON.stringify(doc)) : Uint8Array.of(0),
  );
  const loading = buildAtlas([]);
  await setImmediate();
  Object.assign(images[0], { naturalWidth: 2048, naturalHeight: 2048 });
  images[0].onload!();
  await assert.rejects(loading, { code: 'RESOURCE_INTEGRITY_FAILED' });
});

test('disposing a viewer during bootstrap aborts metadata and colormap IO without ready/error callbacks', async (t) => {
  const images = imageFixture(t);
  const signals: AbortSignal[] = [];
  t.mock.method(
    globalThis,
    'fetch',
    (_input: unknown, init?: RequestInit) =>
      new Promise<Response>((_resolve, reject) => {
        const signal = init?.signal;
        assert.ok(signal);
        signals.push(signal);
        if (signal.aborted) reject(signal.reason);
        else signal.addEventListener('abort', () => reject(signal.reason), { once: true });
      }),
  );
  let ready = 0,
    errors = 0;
  const viewer = new ViewerController(
    {} as HTMLElement,
    { world: 'bootstrap' } as ViewerOptions,
    () => {
      errors++;
    },
    () => {
      ready++;
    },
  );
  assert.equal(signals.length, 2, 'render and world resource heads coalesce during bootstrap');
  assert.equal(images.length, 0, 'images are created only after verified resource metadata');
  viewer.dispose();
  viewer.dispose();
  await setImmediate();
  assert.ok(signals.every((signal) => signal.aborted));
  assert.ok(images.every((image) => !image.src && !image.onload && !image.onerror));
  assert.equal(ready, 0);
  assert.equal(errors, 0);
});

test('switching worlds releases old terrain before waiting for metadata and ignores obsolete errors', async (t) => {
  let drops = 0;
  let fail!: (error: Error) => void;
  const errors: string[] = [];
  t.mock.method(resourceClient, 'current', () => undefined);
  t.mock.method(
    resourceClient,
    'head',
    () =>
      new Promise((_resolve, reject) => {
        fail = reject;
      }),
  );
  const controller = Object.assign(Object.create(ViewerController.prototype), {
    engine: {},
    props: { world: 'new', dimension: 'minecraft:overworld' },
    disposed: false,
    worldRequest: new AbortController(),
    chunks: {
      dispose() {
        drops++;
      },
    },
    latestStats: { trackedChunks: 100 },
    onError: (error: string) => errors.push(error),
  });
  controller.syncEngine({ world: 'old', dimension: 'minecraft:overworld' });
  assert.equal(drops, 1);
  assert.equal(controller.chunks, null);
  assert.equal(controller.latestStats.trackedChunks, 0);
  controller.props = { world: 'newer', dimension: 'minecraft:overworld' };
  fail(new Error('obsolete world metadata error'));
  await setImmediate();
  assert.deepEqual(errors, []);
});

test('a live publication can enable and disable Top Map on the selected world without replacing the viewer', async (t) => {
  const world = 'live-map';
  const dimension = 'minecraft:overworld';
  // Exercise the real metadata and head subscriptions without a GPU canvas.
  t.mock.method(ViewerController.prototype as any, 'initialize', async () => {});
  t.mock.timers.enable({ apis: ['setTimeout'] });
  let revision = 1;
  const requests: string[] = [];
  t.mock.method(globalThis, 'fetch', async (input) => {
    const url = new URL(String(input), 'https://example.test');
    if (url.pathname.endsWith('/views/current'))
      return Response.json({
        schemaVersion: 1,
        mode: 'public',
        viewId: String(revision),
        publicationId: String(revision).repeat(64),
        renderRoot: 'a'.repeat(64),
        generation: revision,
        sourceScope: 'same-world',
      });
    assert.equal(url.pathname, '/api/worlds/live-map/capabilities');
    requests.push(url.searchParams.get('viewId')!);
    if (requests.length === 1) return new Response(null, { status: 503 });
    const hasTopMap = revision === 2;
    return Response.json({ world, hasTopMap, dimensions: { [dimension]: { hasTopMap } } });
  });
  const viewer = new ViewerController({} as HTMLElement, { world, dimension } as ViewerOptions, assert.fail);
  t.after(() => viewer.dispose());
  const enabled = () => (viewer as any).capabilities.dimensions[dimension].hasTopMap;
  await setImmediate();
  assert.equal((viewer as any).capabilities, null);
  t.mock.timers.tick(TOP_MAP_MANIFEST_RETRY_MS);
  await setImmediate();
  assert.equal(enabled(), false);
  const selectedHead = resourceClient.current(world);
  await resourceClient.head();
  revision++;
  await resourceClient.refresh();
  await setImmediate();
  assert.equal(enabled(), true);
  assert.equal(resourceClient.current(world)?.sourceScope, selectedHead?.sourceScope);
  revision++;
  await resourceClient.refresh();
  await setImmediate();
  assert.equal(enabled(), false);
  assert.deepEqual(requests, ['1', '1', '2', '3'], 'retry the failed read then refresh only the active world');
});
