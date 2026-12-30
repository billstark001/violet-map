import { PerspectiveCamera, OrthographicCamera, type ActiveCamera } from '../src/render/camera';
import { Display } from '../src/render/display';
import { TopMapScene } from '../src/render/topMapScene';
import { atlas, createTransparencyWorld, type Batch } from './transparency-world';
import { transparencyGlb } from './transparency-glb';
import type { PreparedTopMapTile, TopMapTilePayload } from '@violet-map/core/formats/top-map';

type Projection = 'orthographic' | 'perspective';

type TestCase = 'single' | 'layers' | 'crossing' | 'occluded' | 'foreground' | 'special';

let display: Display;
let camera: ActiveCamera;
const batches: { id: number; batch: Batch; order: number }[] = [];
const readback = document.createElement('canvas').getContext('2d', { willReadFrequently: true })!;

async function open(atomic = false) {
  const canvas = document.createElement('canvas');
  canvas.width = 640;
  canvas.height = 480;
  document.body.replaceChildren(canvas);
  display = await Display.open(canvas, atlas, { atomic });
  display.frame.ambient = [1, 1, 1];
  display.frame.clear = [0, 0, 0];
}

function clear() {
  for (const { id } of batches) display.terrain.remove(id);
  batches.length = 0;
}

function begin(projection: Projection, world = false) {
  clear();
  display.resize(world ? 960 : 640, world ? 720 : 480);
  const scale = world ? 6 : 1;
  camera =
    projection === 'perspective'
      ? new PerspectiveCamera(45, 4 / 3, 0.1, 2000)
      : new OrthographicCamera(-4 * scale, 4 * scale, 3 * scale, -3 * scale, 0.1, 2000);
  if (world) {
    camera.position.set(42, 28, 44);
    camera.lookAt(16, 3, 16);
  } else {
    camera.position.set(0, 0, 10);
    camera.lookAt(0, 0, 0);
  }
}

function upload(batch: Batch, order = batches.length) {
  const id = display.terrain.upload(batch.layer, batch.mesh, ...batch.origin);
  batches.push({ id, batch, order });
  return id;
}

// Construct a terrain-format quad using the same local position and normalized
// UV encoding as ColumnRenderer. Texel coordinates are in atlas pixel units.
function plane(
  color: number,
  z: number,
  {
    tilt = 0,
    layer = 'translucent',
    u = 4.5,
    right = u,
    x = 0,
    y = 0,
    width = 5,
    height = 4,
    light = [255, 255],
  }: {
    tilt?: number;
    layer?: Batch['layer'];
    u?: number;
    right?: number;
    x?: number;
    y?: number;
    width?: number;
    height?: number;
    light?: [number, number];
  } = {},
) {
  const positions: number[] = [],
    uvs: number[] = [],
    colors: number[] = [];
  for (const [sx, sy] of [
    [-1, -1],
    [1, -1],
    [1, 1],
    [-1, 1],
  ]) {
    const dx = (sx * width) / 2;
    for (const v of [Math.cos(tilt) * dx, (sy * height) / 2, -Math.sin(tilt) * dx]) {
      positions.push(Math.round(((v + 9) * 65535) / 18));
    }
    uvs.push(Math.round(((sx < 0 ? u : right) * 65535) / atlas.width), 32768);
    colors.push(color >> 16, (color >> 8) & 255, color & 255);
  }
  return upload({
    layer,
    origin: [x - 8, y - 8, z - 8],
    mesh: {
      positions: Uint16Array.from(positions),
      uvs: Uint16Array.from(uvs),
      colors: Uint8Array.from(colors),
      lights: Uint8Array.from([...light, ...light, ...light, ...light]),
      indices: Uint16Array.of(0, 1, 2, 0, 2, 3),
      bounds: { min: [0, 0, 0], max: [16, 16, 16] },
    },
  });
}

// A WebGPU canvas presents at the frame boundary. Copy it synchronously in
// the same task as draw, before yielding to Playwright or a browser repaint.
function image() {
  display.draw(camera);
  const { canvas } = display;
  if (readback.canvas.width !== canvas.width) readback.canvas.width = canvas.width;
  if (readback.canvas.height !== canvas.height) readback.canvas.height = canvas.height;
  readback.drawImage(canvas, 0, 0);
  return readback.getImageData(0, 0, canvas.width, canvas.height).data;
}

function pixel(data: Uint8ClampedArray, x = display.canvas.width / 2, y = display.canvas.height / 2) {
  const i = (Math.floor(y) * display.canvas.width + Math.floor(x)) * 4;
  return [...data.subarray(i, i + 4)];
}

