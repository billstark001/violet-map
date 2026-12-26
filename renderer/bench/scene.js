// Loaded virtually under packages/web/test by the runner. No viewer, remote assets, or workers.
import * as THREE from 'three';
import { ChunkNeighborhood, meshSection } from '@violet-map/render/mesher/full';
import { blockTint } from '@violet-map/render/colors';
import { computeColumnLight } from '@violet-map/render/light';
import { ModelBaker } from '@violet-map/render/model';
import { AIR, ChunkColumn } from '@violet-map/core/domain';
import { textureAnimationData } from '../src/atlas';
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

// Retain the original in-memory comparison without fetching any scene files.
function syntheticScene() {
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

  return {
    blocks,
    sections,
    materials,
    orient(angle) {
      camera.position.set(32 + 110 * Math.sin(angle), 67, 32 + 110 * Math.cos(angle));
      camera.lookAt(32, 22, 32);
    },
    edit(mode, toggle) {
      if (mode === 'brush' && toggle) {
        for (const [k, id] of windowCells) ids[k] ^= id;
      } else if (mode !== 'view' && toggle) ids[edit] ^= 1;
      return { view: [], patch, column, brush, full: sections }[mode];
    },
    mesh: (s) => meshSection(res, view, s.cx, s.sy, s.cz, true),
  };
}

// Match the resource-driven instance selection in worker/meshWorker.ts.
// This fixture retains block properties and entity yaw, but no arbitrary NBT.
function instance(definition, object, state) {
  if (!definition?.model) return;
  const values = state ? { ...state.properties, block: state.name } : {};
  for (const [key, variant] of Object.entries(definition.variants ?? {})) {
    if (
      !key ||
      key.split(',').every((pair) => {
        const [prop, expected] = pair.split('=');
        return prop && expected?.split('|').includes(String(values[prop] ?? ''));
      })
    ) {
      definition = { ...definition, ...variant };
      break;
    }
  }
  const { model, layer, offset, scale, rotationY, useEntityYaw, textureByBlock } = definition;
  if (!model) return;
  // meshSection samples light at integer block coordinates. Preserve entity
  // sub-block placement in the model offset so all samples address a cell.
  const [x, y, z] = object.position.map(Math.floor);
  const placement = object.position.map((n, i) => n - Math.floor(n) + (offset?.[i] ?? 0));
  const texture = (state && textureByBlock?.[state.name]) ?? definition.texture;
  return {
    model,
    x,
    y,
    z,
    offset: placement,
    state,
    scale,
    texture: texture || undefined,
    layer: layer === 'translucent' || layer === 'cutout' ? layer : 'opaque',
    rotationY:
      useEntityYaw && Number.isFinite(object.yaw)
        ? Math.round(object.yaw / 90) * 90
        : typeof rotationY === 'number'
          ? rotationY
          : (rotationY?.values[String(values[rotationY.property] ?? '')] ?? 0),
  };
}

async function loadFile(path, type) {
  const response = await fetch(path);
  if (!response.ok) throw Error(path + ' failed: HTTP ' + response.status);
  return response[type]();
}

// Keep a writable palette index per voxel and use the viewer's direct section
// fast path. The same section light buffers are read by both meshing and edits.
class SceneSection {
  constructor(column, sy, palette) {
    this.cx = column.x;
    this.cz = column.z;
    this.sy = sy;
    this.column = column;
    this.palette = palette;
    this.ids = new Uint16Array(4096);
    this.biomeIds = new Uint8Array(4096);
    this.skyLight = new Uint8Array(4096);
    this.blockLight = new Uint8Array(4096);
    this.instances = [];
    this.meshes = [];
  }
  blockIndex(x, y, z) {
    return this.ids[(y << 8) | (z << 4) | x];
  }
  block(x, y, z) {
    return this.palette[this.blockIndex(x, y, z)];
  }
}

class SceneColumn extends ChunkColumn {
  getSkyLight(x, y, z) {
    return y < this.minY ? 15 : super.getSkyLight(x, y, z);
  }
}

