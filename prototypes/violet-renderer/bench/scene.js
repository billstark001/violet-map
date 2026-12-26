// Loaded virtually under packages/web/test by the runner. No viewer, remote assets, or workers.
import * as THREE from 'three';
import { meshSection } from '@violet-map/render/mesher/full';
import { ModelBaker } from '@violet-map/render/model';
import { AIR } from '@violet-map/core/domain';
import { createMaterials, createSharedUniforms, createTextureAnimationUniforms } from '../src/render/materials';
import { TransparencyRenderer } from '../src/render/transparency';

const start = performance.now();

THREE.ColorManagement.enabled = false;

const renderer = new THREE.WebGLRenderer({ antialias: false, preserveDrawingBuffer: true });

renderer.setSize(960, 720);

const oit = new TransparencyRenderer(renderer);
const gl = renderer.getContext(),
  debug = gl.getExtension('WEBGL_debug_renderer_info');
const gpu = debug ? gl.getParameter(debug.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER);
const scene = new THREE.Scene(),
  camera = new THREE.PerspectiveCamera(45, 4 / 3, 0.1, 500);

scene.background = new THREE.Color(0xd5e7f0);

const shared = createSharedUniforms();

shared.envFogDensity.value = 0;

shared.fogNear.value = 500;

shared.fogFar.value = 700;

const tex = new THREE.DataTexture(new Uint8Array([204, 183, 151, 255, 43, 130, 168, 150]), 2, 1);

tex.needsUpdate = true;

tex.magFilter = tex.minFilter = THREE.NearestFilter;

const animation = createTextureAnimationUniforms({
  ids: {},
  info: new Uint8Array(4),
  frames: new Uint8Array(4),
  infoSize: [1, 1],
  frameSize: [1, 1],
});
const materials = createMaterials(tex, shared, animation);
const palette = [AIR, { name: 'test:brick', properties: {} }, { name: 'test:glass', properties: {} }];
const bundle = { blockstates: {}, models: {} },
  atlas = {},
  info = {},
  textureHasAlpha = {};
const faces = Object.fromEntries(
  ['up', 'down', 'north', 'south', 'east', 'west'].map((d) => [d, { texture: '#all', cullface: d }]),
);

for (const [i, { name }] of palette.entries()) {
  info[name] = {
    occludes: i === 1,
    layer: i === 2 ? 'translucent' : 'opaque',
    filter: i === 1 ? 15 : 0,
    emit: 0,
    tint: 'none',
    cullSameBlock: true,
  };
  if (!i) continue;
  bundle.blockstates[name] = { variants: { '': { model: name } } };
  bundle.models[name] = { textures: { all: name }, elements: [{ from: [0, 0, 0], to: [16, 16, 16], faces }] };
  atlas[name] = { u0: (i - 1) / 2 + 0.05, v0: 0.05, u1: i / 2 - 0.05, v1: 0.95 };
  textureHasAlpha[name] = i === 2;
}

const res = { baker: new ModelBaker(bundle), atlas, info: (id) => info[id], textureHasAlpha, tint: () => [1, 1, 1] };

const index = (x, y, z) => x + 64 * (z + 64 * y);

const ids = new Uint16Array(64 * 64 * 48);

for (let y = 0; y < 48; y++)
  for (let z = 3; z <= 60; z++)
    for (let x = 3; x <= 60; x++) {
      const border = x === 3 || x === 60 || z === 3 || z === 60;
      const floor = y % 6 === 0 || y === 47;
      const post = x % 8 === 0 && z % 8 === 0;
      if (floor || post || border)
        ids[index(x, y, z)] =
          floor || post || y % 6 === 1 || y % 6 === 5 || (x === 3 || x === 60 ? z : x) % 6 === 0 ? 1 : 2;
    }