function compare(before: Uint8ClampedArray, after: Uint8ClampedArray) {
  let maxDifference = 0,
    changed = 0;
  for (let i = 0; i < before.length; i++) {
    const difference = Math.abs(before[i] - after[i]);
    maxDifference = Math.max(maxDifference, difference);
    if (difference > 1) changed++;
  }
  return { maxDifference, changed };
}

function memory() {
  const { residentBatches, textures, materials } = display.diagnosticSnapshot();
  const overlay: { textures: number; geometries: number } = JSON.parse(display.gpu.overlay_memory());
  return { residentBatches, textures, materials, overlay };
}

function setup(kind: TestCase, projection: Projection = 'orthographic') {
  begin(projection);
  if (kind === 'single') plane(0xff0000, 1);
  if (kind === 'special') plane(0xff0000, 1, { layer: 'specialTranslucent' });
  if (kind === 'layers' || kind === 'occluded' || kind === 'foreground') {
    plane(0xff0000, 1);
    plane(0x0000ff, -1);
  }
  if (kind === 'crossing') {
    plane(0xff0000, 0, { tilt: 0.7 });
    plane(0x0000ff, 0, { tilt: -0.7 });
  }
  if (kind === 'occluded') plane(0x00ff00, 2, { layer: 'opaque', u: 6.5 });
  if (kind === 'foreground') plane(0x00ff00, 2);
  const data = image();
  return { center: pixel(data), left: pixel(data, 220), right: pixel(data, 420), status: display.diagnosticSnapshot() };
}

