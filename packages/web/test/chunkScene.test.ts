import { captureView } from '../src/render/viewSnapshot.js';
import { OrthographicCamera, PerspectiveCamera } from '../src/render/camera.js';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ChunkScene } from '../src/render/chunkScene.js';
import { TerrainBuffers } from '../src/render/display.js';
import { meshByteLength, SECTION_VISIBILITY_ALL } from '../src/view/meshBuffers.js';
import { UNCLIPPED_VIEW } from '../src/view/worldGeometry.js';
import { RecordingDisplay } from './helpers/terrainDisplay.js';

const mesh = {
  positions: new Uint16Array([0, 0, 0, 65535, 0, 0, 0, 65535, 0]),
  indices: new Uint16Array([0, 1, 2]),
  colors: new Uint8Array(9),
  lights: new Uint8Array(6),
};
const entry = { key: 'chunk', cx: -2, cz: 3, surfaceY: 64 };

test('tile coverage snapshots survive replacements and change only when visible membership changes', () => {
  const scene = new ChunkScene(new RecordingDisplay());
  scene.replace(entry, { mode: 'lod', mesh }, 1, 8);
  const old = scene.displayedChunkKeys();
  scene.replace(entry, { mode: 'lod', mesh }, 2, 2);
  assert.equal(scene.displayedChunkKeys(), old);
  scene.remove(entry.key);
  scene.replace(entry, { mode: 'lod', mesh }, 3, 4);
  assert.equal(scene.displayedChunkKeys(), old);
  const other = { ...entry, key: 'second', cx: 10 };
  scene.replace(other, { mode: 'lod', mesh }, 4, 8);
  scene.remove(entry.key);
  const next = scene.displayedChunkKeys();
  assert.deepEqual([...old], ['-2,3']);
  assert.deepEqual([...next], ['10,3']);
  scene.dispose();
  assert.equal(scene.displayedChunkKeys().size, 0);
  assert.deepEqual([...next], ['10,3']);
});

test('an orthographic map uses per-block surface color only where a tile is available', () => {
  const gpu = new RecordingDisplay();
  let available = false;
  const scene = new ChunkScene(gpu, (cx, cz) => available && cx === entry.cx && cz === entry.cz);
  const map = captureView(new OrthographicCamera(), true, UNCLIPPED_VIEW);
  scene.setView(map);
  scene.replace(entry, { mode: 'lod', mesh }, 1, 8);
  assert.ok(scene.displayedChunkKeys().has('-2,3'));
  available = true;
  scene.updateVisibility(new Set());
  assert.equal(gpu.meshes.get(0)?.visible, false);
  assert.equal(scene.displayedChunkKeys().size, 0);
  scene.setView(captureView(new PerspectiveCamera(), true, UNCLIPPED_VIEW));
  assert.ok(scene.displayedChunkKeys().has('-2,3'));
  scene.setView(map);
  assert.equal(gpu.meshes.get(0)?.visible, false);
  available = false;
  scene.updateVisibility(new Set());
  assert.equal(gpu.meshes.get(0)?.visible, true);
  scene.setView({ ...map, clip: { minY: 0, maxY: 64 } });
  assert.equal(gpu.meshes.get(0)?.visible, false);
  scene.setView(map);
  available = true;
  scene.replace(entry, { mode: 'full', sections: [{ sy: 0, layers: { opaque: mesh }, visibility: 0 }] }, 2, 1);
  scene.updateVisibility(new Set([entry.key]));
  assert.ok(scene.displayedChunkKeys().has('-2,3'));
  scene.dispose();
});

test('device startup only uploads surviving layers with their latest visibility and stable handles', () => {
  const buffers = new TerrainBuffers();
  const scene = new ChunkScene(buffers);
  scene.replace(entry, { mode: 'lod', mesh }, 1, 2);
  scene.replace(
    entry,
    {
      mode: 'full',
      sections: [{ sy: -1, layers: { opaque: mesh, specialCutout: mesh }, visibility: SECTION_VISIBILITY_ALL }],
    },
    2,
    1,
  );
  const calls: unknown[] = [];
  const device: Parameters<TerrainBuffers['attach']>[0] = {
    upload(id, layer, x, y, z, positions) {
      assert.equal(positions, mesh.positions);
      calls.push([id, layer, x, y, z]);
    },
    visible(id, value) {
      calls.push([id, value]);
    },
    remove(id) {
      calls.push([id]);
    },
    texture() {
      assert.fail('unexpected texture');
    },
    remove_texture() {
      assert.fail('unexpected texture');
    },
  };
  buffers.attach(device);
  assert.deepEqual(calls, [
    [2, 'opaque', -32, -16, 48],
    [3, 'specialCutout', -32, -16, 48],
    [3, false],
  ]);
  assert.throws(() => buffers.attach(device), /already attached/);
  calls.length = 0;
  scene.updateVisibility(new Set([entry.key]));
  scene.dispose();
  assert.deepEqual(calls, [[3, true], [2], [3]]);
  const cancelled = new TerrainBuffers();
  const abandoned = new ChunkScene(cancelled);
  abandoned.replace(entry, { mode: 'lod', mesh }, 1, 2);
  abandoned.dispose();
  calls.length = 0;
  cancelled.attach(device);
  assert.deepEqual(calls, []);
});

