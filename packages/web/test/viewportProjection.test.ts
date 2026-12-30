import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PerspectiveCamera } from '../src/render/camera.js';
import { captureView } from '../src/render/viewSnapshot.js';
import { createViewportProjection } from '../src/scheduling/viewportProjection.js';
import { UNCLIPPED_VIEW } from '../src/view/worldGeometry.js';
import { testView } from './helpers/scheduling.js';

const lens = { kind: 'perspective' as const, fovYRadians: Math.PI / 2, aspect: 1, near: 0.1, zoom: 1 };
const down = { ...testView, projection: lens, position: { x: 8, y: 164, z: 8 }, direction: { x: 0, y: -1, z: 0 } };

const close = (actual: number, expected: number) =>
  assert.ok(Math.abs(actual - expected) < 1e-9, `${actual} != ${expected}`);

test('vertical flight uses drawing-buffer pixels and clips negative chunks to the portrait screen', () => {
  const project = createViewportProjection({ ...down, projection: { ...lens, aspect: 0.5 } }, 800, 256)!;
  const center = project(0, 0, 64, 64)!;
  close(center.pixelsPerBlock, 4);
  close(center.coverage, (16 / 100) * (16 / 200));
  close(center.centrality, 1);
  assert.equal(center.visibility, 1);
  // Ground extends 50 blocks to each side. Only 10 blocks of this chunk fit.
  const left = project(-3, 0, 64, 64)!;
  close(left.coverage, (10 / 100) * (16 / 200));
  close(left.centrality, project(3, 0, 64, 64)!.centrality);
  assert.ok(left.centrality < project(-2, 0, 64, 64)!.centrality);
  assert.equal(project(-4, 0, 64, 64), null);
  assert.equal(project(0, 7, 64, 64), null);
  const zoom = createViewportProjection({ ...down, projection: { ...lens, aspect: 0.5, zoom: 2 } }, 800, 256)!;
  close(zoom(0, 0, 64, 64)!.coverage, 4 * center.coverage);
  close(zoom(0, 0, 64, 64)!.pixelsPerBlock, 8);
  close(zoom(2, 0, 64, 64)!.coverage, (1 / 50) * (16 / 100));
  assert.equal(zoom(3, 0, 64, 64), null);
  const smaller = createViewportProjection(down, 400, 256)!;
  close(smaller(0, 0, 64, 64)!.pixelsPerBlock, 2);
});

test('oblique flight agrees with the renderer projection matrix at large world coordinates', () => {
  const offset = -29_999_984;
  const camera = new PerspectiveCamera(75, 390 / 844, 0.1, 10000);
  camera.zoom = 1.3;
  camera.position.set(offset + 21, 159, 98);
  camera.lookAt(offset + 104, 86, 149);
  const project = createViewportProjection(captureView(camera, false, UNCLIPPED_VIEW), 844, 256)!;
  const tile = project(offset / 16 + 6, 9, 64, 92)!;
  const m = camera.viewProjection();
  const component = (row: number, x: number, y: number, z: number) =>
    m[row] * x + m[4 + row] * y + m[8 + row] * z + m[12 + row];
  const us: number[] = [],
    vs: number[] = [];
  for (const x of [offset + 96, offset + 112])
    for (const y of [64, 92])
      for (const z of [144, 160]) {
        const w = component(3, x, y, z);
        us.push(component(0, x, y, z) / w);
        vs.push(component(1, x, y, z) / w);
      }
  const span = (v: number[]) => Math.min(1, Math.max(...v)) - Math.max(-1, Math.min(...v));
  close(tile.coverage, (span(us) * span(vs)) / 4);
  close(tile.pixelsPerBlock, (camera.projection()[5] * 422) / component(3, offset + 104, 78, 152));
});

test('a near-plane crossing includes clipped edges, including when the eye is inside the column', () => {
  const view = { ...testView, position: { x: 8, y: 0, z: 8 }, projection: { ...lens, near: 4 } };
  const project = createViewportProjection(view, 800, 256)!;
  const tile = project(0, 0, -1, 1)!;
  close(tile.coverage, 0.25);
  close(tile.pixelsPerBlock, 100);
  close(project(0, 0, -8, 8)!.coverage, 1);
  assert.equal(project(0, -1, -8, 8), null);
  assert.equal(createViewportProjection({ ...view, projection: { ...lens, near: 9 } }, 800, 256)!(0, 0, -8, 8), null);
});

test('fog accounts for both cylinder caps and the horizontal limit and preserves partially visible columns', () => {
  const above = createViewportProjection(down, 800, 160)!;
  // The nearest point is over 160 blocks away in 3D but only 152 below the eye.
  close(above(0, 4, 4, 12)!.visibility, 0.5);
  assert.equal(above(0, 4, 0, 4), null);
  const level = createViewportProjection({ ...down, direction: { x: 0, y: 0, z: 2 } }, 800, 160)!;
  close(level(0, 10, 60, 100)!.visibility, 0.5);
  assert.equal(level(0, 11, 60, 100), null);
});

test('invalid or non-flight projections disable screen priority', () => {
  assert.equal(createViewportProjection({ ...down, mode: 'top' }, 800, 256), null);
  assert.equal(createViewportProjection({ ...down, direction: { x: 0, y: 0, z: 0 } }, 800, 256), null);
  assert.equal(createViewportProjection(down, 0, 256), null);
  assert.equal(createViewportProjection(down, 800, NaN), null);
  const project = createViewportProjection(down, 800, 256)!;
  assert.equal(project(0, 0, NaN, 70), null);
  assert.equal(project(0, 0, 75, 70), null);
});
