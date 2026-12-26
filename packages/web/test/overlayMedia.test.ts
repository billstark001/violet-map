import { createOverlayMediaLoader } from '../src/runtime/overlayMediaLoader.js';
import type { MediaFeature, MediaVersion } from '@violet-map/core/overlays';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { decodeOverlayMedia, modelResource, type MediaDevice } from '../src/render/overlayMedia.js';

const loadMedia = createOverlayMediaLoader(decodeOverlayMedia);

test('GLB instances reuse one GPU asset and release it exactly once', () => {
  const allocations: number[] = [];
  const released: number[] = [];
  const placements: { id: number; order: number; feature: MediaFeature }[] = [];
  const gpu: MediaDevice = {
    overlay_upload(glb, images) {
      allocations.push(glb.length);
      assert.equal(images.length, 1);
      return JSON.stringify({ id: 5, bytes: 600 });
    },
    overlay_instance(id, order, json) {
      placements.push({ id, order, feature: JSON.parse(json) });
      return placements.length;
    },
    overlay_release(id) {
      released.push(id);
    },
  };
  const resource = modelResource(gpu, new Uint8Array(44), [[1, 1, new Uint8Array(4)]]);
  const feature = { placement: 'model', position: [1, 2, 3], lighting: 'scene' } as MediaFeature;
  const a = resource.instantiate(feature, 0);
  const b = resource.instantiate({ ...feature, position: [4, 5, 6] }, 1);
  const label = resource.instantiate({ ...feature, lighting: 'label' }, 2);
  assert.deepEqual([a, b, label], [1, 2, 3]);
  assert.deepEqual(allocations, [44]);
  assert.deepEqual(
    placements.map((p) => p.id),
    [5, 5, 5],
  );
  assert.deepEqual(
    placements.map((p) => p.order),
    [0, 1, 2],
  );
  assert.deepEqual(placements[0].feature.position, [1, 2, 3]);
  assert.deepEqual(placements[1].feature.position, [4, 5, 6]);
  assert.equal(placements[2].feature.lighting, 'label');
  assert.equal(resource.bytes, 600);
  resource.dispose();
  resource.dispose();
  assert.deepEqual(released, [5]);
  assert.throws(() => resource.instantiate(feature, 3), /disposed/);
});

test('static GLB upload rejects external dependencies and truncated image views before GPU work', async () => {
  const version = { mediaType: 'model/gltf-binary' } as MediaVersion;
  const glb = (model: unknown) => {
    const raw = new TextEncoder().encode(JSON.stringify(model));
    const bytes = new Uint8Array(28 + raw.length);
    const view = new DataView(bytes.buffer);
    for (const [i, v] of [0x46546c67, 2, bytes.length, raw.length, 0x4e4f534a].entries())
      view.setUint32(i * 4, v, true);
    bytes.set(raw, 20);
    view.setUint32(24 + raw.length, 0x004e4942, true);
    return bytes.buffer;
  };
  const decode = (model: unknown) =>
    decodeOverlayMedia(glb(model), version, new AbortController().signal, 4096, {} as MediaDevice);
  await assert.rejects(decode({ buffers: [{ uri: 'https://example.invalid/texture' }] }), /embedded/);
  await assert.rejects(
    decode({ images: [{ mimeType: 'image/png', bufferView: 0 }], bufferViews: [{ buffer: 0, byteLength: 100 }] }),
    /image range/,
  );
});

test('media failures and download limits fail before optional loaders, preserving pinned content identity', async (t) => {
  const original = globalThis.fetch;
  t.after(() => {
    globalThis.fetch = original;
  });
  let requests = 0;
  globalThis.fetch = async () => {
    requests++;
    return new Response('not pinned', { headers: { 'content-type': 'image/png' } });
  };
  const version = {
    assetId: 'a',
    versionId: 'v',
    digest: '0'.repeat(64),
    bytes: 10,
    mediaType: 'image/png',
  } as MediaVersion;
  await assert.rejects(
    loadMedia(
      {
        version,
        resource: {
          schemaVersion: 1,
          kind: 'overlay-media',
          artifact: { digest: version.digest, bytes: version.bytes, mediaType: version.mediaType, format: 'png' },
          url: '/api/resources/media',
        },
      },
      new AbortController().signal,
      4096,
      {} as MediaDevice,
    ),
    /resource (?:size|digest)/,
  );
  await assert.rejects(
    loadMedia(
      {
        version: { ...version, bytes: 100 * 1024 ** 2 },
        resource: {
          schemaVersion: 1,
          kind: 'overlay-media',
          artifact: { digest: version.digest, bytes: 100 * 1024 ** 2, mediaType: version.mediaType, format: 'png' },
          url: '/api/resources/media',
        },
      },
      new AbortController().signal,
      4096,
      {} as MediaDevice,
    ),
    /download budget/,
  );
  assert.equal(requests, 1);
  let cancelled = false;
  globalThis.fetch = async () =>
    new Response(
      new ReadableStream({
        start(controller) {
          controller.enqueue(new Uint8Array(version.bytes + 1));
        },
        cancel() {
          cancelled = true;
        },
      }),
      { headers: { 'content-type': 'image/png' } },
    );
  await assert.rejects(
    loadMedia(
      {
        version,
        resource: {
          schemaVersion: 1,
          kind: 'overlay-media',
          artifact: { digest: version.digest, bytes: version.bytes, mediaType: version.mediaType, format: 'png' },
          url: '/api/resources/media',
        },
      },
      new AbortController().signal,
      4096,
      {} as MediaDevice,
    ),
    /resource (?:size|digest)/,
  );
  assert.equal(cancelled, true);
  globalThis.fetch = async () => new Response(null, { status: 503 });
  await assert.rejects(
    loadMedia(
      {
        version,
        resource: {
          schemaVersion: 1,
          kind: 'overlay-media',
          artifact: { digest: version.digest, bytes: version.bytes, mediaType: version.mediaType, format: 'png' },
          url: '/api/resources/media',
        },
      },
      new AbortController().signal,
      4096,
      {} as MediaDevice,
    ),
    /HTTP 503/,
  );
});