const harness = {
  setup,
  environment() {
    const frame = display.frame;
    const original = { ...frame };
    begin('orthographic');
    plane(0xffffff, 0, { layer: 'opaque', u: 6.5, light: [0, 0] });
    frame.ambient = [10 / 255, 10 / 255, 10 / 255];
    const cave = pixel(image());
    frame.ambient = [48 / 255, 40 / 255, 33 / 255];
    const nether = pixel(image());
    frame.envFogNear = 0;
    frame.envFogFar = 20;
    frame.fogColor = [0, 0, 1];
    const halfFog = pixel(image());
    frame.fogNear = 0;
    frame.fogFar = 5;
    const distanceFog = pixel(image());
    Object.assign(frame, original);
    begin('orthographic');
    plane(0xffffff, 0, { layer: 'opaque', u: 6.5, light: [255, 0] });
    frame.skyLight = [(122 * 0.24) / 255, (122 * 0.24) / 255, 0.24];
    frame.ambient = [10 / 255, 10 / 255, 10 / 255];
    const midnight = pixel(image());
    Object.assign(frame, original);
    return { cave, nether, halfFog, distanceFog, midnight };
  },
  negativeDepth() {
    begin('orthographic');
    camera.near = -2000;
    camera.far = 3000;
    camera.position.z = -10;
    plane(0xff0000, 1);
    plane(0x0000ff, -1);
    return pixel(image());
  },
  async sky() {
    begin('perspective');
    const source = document.createElement('canvas');
    source.width = 16;
    source.height = 8;
    const ctx = source.getContext('2d')!;
    ctx.fillStyle = '#ff0000';
    ctx.fillRect(0, 0, 16, 8);
    const sun = new Image();
    sun.src = source.toDataURL();
    ctx.fillStyle = '#00ff00';
    ctx.fillRect(0, 0, 4, 4);
    const moon = new Image();
    moon.src = source.toDataURL();
    await Promise.all([sun.decode(), moon.decode()]);
    const names = display.setSky({
      sun: { image: sun, id: 'sun', layout: 'single' },
      moon: { image: moon, id: 'atlas', layout: 'moon-sheet' },
    });
    display.frame.skyVisible = true;
    camera.position.set(29999984.375, 40, -29999984.25);
    camera.lookAt(camera.position.x, 41, camera.position.z - 0.25);
    const day = pixel(image());
    display.frame.timeOfDay = 0.5;
    display.frame.dayFactor = 0;
    camera.lookAt(camera.position.x, 41, camera.position.z + 0.25);
    const night = pixel(image());
    display.frame.skyVisible = false;
    display.frame.timeOfDay = 0;
    display.frame.dayFactor = 1;
    return { names, day, night, hidden: pixel(image()) };
  },
  world(projection: Projection = 'perspective') {
    begin(projection, true);
    const { batches: terrain, blocks, chunks, triangles } = createTransparencyWorld();
    for (const batch of terrain) upload(batch);
    plane(0x20ff60, 16, { x: 16, y: 5, width: 20, height: 9, tilt: Math.PI / 4 });
    const data = image();
    let nonBlack = 0;
    for (let i = 0; i < data.length; i += 4) if (data[i] || data[i + 1] || data[i + 2]) nonBlack++;
    return { blocks, chunks, triangles, nonBlack, status: display.diagnosticSnapshot() };
  },
  reorder() {
    const before = image();
    const saved = batches.slice();
    clear();
    // Reverse both upload order and triangle order within each draw. Keep
    // winding intact so the same fragments enter the transparency passes.
    for (const { batch, order } of saved.slice().reverse()) {
      const { indices } = batch.mesh;
      const reversed = indices.slice();
      for (let i = 0; i < indices.length; i += 3) {
        const source = indices.length - 3 - i;
        for (let j = 0; j < 3; j++) reversed[i + j] = indices[source + j];
      }
      upload({ ...batch, mesh: { ...batch.mesh, indices: reversed } }, order);
    }
    return {
      ...compare(before, image()),
      beforeOrder: saved.map((b) => b.order),
      afterOrder: batches.map((b) => b.order),
    };
  },
  benchmark(frames = 12) {
    const values = [];
    for (let i = 0; i < frames; i++) {
      const start = performance.now();
      display.draw(camera);
      values.push(performance.now() - start);
    }
    values.sort((a, b) => a - b);
    return {
      cpuMedianMs: values[Math.floor(frames / 2)],
      cpuP95Ms: values[Math.floor(frames * 0.95)],
      status: display.diagnosticSnapshot(),
    };
  },
  edges() {
    begin('perspective');
    plane(0xff0000, 3, { u: 7.5 });
    const solid = plane(0x00ff00, 1, { u: 6.5 });
    plane(0x0000ff, -1);
    const opaque = pixel(image());
    display.terrain.visible(solid, false);
    const hidden = pixel(image());
    plane(0xff0000, 1);
    return { opaque, hidden, dynamic: pixel(image()) };
  },
  textured() {
    begin('orthographic');
    plane(0xff0000, 1, { u: 6, right: 4 });
    const alpha = image();
    clear();
    plane(0x00ff00, 1, { layer: 'cutout', u: 5, right: 7 });
    plane(0x0000ff, -1);
    const cutout = image();
    const sides = (data: Uint8ClampedArray) => ({ left: pixel(data, 220), right: pixel(data, 420) });
    return { alpha: sides(alpha), cutout: sides(cutout) };
  },
  coveredRange() {
    begin('perspective');
    plane(0xff0000, 2);
    plane(0x00ff00, 1, { u: 6.5 });
    plane(0x0000ff, -1000);
    return pixel(image());
  },
  glb() {
    begin('perspective');
    display.draw(camera);
    const before = memory();
    const gpu = display.gpu;
    const asset = JSON.parse(gpu.overlay_upload(new Uint8Array(transparencyGlb()), []));
    try {
      const item = gpu.overlay_instance(
        asset.id,
        0,
        JSON.stringify({
          position: [0, 0, 0],
          rotation: [0, 0, 0],
          scale: [1, 1, 1],
          placement: 'model',
          lighting: 'label',
        }),
      );
      try {
        const center = pixel(image());
        const status = display.diagnosticSnapshot();
        plane(0x0000ff, -1);
        const layered = pixel(image());
        return { center, status, layered, before };
      } finally {
        gpu.overlay_remove(item);
      }
    } finally {
      gpu.overlay_release(asset.id);
    }
  },
  empty() {
    clear();
    const center = pixel(image());
    return { center, memory: memory() };
  },
  invalidUpload() {
    begin('orthographic');
    plane(0x336699, 1, { layer: 'opaque', u: 6.5 });
    const original = image();
    const before = memory();
    const { batch } = batches[0];
    function reject(mesh: Batch['mesh']) {
      try {
        display.terrain.upload(batch.layer, mesh, ...batch.origin);
        return '';
      } catch (cause) {
        return String(cause);
      }
    }
    const error = reject({ ...batch.mesh, colors: new Uint8Array() });
    // Correct winding and sequence, but the plane has only four vertices.
    const quads = reject({ ...batch.mesh, indices: Uint16Array.of(0, 2, 1, 0, 3, 2, 4, 6, 5, 4, 7, 6) });
    const triangle = reject({ ...batch.mesh, indices: Uint32Array.of(0, 1, 65538) });
    const after = image();
    return { error, quads, triangle, center: pixel(after), ...compare(original, after), before, after: memory() };
  },
  lod() {
    begin('orthographic');
    // A distant chunk uses tile-local XZ and the wider LOD height encoding.
    const x = 1_000_000,
      z = -2_000_000;
    camera.position.set(x + 8, 90, z + 8);
    camera.lookAt(x + 8, 10, z + 8);
    const positions = [];
    for (const [dx, dz] of [
      [0, 0],
      [16, 0],
      [16, 16],
      [0, 16],
    ]) {
      positions.push((dx / 16) * 65535, Math.round((2058 / 4096) * 65535), (dz / 16) * 65535);
    }
    const id = display.terrain.upload(
      'lod',
      {
        positions: Uint16Array.from(positions),
        colors: Uint8Array.from([16, 128, 224, 16, 128, 224, 16, 128, 224, 16, 128, 224]),
        lights: new Uint8Array(8).fill(255),
        indices: Uint16Array.of(0, 2, 1, 0, 3, 2),
      },
      x,
      0,
      z,
    );
    try {
      return pixel(image());
    } finally {
      display.terrain.remove(id);
    }
  },
  culling() {
    begin('orthographic');
    const handles = [];
    for (let i = 0; i < 64; i++) handles.push(plane(i === 0 ? 0x00ff00 : 0xff0000, 0, { x: i * 32 }));
    const frames = [];
    for (const index of [0, 1, 0]) {
      camera.position.x = index * 32;
      const actual = image();
      const status = display.diagnosticSnapshot();
      handles.forEach((id, i) => display.terrain.visible(id, i === index));
      const reference = image();
      handles.forEach((id) => display.terrain.visible(id, true));
      frames.push({ center: pixel(actual), status, ...compare(reference, actual) });
    }
    return frames;
  },
  resize(width: number, height: number) {
    display.resize(width, height);
    display.draw(camera);
    return display.diagnosticSnapshot();
  },
  memory,
  topMapOwnership() {
    begin('orthographic');
    camera = new OrthographicCamera(-40, 40, 30, -30, 0.1, 200);
    camera.position.set(32, 90, 32);
    camera.lookAt(32, 10, 32);
    display.draw(camera);
    const before = memory();
    const colors = new Uint8Array(64 * 64 * 4);
    for (let i = 0; i < colors.length; i += 4) colors.set([32, 224, 64, 255], i);
    const data: PreparedTopMapTile = {
      payload: {
        size: { blocks: 512, samples: 64, colorSamples: 64, lightSamples: 64 },
        origin: { x: 0, z: 0 },
        sampleStride: 8,
        colorStride: 8,
        lightStride: 8,
        minY: 0,
        approach: 'top',
      } as TopMapTilePayload,
      heights: new Int16Array(64 * 64).fill(10),
      colors,
      lights: new Uint8Array(64 * 64 * 2).fill(15),
    };
    const cycles = [];
    for (let cycle = 0; cycle < 3; cycle++) {
      const top = new TopMapScene(display.terrain);
      top.setEnabled(true);
      top.add('tile', data);
      const frames = [];
      const mask = new Uint8Array(128);
      mask[12] = 8; // touch four patches while leaving the center sample intact
      for (const step of [8, 4, 2, 2, 8]) {
        const covered = frames.length === 3;
        top.update('tile', step, covered ? 'corner' : '', covered ? mask : undefined);
        frames.push({ step, center: pixel(image()), memory: memory() });
      }
      top.setWanted(new Set());
      const hidden = pixel(image());
      top.setWanted(new Set(['tile']));
      const restored = pixel(image());
      top.dispose();
      top.dispose();
      display.draw(camera);
      cycles.push({ frames, hidden, restored, after: memory() });
    }
    return { before, cycles };
  },
  async reopenAtomic() {
    const original = setup('layers');
    await display.gpu.wait();
    clear();
    // Force loss of this fixture's device, then open a fresh canvas through
    // the atomic fallback even when float blending is available.
    const context = display.canvas.getContext('webgpu') as unknown as {
      getConfiguration(): { device: { destroy(): void; lost: Promise<{ reason: string }> } };
    };
    const { device } = context.getConfiguration();
    device.destroy();
    const { reason } = await device.lost;
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
    const lost = display.diagnosticSnapshot().contextLost;
    let error = '';
    try {
      display.draw(camera);
    } catch (cause) {
      error = String(cause);
    }
    display.dispose();
    await open(true);
    const restored = setup('layers');
    return { original, reason, lost, error, restored };
  },
  dispose() {
    clear();
    display.draw(camera);
    const before = memory();
    display.dispose();
    display.dispose();
    return { before, released: display.diagnosticSnapshot().contextLost };
  },
};

declare global {
  interface Window {
    transparencyHarness: typeof harness;
    transparencyError?: string;
  }
}

try {
  await open();
  window.transparencyHarness = harness;
} catch (error) {
  window.transparencyError = String(error);
}
