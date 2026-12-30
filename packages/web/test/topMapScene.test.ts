import assert from 'node:assert/strict';
import { test } from 'node:test';
import { TopMapScene } from '../src/render/topMapScene.js';
import { meshByteLength } from '../src/view/meshBuffers.js';
import { RecordingDisplay, topTile } from './helpers/terrainDisplay.js';

function largeTile() {
  const data = topTile(-512, 0);
  data.payload.size.blocks = 512;
  data.payload.sampleStride = data.payload.lightStride = data.payload.colorStride = 128;
  return data;
}

test('only affected patches are replaced and hidden neighbors are restored on a mask change', () => {
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  display.add('tile', largeTile());
  display.setEnabled(true);
  display.update('tile', 2, '', undefined);
  assert.equal(gpu.meshes.size, 64);
  const mask = new Uint8Array(128);
  mask[4] = 2; // chunk (1,1), interior of the first patch
  display.update('tile', 2, 'inside', mask);
  assert.deepEqual(gpu.removed, [0]);
  display.setWanted(new Set());
  mask[12] = 8; // (3,3), single-height surface and no baked walls
  display.update('tile', 2, 'corner', mask);
  assert.deepEqual(gpu.removed.slice(1), [64]);
  const meshes = [...gpu.meshes.values()];
  assert.ok(meshes.every((m) => m.visible && m.texture === 0));
  assert.equal(
    display.snapshot('tile').meshBytes,
    meshes.reduce((sum, m) => sum + meshByteLength(m.mesh), 0),
  );
  display.update('tile', 8, '', undefined);
  assert.equal(gpu.meshes.size, 1, 'a distant tile without coverage uses one draw');
  display.update('tile', 8, 'corner', mask);
  assert.equal(gpu.meshes.size, 16);
  display.update('tile', 8, 'all', new Uint8Array(128).fill(255));
  assert.equal(gpu.meshes.size, 0);
  assert.equal(display.snapshot('tile').meshBytes, 0);
  display.update('tile', 8, '', undefined);
  assert.equal(gpu.meshes.size, 16);
  display.dispose();
  assert.deepEqual(gpu.removedTextures, [0]);
  assert.equal(gpu.meshes.size, 0);
});

test('a baked seam refreshes the two adjacent patches at a corner and leaves the diagonal untouched', () => {
  const data = largeTile();
  data.payload.sampleStride = 4;
  data.payload.size.samples = 128;
  data.heights = new Int16Array(128 * 128);
  // A four-block rise on x = 64 places the baked wall on the right patch.
  for (let z = 0; z < 128; z++) data.heights.fill(4, z * 128 + 16, (z + 1) * 128);
  data.payload.walls = [{ step: 4, present: new Uint8Array(4064).fill(255), colors: new Uint8Array(65024) }];
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  display.add('tile', data);
  display.setEnabled(true);
  display.update('tile', 2, '', undefined);
  const wallVertices = () =>
    [...gpu.meshes.values()].reduce(
      (n, { mesh }) => n + (mesh.animations?.reduce((sum, flag) => sum + flag, 0) ?? 0),
      0,
    );
  assert.equal(wallVertices(), (512 / 2) * 4);
  const mask = new Uint8Array(128);
  mask[12] = 8;
  display.update('tile', 2, 'corner', mask);
  assert.deepEqual(
    gpu.removed.slice().sort((a, b) => a - b),
    [0, 1, 8],
  );
  assert.equal(wallVertices(), ((512 - 16) / 2) * 4);
  mask[12] |= 16;
  display.update('tile', 2, 'next', mask);
  // The patch on the left has an online neighbor already and cannot emit a wall toward this column.
  assert.equal(gpu.removed.length, 5);
  display.update('tile', 2, '', undefined);
  assert.equal(wallVertices(), (512 / 2) * 4);
  display.dispose();
});

test('failed patch uploads leave the old tile intact and release every staged mesh', () => {
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  display.setEnabled(true);
  display.add('tile', largeTile());
  display.update('tile', 8, '', undefined);
  const before = display.snapshot('tile');
  const upload = gpu.upload.bind(gpu);
  gpu.upload = (...args) => {
    if (gpu.meshes.size === 3) throw new Error('rejected');
    return upload(...args);
  };
  assert.throws(() => display.update('tile', 4, 'one', new Uint8Array(128).fill(1)), /rejected/);
  assert.deepEqual(display.snapshot('tile'), before);
  assert.deepEqual([...gpu.meshes.keys()], [0]);
  display.dispose();
  assert.equal(gpu.meshes.size, 0);
  assert.deepEqual(gpu.removedTextures, [0]);
});

test('Top Map keeps per-tile textures across mesh replacements and releases each handle exactly once', () => {
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  const data = topTile(-512, 1024);
  display.add('-1,2', data);
  assert.throws(() => display.add('-1,2', data), /already has GPU resources/);
  assert.deepEqual(gpu.textures.get(0), { width: 4, height: 4, rgba: data.colors });
  display.update('-1,2', 2, '', undefined);
  const mesh = gpu.meshes.get(0);
  assert.ok(mesh);
  assert.equal(mesh.layer, 'top');
  assert.equal(mesh.texture, 0);
  assert.deepEqual(mesh.origin, [-512, 0, 1024]);
  assert.equal(mesh.visible, false);
  display.setEnabled(true);
  assert.equal(mesh.visible, true);
  display.update('-1,2', 2, '', undefined);
  assert.equal(gpu.meshes.get(0), mesh);
  display.update('-1,2', 4, '', undefined);
  assert.deepEqual(gpu.removed, [0]);
  assert.deepEqual(gpu.removedTextures, []);
  assert.equal(gpu.meshes.get(1)?.texture, 0);
  display.setWanted(new Set());
  assert.equal(display.snapshot('-1,2').visible, false);
  assert.equal(gpu.meshes.get(1)?.visible, false);
  display.setEnabled(false);
  display.setWanted(new Set(['-1,2']));
  assert.equal(gpu.meshes.get(1)?.visible, false);
  display.setEnabled(true);
  assert.equal(gpu.meshes.get(1)?.visible, true);
  assert.equal(display.snapshot('-1,2').visible, true);
  display.remove('-1,2');
  display.dispose();
  assert.deepEqual(gpu.removed, [0, 1]);
  assert.deepEqual(gpu.removedTextures, [0]);
  assert.equal(gpu.meshes.size, 0);
  assert.equal(gpu.textures.size, 0);
});

test('online coverage removes offline geometry and a later gap reuses its texture', () => {
  const gpu = new RecordingDisplay();
  const display = new TopMapScene(gpu);
  display.setEnabled(true);
  display.add('0,0', topTile());
  display.update('0,0', 1, '', undefined);
  assert.ok(display.snapshot('0,0').meshBytes > 0);
  display.update('0,0', 1, 'all', new Uint8Array(128).fill(255));
  assert.deepEqual(display.snapshot('0,0'), { step: 1, coverageKey: 'all', visible: false, meshBytes: 0 });
  assert.deepEqual(gpu.removed, [0]);
  assert.equal(gpu.textures.size, 1);
  display.update('0,0', 1, '', undefined);
  assert.equal(gpu.meshes.get(1)?.texture, 0);
  display.dispose();
  assert.deepEqual(gpu.removed, [0, 1]);
  assert.deepEqual(gpu.removedTextures, [0]);
});