test('a rejected staged layer releases only its own column, including any unsubmitted layers', () => {
  const buffers = new TerrainBuffers();
  const scene = new ChunkScene(buffers);
  const other = { ...entry, cx: 4, key: 'other' };
  scene.replace(
    entry,
    {
      mode: 'full',
      sections: [
        { sy: 0, layers: { opaque: mesh, cutout: mesh, translucent: mesh }, visibility: SECTION_VISIBILITY_ALL },
      ],
    },
    1,
    1,
  );
  scene.replace(other, { mode: 'lod', mesh }, 1, 2);
  const live = new Set<number>();
  const submitted: number[] = [];
  buffers.onRejectedColumn = (cx, cz, error) => {
    assert.deepEqual([cx, cz], [entry.cx, entry.cz]);
    assert.match(String(error), /indices/);
    scene.remove(entry.key);
  };
  buffers.attach({
    upload(id) {
      submitted.push(id);
      if (id === 2) throw new Error('invalid terrain indices');
      live.add(id);
    },
    remove(id) {
      live.delete(id);
    },
    visible() {},
    texture() {},
    remove_texture() {},
  });
  assert.deepEqual(submitted, [1, 2, 4]);
  assert.deepEqual([...live], [4]);
  assert.equal(scene.meshBytes, meshByteLength(mesh));
  scene.dispose();
  assert.equal(live.size, 0);
});

test('section visibility revisits independent entrances and stops at a solid neighbor', () => {
  const mask = (pairs: number[][]) =>
    pairs.reduce((value, [from, to]) => value + 2 ** (from * 6 + to) + 2 ** (to * 6 + from), 0);
  const all = SECTION_VISIBILITY_ALL;
  const sections = [
    [0, 0, mask([[2, 3]])],
    [1, 0, all],
    [
      2,
      0,
      mask([
        [4, 5],
        [2, 3],
      ]),
    ],
    [0, -1, all],
    [1, -1, all],
    [2, -1, all],
    [2, 1, all],
    [3, 0, 0],
    [4, 0, all],
  ];
  const gpu = new RecordingDisplay();
  const scene = new ChunkScene(gpu);
  const camera = new PerspectiveCamera();
  camera.position.set(1, 1, 1);
  scene.setView(captureView(camera, false, UNCLIPPED_VIEW));
  for (const [cx, cz, visibility] of sections) {
    scene.replace(
      { key: [cx, cz].join(','), cx, cz, surfaceY: 100 },
      { mode: 'full', sections: [{ sy: 0, visibility, layers: { opaque: mesh } }] },
      1,
      1,
    );
  }
  scene.updateVisibility(new Set());
  assert.equal(scene.hasVisibleMesh('2,1'), true, 'a north entrance reveals the south corridor after a west entry');
  assert.equal(scene.hasVisibleMesh('3,0'), true, 'a solid boundary still renders');
  assert.equal(scene.hasVisibleMesh('4,0'), false, 'zero connectivity stops traversal');
  assert.equal(gpu.meshes.get(8)?.visible, false);
  scene.updateSurface('0,0', -3);
  scene.updateVisibility(new Set());
  assert.equal(scene.hasVisibleMesh('4,0'), true, 'above the surface all sections become visible');
  scene.dispose();
  assert.equal(gpu.meshes.size, 0);
});