async function savedScene(relight) {
  const [data, buffer, bitmap] = await Promise.all([
    loadFile('/scene.json', 'json'),
    loadFile('/cells.bin', 'arrayBuffer'),
    loadFile('/atlas.png', 'blob').then((blob) =>
      createImageBitmap(blob, {
        premultiplyAlpha: 'none',
        colorSpaceConversion: 'none',
      }),
    ),
  ]);
  const { bundle, blockInfo, atlas, textureHasAlpha, palette, biomes, biomeNames, origin, size } = data;
  const [ox, oy, oz] = origin;
  const [sx, sy, sz] = size;
  if (size.some((n) => n <= 0 || n % 16) || origin.some((n) => n % 16) || buffer.byteLength !== sx * sy * sz * 4)
    throw Error('Invalid scene dimensions, alignment or cell count');
  const texture = new THREE.Texture(bitmap);
  texture.magFilter = texture.minFilter = THREE.NearestFilter;
  texture.flipY = texture.generateMipmaps = false;
  texture.needsUpdate = true;
  const animations = textureAnimationData(atlas);
  const materials = createMaterials(texture, shared, createTextureAnimationUniforms(animations));
  const defaultInfo = { occludes: false, emit: 0, filter: 0, layer: 'cutout', tint: 'none' };
  const colors = Object.fromEntries(biomeNames.map((name, i) => [name, biomes[i]]));
  const res = {
    baker: new ModelBaker(bundle),
    atlas,
    textureHasAlpha,
    textureAnimationIds: animations.ids,
    info: (id) => blockInfo[id] ?? defaultInfo,
    tint: (type, fixed, biome, state) => blockTint(type, fixed, biome, colors, state),
  };
  const cells = new Uint8Array(buffer);
  const sections = [];
  const columns = [];
  const [x0, y0, z0] = origin.map((n) => n / 16);
  const [nx, ny, nz] = size.map((n) => n / 16);
  const columnAt = (x, z) =>
    x >= x0 && x < x0 + nx && z >= z0 && z < z0 + nz ? columns[(x - x0) * nz + (z - z0)] : undefined;
  const local = (x, y, z) => ((y & 15) << 8) | ((z & 15) << 4) | (x & 15);
  let blocks = 0;
  for (let cx = x0; cx < x0 + nx; cx++) {
    for (let cz = z0; cz < z0 + nz; cz++) {
      const col = new SceneColumn(cx, cz);
      columns.push(col);
      col.minSectionY = y0;
      col.maxSectionY = y0 + ny - 1;
      for (let level = y0; level < y0 + ny; level++) {
        const s = new SceneSection(col, level, palette);
        col.sections.set(level, s);
        s.order = sections.length;
        sections.push(s);
        const start = cx * 16 - ox + sx * (cz * 16 - oz + sz * (level * 16 - oy));
        let i = 0;
        for (let y = 0; y < 16; y++) {
          for (let z = 0; z < 16; z++) {
            let p = 4 * (start + sx * (z + sz * y));
            for (let x = 0; x < 16; x++, i++, p += 4) {
              const id = cells[p] | (cells[p + 1] << 8);
              if (id >= palette.length || cells[p + 2] >= biomeNames.length) throw Error('Invalid cell palette index');
              s.ids[i] = id;
              if (id) blocks++;
              s.biomeIds[i] = cells[p + 2];
              s.skyLight[i] = cells[p + 3] >> 4;
              s.blockLight[i] = cells[p + 3] & 15;
            }
          }
        }
      }
    }
  }
  for (const col of columns) {
    const view = new ChunkNeighborhood(col.x - 1, col.z - 1);
    for (let dx = -1; dx <= 1; dx++)
      for (let dz = -1; dz <= 1; dz++) {
        const neighbor = columnAt(col.x + dx, col.z + dz);
        if (neighbor) view.set(neighbor);
      }
    // The input stores one biome per cell, including at section boundaries.
    view.getBiome = (x, y, z) => biomeNames[view.columnAtWorld(x, z)?.section(y)?.biomeIds[local(x, y, z)] ?? 0];
    col.view = view;
    if (relight) computeColumnLight(col, res.info, true);
  }
  if (!relight) {
    for (const [cx, cz, writeSky, writeBlock] of data.missingLight ?? []) {
      computeColumnLight(columnAt(cx, cz), res.info, true, { writeSky, writeBlock });
    }
  }
  for (const kind of ['blockEntities', 'entities']) {
    for (const object of data[kind] ?? []) {
      const [x, y, z] = object.position.map(Math.floor);
      const section = columnAt(x >> 4, z >> 4)?.section(y);
      if (!section) continue;
      const state = kind === 'blockEntities' ? palette[section.ids[local(x, y, z)]] : undefined;
      const entry = instance(bundle.renderers?.[kind]?.[object.id], object, state);
      if (entry) section.instances.push(entry);
    }
  }
  const prepareEdits = (changes = []) =>
    changes.map(([x, y, z, target]) => {
      const section = columnAt(x >> 4, z >> 4)?.section(y);
      if (!section || !palette[target]) throw Error('Invalid scene edit');
      const i = local(x, y, z);
      return { x, y, z, section, i, target, initial: section.ids[i] };
    });
  const patch = prepareEdits(data.patch);
  const brush = prepareEdits(data.brush);
  // AO, culling, and vertex lighting read one cell beyond the section.
  function mark(dirty, x, y, z, allY = false) {
    const minY = allY ? y0 : Math.max(y0, (y - 1) >> 4);
    const maxY = allY ? y0 + ny - 1 : Math.min(y0 + ny - 1, (y + 1) >> 4);
    for (let cx = (x - 1) >> 4; cx <= (x + 1) >> 4; cx++)
      for (let cz = (z - 1) >> 4; cz <= (z + 1) >> 4; cz++) {
        const col = columnAt(cx, cz);
        if (col) for (let level = minY; level <= maxY; level++) dirty.add(col.sections.get(level));
      }
  }

  function updateLight(col, dirty) {
    // computeColumnLight replaces the channel arrays, so retaining just the
    // previous references gives us an exact diff without copying the column.
    const before = Array.from(col.sections.values(), (s) => [s, s.skyLight, s.blockLight]);
    computeColumnLight(col, res.info, true);
    for (const [s, sky, block] of before) {
      for (let i = 0; i < 4096; i++) {
        if (sky[i] === s.skyLight[i] && block[i] === s.blockLight[i]) continue;
        mark(dirty, s.cx * 16 + (i & 15), s.sy * 16 + (i >> 8), s.cz * 16 + ((i >> 4) & 15));
      }
    }
  }

  function edit(mode, toggle) {
    if (mode === 'view') return [];
    const dirty = new Set();
    const changed = new Set();
    for (const { x, y, z, section, i, initial, target } of mode === 'brush' ? brush : patch) {
      if (toggle) {
        section.ids[i] = section.ids[i] === target ? initial : target;
        if (relight) changed.add(section.column);
      }
      if (mode !== 'full') mark(dirty, x, y, z, mode === 'column');
    }
    for (const col of changed) {
      if (mode === 'full') computeColumnLight(col, res.info, true);
      else updateLight(col, dirty);
    }
    return mode === 'full' ? sections : Array.from(dirty);
  }
  const { eye, target, fov } = data.camera;
  camera.fov = fov;
  camera.updateProjectionMatrix();
  return {
    blocks,
    materials,
    sections,
    edit,
    orient(angle) {
      const sin = Math.sin(angle - 0.6),
        cos = Math.cos(angle - 0.6);
      const x = eye[0] - target[0],
        z = eye[2] - target[2];
      camera.position.set(target[0] + x * cos + z * sin, eye[1], target[2] + z * cos - x * sin);
      camera.lookAt(...target);
    },
    mesh(s) {
      const objects = s.instances.length
        ? s.instances.filter(({ state, x, y, z }) => !state || state === palette[s.ids[local(x, y, z)]])
        : s.instances;
      return meshSection(res, s.column.view, s.cx, s.sy, s.cz, true, objects);
    },
  };
}

