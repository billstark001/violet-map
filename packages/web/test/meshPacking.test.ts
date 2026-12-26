import assert from 'node:assert/strict';
import { test } from 'node:test';
import { packIndices } from '../src/render/meshPacking.js';

test('index packing respects input offsets and reserves the WebGL2 restart marker', () => {
  const values = new Uint32Array([99, 0, 32_768, 65_534, 88]).subarray(1, 4);
  const packed = packIndices(values, 65_535);
  assert.ok(packed instanceof Uint16Array);
  assert.deepEqual([...packed], [0, 32_768, 65_534]);
  assert.equal(packed.buffer.byteLength, 6);
  values[2] = 65_535;
  assert.equal(packIndices(values, 65_536), values);
  assert.equal(packIndices(values, 65_537), values);
});