test('scene applies section clipping, full detail radius and LOD to distinct mesh handles', () => {
  const gpu = new RecordingDisplay();
  const terrain = new ChunkScene(gpu);
  const camera = new PerspectiveCamera();
  camera.position.set(0, 80, 0);
  terrain.setView(captureView(camera, false, UNCLIPPED_VIEW));
  const full = terrain.replace(
    entry,
    {
      mode: 'full',
      sections: [{ sy: -1, layers: { opaque: mesh, specialCutout: mesh }, visibility: SECTION_VISIBILITY_ALL }],
    },
    1,
    1,
  );
  assert.equal(full.meshBytes, 2 * meshByteLength(mesh));
  assert.equal(terrain.meshBytes, full.meshBytes);
  assert.deepEqual(gpu.meshes.get(0)?.origin, [-32, -16, 48]);
  assert.equal(gpu.meshes.get(0)?.layer, 'opaque');
  assert.equal(gpu.meshes.get(1)?.visible, false);
  const detail = new Set([entry.key]);
  terrain.updateVisibility(detail);
  assert.equal(gpu.meshes.get(1)?.visible, true);
  assert.equal(terrain.displayedChunkKeys().has('-2,3'), true);
  terrain.setView(captureView(camera, true, { minY: 0, maxY: 64 }));
  assert.equal(terrain.displayedChunkKeys().size, 0);
  assert.equal(gpu.meshes.get(0)?.visible, false);
  assert.equal(gpu.meshes.get(1)?.visible, false);
  terrain.setView(captureView(camera, false, UNCLIPPED_VIEW));
  terrain.updateVisibility(detail);
  assert.equal(terrain.displayedChunkKeys().size, 1);
  assert.equal(gpu.meshes.get(1)?.visible, true);
  const lod = terrain.replace(entry, { mode: 'lod', mesh }, 2, 2);
  assert.deepEqual(lod, {
    displayed: 'lod',
    displayedVersion: 2,
    displayedLodStep: 2,
    meshBytes: meshByteLength(mesh),
  });
  assert.deepEqual(gpu.removed, [0, 1]);
  assert.deepEqual(gpu.meshes.get(2)?.origin, [-32, 0, 48]);
  assert.equal(gpu.meshes.get(2)?.layer, 'lod');
  terrain.setView(captureView(camera, true, { minY: 0, maxY: 64 }));
  assert.equal(gpu.meshes.get(2)?.visible, false);
  assert.equal(terrain.displayedChunkKeys().size, 0);
  terrain.dispose();
  terrain.dispose();
  assert.deepEqual(gpu.removed, [0, 1, 2]);
  assert.equal(gpu.meshes.size, 0);
  assert.equal(terrain.meshBytes, 0);
});

test('special-only chunks do not hide offline tiles outside the detail radius', () => {
  const gpu = new RecordingDisplay();
  const terrain = new ChunkScene(gpu);
  terrain.replace(
    entry,
    { mode: 'full', sections: [{ sy: 0, visibility: 0, layers: { specialTranslucent: mesh } }] },
    1,
    1,
  );
  assert.equal(terrain.displayedChunkKeys().size, 0);
  terrain.updateVisibility(new Set([entry.key]));
  assert.equal(terrain.displayedChunkKeys().size, 1);
  terrain.updateVisibility(new Set());
  assert.equal(terrain.displayedChunkKeys().size, 0);
  terrain.replace(entry, { mode: 'lod', mesh: null }, 2, 4);
  assert.equal(gpu.meshes.size, 0);
  assert.equal(terrain.hasVisibleMesh(entry.key), false);
});

test('a failed layer upload releases new handles and keeps the previous chunk resident', (t) => {
  const gpu = new RecordingDisplay();
  const terrain = new ChunkScene(gpu);
  terrain.replace(entry, { mode: 'lod', mesh }, 1, 4);
  const upload = gpu.upload.bind(gpu);
  t.mock.method(gpu, 'upload', (...args: Parameters<typeof upload>) => {
    if (args[0] === 'cutout') throw new Error('upload failed');
    return upload(...args);
  });
  assert.throws(
    () =>
      terrain.replace(
        entry,
        {
          mode: 'full',
          sections: [{ sy: 0, visibility: 0, layers: { opaque: mesh, cutout: mesh } }],
        },
        2,
        1,
      ),
    /upload failed/,
  );
  assert.deepEqual(gpu.removed, [1]);
  assert.equal(gpu.meshes.get(0)?.layer, 'lod');
  assert.equal(terrain.meshBytes, meshByteLength(mesh));
  assert.equal(terrain.hasVisibleMesh(entry.key), true);
  terrain.dispose();
  assert.deepEqual(gpu.removed, [1, 0]);
});