const blocks = ids.reduce((n, id) => n + (id > 0), 0);
const view = {
  getBlock: (x, y, z) =>
    x < 0 || x >= 64 || z < 0 || z >= 64 || y < 0 || y >= 48 ? AIR : palette[ids[index(x, y, z)]],
  getBiome: () => 'minecraft:plains',
  getSkyLight: () => 15,
  getBlockLight: () => 0,
};
const sections = [];

for (let cx = 0; cx < 4; cx++)
  for (let cz = 0; cz < 4; cz++) for (let sy = 0; sy < 3; sy++) sections.push({ cx, cz, sy, meshes: [] });

const column = sections.filter((s) => s.cx === 2 && s.cz === 3),
  patch = column.filter((s) => s.sy === 1);
const edit = index(42, 28, 60);

if (ids[edit] !== 1) throw Error('edit must be on wall');

// A rectangular cut crosses both an X and a Y section boundary.
const windowCells = [];

for (let x = 28; x < 36; x++)
  for (let y = 14; y < 18; y++) {
    const key = index(x, y, 60);
    if (!ids[key]) throw Error('missing wall block');
    windowCells.push([key, ids[key]]);
  }

const brush = sections.filter((s) => s.cx >= 1 && s.cx <= 2 && s.cz === 3 && s.sy < 2);

if (brush.length !== 4) throw Error('unexpected patch size');

const initMs = performance.now() - start;

function replaceGeometry(s, result) {
  for (const m of s.meshes) {
    scene.remove(m);
    m.geometry.dispose();
  }
  s.meshes.length = 0;
  for (const [layer, b] of Object.entries(result.layers)) {
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.BufferAttribute(b.positions, 3, true));
    if (b.uvs) g.setAttribute('uv', new THREE.BufferAttribute(b.uvs, 2, !b.atlasRects));
    if (b.atlasRects) g.setAttribute('atlasRect', new THREE.BufferAttribute(b.atlasRects, 4, true));
    g.setAttribute('tintColor', new THREE.BufferAttribute(b.colors, 3, true));
    g.setAttribute('lightData', new THREE.BufferAttribute(b.lights, 2, true));
    g.setIndex(new THREE.BufferAttribute(b.indices, 1));
    const m = new THREE.Mesh(g, materials[layer]);
    m.position.set(s.cx * 16, s.sy * 16, s.cz * 16);
    m.frustumCulled = false;
    s.meshes.push(m);
    scene.add(m);
  }
}

function run(mode, angle = 0.6, toggle = true, encode = true) {
  const t0 = performance.now();
  if (mode === 'brush' && toggle) {
    for (const [k, id] of windowCells) ids[k] ^= id;
  } else if (mode !== 'view' && toggle) ids[edit] ^= 1;
  camera.position.set(32 + 110 * Math.sin(angle), 67, 32 + 110 * Math.cos(angle));
  camera.lookAt(32, 22, 32);
  const dirty = { view: [], patch, column, brush, full: sections }[mode];
  const built = dirty.map((s) => meshSection(res, view, s.cx, s.sy, s.cz, true));
  const t1 = performance.now();
  dirty.forEach((s, i) => replaceGeometry(s, built[i]));
  const t2 = performance.now();
  oit.render(scene, camera);
  const t3 = performance.now();
  const output = encode ? renderer.domElement.toDataURL('image/png') : null;
  if (!encode) {
    const data = new Uint8Array(960 * 720 * 4);
    gl.readPixels(0, 0, 960, 720, gl.RGBA, gl.UNSIGNED_BYTE, data);
  }
  const t4 = performance.now();
  return {
    mode,
    times: { mesh: t1 - t0, install: t2 - t1, submit: t3 - t2, readEncode: t4 - t3, total: t4 - t0 },
    output,
  };
}

const first = run('full', 0.6, false);
const triangles = scene.children.reduce((n, m) => n + m.geometry.index.count / 3, 0);

window.probe = { run, first, stats: { blocks, triangles, gpu, initMs, oit: oit.diagnosticSnapshot() } };