function startProbe({ blocks, sections, materials, edit, orient, mesh }) {
  const initMs = performance.now() - start;

  function replaceGeometry(s, result) {
    for (const m of s.meshes) {
      scene.remove(m);
      m.geometry.dispose();
    }
    s.meshes.length = 0;
    s.visibility = result.visibility;
    for (const [layer, b] of Object.entries(result.layers)) {
      const g = new THREE.BufferGeometry();
      g.setAttribute('position', new THREE.BufferAttribute(b.positions, 3, true));
      if (b.uvs) g.setAttribute('uv', new THREE.BufferAttribute(b.uvs, 2, !b.atlasRects));
      if (b.atlasRects) g.setAttribute('atlasRect', new THREE.BufferAttribute(b.atlasRects, 4, true));
      if (b.animations) g.setAttribute('animationId', new THREE.BufferAttribute(b.animations, 1, false));
      g.setAttribute('tintColor', new THREE.BufferAttribute(b.colors, 3, true));
      g.setAttribute('lightData', new THREE.BufferAttribute(b.lights, 2, true));
      g.setIndex(new THREE.BufferAttribute(b.indices, 1));
      const m = new THREE.Mesh(g, materials[layer]);
      // Keep submission order stable when replacing selected sections. Equal
      // depths and half-float sums may otherwise change a few pixels on undo.
      m.renderOrder = s.order ?? 0;
      m.name = layer;
      m.position.set(s.cx * 16, s.sy * 16, s.cz * 16);
      m.frustumCulled = false;
      s.meshes.push(m);
      scene.add(m);
    }
  }

  function run(mode, angle = 0.6, toggle = true, encode = true) {
    const t0 = performance.now();
    orient(angle);
    const dirty = edit(mode, toggle);
    const built = dirty.map(mesh);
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
      dirty: dirty.length,
      times: { mesh: t1 - t0, install: t2 - t1, submit: t3 - t2, readEncode: t4 - t3, total: t4 - t0 },
      output,
    };
  }

  const first = run('full', 0.6, false);
  const layerTriangles = {};
  let triangles = 0;
  for (const m of scene.children) {
    const count = m.geometry.index.count / 3;
    triangles += count;
    layerTriangles[m.name] = (layerTriangles[m.name] ?? 0) + count;
  }
  const visibilitySum = sections.reduce((sum, s) => sum + s.visibility, 0);
  const objects = sections.reduce((sum, s) => sum + (s.instances?.length ?? 0), 0);
  window.probe = {
    run,
    first,
    stats: {
      blocks,
      triangles,
      layerTriangles,
      visibilitySum,
      sections: sections.length,
      objects,
      meshes: scene.children.length,
      gpu,
      initMs,
      oit: oit.diagnosticSnapshot(),
    },
  };
}

const query = new URLSearchParams(location.search);

window.ready = (async () => {
  startProbe(query.has('scene') ? await savedScene(query.has('relight')) : syntheticScene());
})();
