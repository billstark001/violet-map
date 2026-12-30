import assert from 'node:assert/strict';
import { test } from 'node:test';
import { buildTopMapMesh } from '../src/render/topMapMesh';
import {
  prepareTopMapTile,
  TOP_MAP_SCHEMA,
  TOP_MAP_MISSING_HEIGHT,
  topMapEdge,
  type PreparedTopMapTile,
  type TopMapTilePayload,
} from '@violet-map/core/formats/top-map';

for (const approach of ['top', 'bottom'] as const) {
  test(`Top Map ${approach} walls use owner UVs or a single baked material, including step 2`, () => {
    const heights = new Int16Array(128 * 128).fill(TOP_MAP_MISSING_HEIGHT);
    heights[128 + 1] = approach === 'top' ? 9 : 2;
    heights[128 + 2] = approach === 'top' ? 2 : 9;
    const layers = [4, 8].map((step) => {
      const n = 512 / step;
      return { step, present: new Uint8Array((n * (n - 1)) / 4), colors: new Uint8Array(4 * n * (n - 1)) };
    });
    const edge = topMapEdge(128, 1, 1, true);
    layers[0].present[edge >> 3] |= 1 << (edge & 7);
    layers[0].colors[edge * 2 + 1] = 248;
    const payload: TopMapTilePayload = {
      schema: 7,
      kind: 'topmap-region',
      dimension: 'minecraft:overworld',
      region: { x: 0, z: 0 },
      origin: { x: 0, z: 0 },
      approach,
      size: { blocks: 512, samples: 128, colorSamples: 512, lightSamples: 1 },
      sampleStride: 4,
      colorStride: 1,
      lightStride: 512,
      chunks: 1,
      minY: 2,
      maxY: 9,
      heightEncoding: 'int16le',
      colorEncoding: 'rgba8888',
      lightEncoding: 'sky-block-u4',
      heights: new Uint8Array(heights.buffer),
      colors: new Uint8Array(512 * 512 * 4),
      lights: new Uint8Array([15, 0]),
      wallEncoding: 'rgb565le',
      walls: layers,
    };
    const data = prepareTopMapTile(payload);
    assert.throws(() => prepareTopMapTile({ ...payload, schema: 6 }), /unexpected walls/);
    assert.throws(() => prepareTopMapTile({ ...payload, walls: [layers[1], layers[0]] }), /bad top-map wall/);
    assert.throws(
      () => prepareTopMapTile({ ...payload, walls: [{ ...layers[0], colors: new Uint8Array(2) }, layers[1]] }),
      /bad top-map wall/,
    );
    const patch = { x: 0, z: 0, size: 16 };
    for (const step of [2, 4]) {
      const mesh = buildTopMapMesh(data, { step, patch, cardinalLighting: true })!;
      const a = buildTopMapMesh(data, { step, patch, useWallColors: false })!;
      assert.deepEqual(a.positions, mesh.positions);
      assert.equal(a.animations, undefined);
      assert.equal(
        mesh.animations!.reduce((t, v) => t + v, 0),
        16 / step,
      );
      for (const [i, flag] of mesh.animations!.entries()) {
        if (!flag) continue;
        assert.equal(a.uvs![2 * i], Math.round((7.5 * 65535) / 512));
        assert.deepEqual([...mesh.colors.slice(i * 3, i * 3 + 3)], [153, 0, 0]);
      }
    }
    layers[0].present.fill(0);
    assert.equal(buildTopMapMesh(data, { step: 4, patch })!.animations, undefined);
    heights[128 + 1] = approach === 'top' ? 2 : 9;
    heights[128 + 2] = approach === 'top' ? 9 : 2;
    const opposite = buildTopMapMesh(data, { step: 4, patch })!;
    assert.equal(opposite.uvs!.filter((v, i) => i % 2 === 0 && v === Math.round((8.5 * 65535) / 512)).length, 4);
  });
}

test('top-map mesh retains the final partial cell for non-dividing LOD steps', () => {
  const size = 5;
  const payload = {
    size: { blocks: size, samples: size, colorSamples: size, lightSamples: size },
    sampleStride: 1,
    lightStride: 1,
    minY: 0,
    approach: 'top',
  } as TopMapTilePayload;
  const data: PreparedTopMapTile = {
    payload,
    heights: new Int16Array(size * size).fill(10),
    colors: new Uint8Array(size * size * 4),
    lights: new Uint8Array(size * size * 2).fill(15),
  };
  const mesh = buildTopMapMesh(data, { step: 2 });
  assert.ok(mesh);
  assert.ok(mesh.indices instanceof Uint16Array);
  assert.deepEqual([...mesh.uvs!.subarray(0, 4)], [0, 0, 26214, 0]);
  assert.deepEqual([...mesh.lights.subarray(0, 2)], [255, 255]);
  assert.deepEqual(mesh.bounds?.min, [0, -16, 0]);
  assert.deepEqual(mesh.bounds?.max, [size, 10, size]);
  assert.ok(buildTopMapMesh(data, { step: size + 1 }));
});

test('dense top-map tiles keep indices beyond 65535 and encode vertical surfaces', () => {
  const size = 128;
  const data: PreparedTopMapTile = {
    payload: {
      size: { blocks: size, samples: size, lightSamples: size, colorSamples: size },
      sampleStride: 1,
      lightStride: 1,
      minY: -10,
      approach: 'top',
    } as TopMapTilePayload,
    heights: new Int16Array(size * size).fill(-10),
    colors: new Uint8Array(size * size * 4),
    lights: new Uint8Array(size * size * 2),
  };
  const mesh = buildTopMapMesh(data, { step: 1 });
  assert.ok(mesh);
  assert.ok(mesh.indices instanceof Uint32Array);
  assert.ok(mesh.indices.at(-1)! > 65_535);
  assert.deepEqual(mesh.bounds, { min: [0, -26, 0], max: [size, -10, size] });
});

test('decoded top-map tiles reject missing fields and fractional strides', () => {
  const payload: TopMapTilePayload = {
    schema: TOP_MAP_SCHEMA,
    kind: 'topmap-region',
    dimension: 'minecraft:overworld',
    approach: 'top',
    region: { x: 0, z: 0 },
    origin: { x: 0, z: 0 },
    size: { blocks: 512, samples: 1, colorSamples: 1, lightSamples: 1 },
    sampleStride: 512,
    colorStride: 512,
    lightStride: 512,
    chunks: 1,
    minY: 0,
    maxY: 16,
    heightEncoding: 'int16le',
    colorEncoding: 'rgba8888',
    lightEncoding: 'sky-block-u4',
    heights: new Uint8Array(2),
    colors: new Uint8Array(4),
    lights: new Uint8Array(2),
  };
  assert.equal(prepareTopMapTile(payload).heights.length, 1);
  assert.throws(() => prepareTopMapTile({ ...payload, sampleStride: 512.5 }), /bad top-map tile payload/);
  assert.throws(() => prepareTopMapTile(null as unknown as TopMapTilePayload), /bad top-map tile payload/);
});
