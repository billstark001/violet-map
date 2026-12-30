import assert from 'node:assert/strict';
import test from 'node:test';
import { decode } from '@msgpack/msgpack';
import { prepareTopMapTile, topMapEdge, type TopMapTilePayload } from '@violet-map/core/formats/top-map';
import { generateTopMapTile, type TopMapColumn } from '../src/topMapBake.js';

const region = { rx: -1, rz: -1 };
const columns = new Map([-32, -31].map((cx) => [String(cx), { cx, cz: -32, data: new Uint8Array() }]));
const options = {
  dim: 'overworld',
  sampleStride: 4,
  colorStride: 4,
  lightStride: 4,
  approach: 'top' as const,
  hasSkyLight: true,
  wallColors: true,
};

function column({ cx }: TopMapColumn) {
  const values = new Uint8Array(16 * 16 * 8);
  const view = new DataView(values.buffer);
  for (let i = 0; i < values.length; i += 8) view.setInt16(i, cx === -32 ? 9 : 2, true);
  return values;
}

for (const approach of ['top', 'bottom'] as const) {
  test(`bake ${approach} walls once from the owning column at each stored step`, () => {
    const top = approach === 'top';
    const calls: number[] = [];
    const bytes = generateTopMapTile(
      columns,
      region,
      { ...options, approach, sampleStride: top ? 4 : 1 },
      column,
      ({ cx }, requests) => {
        calls.push(cx);
        const result = new Uint8Array((requests.length / 14) * 3);
        for (let i = 0; i < requests.length; i += 14) {
          const [x, , step, dir, lo, hi] = requests.subarray(i, i + 6);
          assert.deepEqual([x, dir, lo, hi], [top ? 16 - step : 0, top ? 3 : 2, 2, 9]);
          assert.deepEqual(Array.from(requests.subarray(i + 6, i + 6 + step)), Array(step).fill(top ? 2 : 9));
          result.set([1, 0, 248], (i / 14) * 3);
        }
        return result;
      },
    );
    assert.deepEqual(calls, [top ? -32 : -31]);
    const tile = prepareTopMapTile(decode(bytes!) as TopMapTilePayload).payload;
    assert.equal(tile.schema, 7);
    assert.deepEqual(
      tile.walls!.map((w) => w.step),
      top ? [4, 8] : [2, 4, 8],
    );
    for (const { step, present, colors } of tile.walls!) {
      const mask = new Uint8Array(present.length);
      for (let z = 0; z < 16 / step; z++) {
        const edge = topMapEdge(512 / step, 16 / step - 1, z, true);
        mask[edge >> 3] |= 1 << (edge & 7);
        assert.deepEqual([...colors.subarray(edge * 2, edge * 2 + 2)], [0, 248]);
      }
      assert.deepEqual(present, mask);
    }
  });
}

test('a missing or malformed sampler fails a v7 bake and is never used for v6', () => {
  assert.throws(() => generateTopMapTile(columns, region, options, column), /missing top-map wall sampler/);
  assert.throws(
    () => generateTopMapTile(columns, region, options, column, () => new Uint8Array()),
    /invalid top-map wall sample length/,
  );
  const bytes = generateTopMapTile(columns, region, { ...options, wallColors: false }, column, () => assert.fail());
  const tile = prepareTopMapTile(decode(bytes!) as TopMapTilePayload).payload;
  assert.equal(tile.schema, 6);
  assert.equal(tile.walls, undefined);
});
