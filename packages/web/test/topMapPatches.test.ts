import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  TOP_MAP_MISSING_HEIGHT,
  type PreparedTopMapTile,
  type TopMapTilePayload,
} from '@violet-map/core/formats/top-map';
import type { MeshBuffers } from '@violet-renderer/data/mesh';
import { buildTopMapMesh } from '../src/render/topMapMesh';

function terrain(size: number, approach: 'top' | 'bottom'): PreparedTopMapTile {
  const heights = new Int16Array(size * size);
  const lights = new Uint8Array(size * size * 2);
  for (let z = 0; z < size; z++) {
    for (let x = 0; x < size; x++) {
      const i = z * size + x;
      heights[i] =
        (x < 12 && z < 12) || (x >= 60 && x < 68 && z >= 92 && z < 100)
          ? TOP_MAP_MISSING_HEIGHT
          : (x % 17) - (z % 13) + (x >= 64 ? 8 : 0);
      lights[i * 2] = x % 16;
      lights[i * 2 + 1] = z % 16;
    }
  }
  return {
    payload: {
      origin: { x: -512, z: -1024 },
      size: { blocks: size, samples: size, lightSamples: size, colorSamples: size },
      sampleStride: 1,
      colorStride: 1,
      lightStride: 1,
      minY: -16,
      maxY: 24,
      approach,
      walls: [2, 4, 8].map((step) => ({
        step,
        present: new Uint8Array(size * size).fill(255),
        colors: new Uint8Array(size * size * 4).fill(137),
      })),
    } as TopMapTilePayload,
    heights,
    lights,
    colors: new Uint8Array(size * size * 4),
  };
}

// Mesh-local vertex numbers and traversal order change with patch size.
// Compare every packed attribute and the triangle winding for each quad.
function quads(mesh: MeshBuffers | null): string[] {
  if (!mesh) return [];
  const result: string[] = [];
  for (let i = 0; i < mesh.indices.length; i += 6) {
    const vertex = (i / 6) * 4;
    const bytes = (values: Uint8Array | Uint16Array, components: number) =>
      Buffer.from(
        values.buffer,
        values.byteOffset + vertex * components * values.BYTES_PER_ELEMENT,
        4 * components * values.BYTES_PER_ELEMENT,
      ).toString('base64');
    result.push(
      [
        bytes(mesh.positions, 3),
        bytes(mesh.uvs!, 2),
        bytes(mesh.colors, 3),
        bytes(mesh.lights, 2),
        mesh.animations ? bytes(mesh.animations, 1) : 'AAAAAAAAAAA=',
        Array.from(mesh.indices.subarray(i, i + 6), (n) => n - vertex).join(','),
      ].join('|'),
    );
  }
  return result;
}

for (const approach of ['top', 'bottom'] as const) {
  test(`Top Map ${approach} patches match a full tile across masks, slopes, holes and seams`, () => {
    for (const [size, step, patchSize] of [
      [128, 2, 32],
      [128, 4, 64],
      [512, 8, 128],
    ]) {
      const data = terrain(size, approach);
      const mask = new Uint8Array(128);
      const onlineChunks = new Set<string>();
      for (let z = 0; z < size / 16; z++) {
        for (let x = 0; x < size / 16; x++) {
          if ((x * 11 + z * 5) % 7 > 2) continue;
          const index = z * 32 + x;
          mask[index >> 3] |= 1 << (index & 7);
          onlineChunks.add(`${x - 32},${z - 64}`);
        }
      }
      const whole = quads(buildTopMapMesh(data, { step, onlineChunks }));
      assert.ok(whole.length > 0);
      const separate: string[] = [];
      for (let z = 0; z < size; z += patchSize) {
        for (let x = 0; x < size; x += patchSize) {
          const mesh = buildTopMapMesh(data, { step, onlineChunkMask: mask, patch: { x, z, size: patchSize } });
          separate.push(...quads(mesh));
        }
      }
      assert.deepEqual(separate.sort(), whole.sort());
    }
  });
}

test('Top Map omits covered patches and rejects overlapping or out-of-tile cells', () => {
  const data = terrain(128, 'top');
  const patch = { x: 64, z: 64, size: 64 };
  assert.equal(buildTopMapMesh(data, { step: 4, patch, onlineChunkMask: new Uint8Array(128).fill(255) }), null);
  assert.throws(() => buildTopMapMesh(data, { step: 4, patch: { ...patch, x: 1 } }), RangeError);
  assert.throws(() => buildTopMapMesh(data, { step: 4, patch: { ...patch, z: 68 } }), RangeError);
});
