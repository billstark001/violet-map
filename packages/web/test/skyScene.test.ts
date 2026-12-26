import assert from 'node:assert/strict';
import { test } from 'node:test';
import { skyFrame } from '../src/render/display.js';
import { PerspectiveCamera, OrthographicCamera } from '../src/render/camera.js';

test('sky uploads a single frame from the top left of a moon sheet', () => {
  assert.deepEqual(skyFrame(128, 64, 'moon-sheet'), [32, 32]);
  assert.deepEqual(skyFrame(129, 65, 'moon-sheet'), [32, 32]);
  assert.deepEqual(skyFrame(32, 32, 'single'), [32, 32]);
});

test('WebGPU clip volume, YXZ orientation and translated view agree at world scale', () => {
  for (const c of [new PerspectiveCamera(45, 1, 1, 100), new OrthographicCamera(-2, 2, 2, -2, 1, 100)]) {
    c.position.set(30000000, 20, 5);
    c.lookAt(29999990, 20, 5);
    const point = (d: number) => [30000000 - d, 20, 5];
    for (const d of [0, 0.9, 1.1, 50, 99, 101]) assert.equal(c.intersects(point(d), point(d)), d >= 1 && d <= 100);
    c.rotation.set(-Math.PI / 2, 0, 0);
    assert.ok(c.intersects([30000000, 0, 5], [30000001, 1, 6]));
    assert.equal(c.direction().y, -1);
  }
});

test('camera translation preserves fractional motion at the world border', () => {
  const c = new PerspectiveCamera();
  c.position.set(29999984.375, 40, -29999984.25);
  const v = new Float32Array(c.relativeView());
  assert.equal(v[12], -0.375);
  assert.equal(v[14], 0.25);
});
