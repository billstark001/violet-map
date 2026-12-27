import { Display } from '../src/render/display';
import { PerspectiveCamera, OrthographicCamera, type ActiveCamera } from '../src/render/camera';
import { OVERLAY_RENDER_LIMITS } from '../src/render/overlayLimits';
import { OVERLAY_ADMISSION_LIMITS } from '../src/scheduling/overlayPolicy';
import { OVERLAY_RESOURCE_LIMITS } from '../src/resources/overlayLimits';
import { OverlayScene } from '../src/render/overlayScene';
import { OverlayRuntime, overlayTransport } from '../src/runtime/overlayRuntime';
import { createOverlayMediaLoader } from '../src/runtime/overlayMediaLoader';
import { decodeOverlayMedia } from '../src/render/overlayMedia';
import { resourceDownloader } from '../src/resources/download';
import { resourceCache } from '../src/resources/resourceCache';
import { initializeRuntime } from '../src/runtime';

const query = new URLSearchParams(location.search);

await initializeRuntime({ fallbackApi: query.get('api')! });

const canvas = document.createElement('canvas');

canvas.width = 800;

canvas.height = 600;

document.body.append(canvas);

const display = await Display.open(canvas, {
  width: 2,
  height: 1,
  pixels: new Uint8Array([255, 255, 255, 255, 40, 100, 255, 128]),
  table: new Float32Array(4),
});

display.frame.ambient = [1, 1, 1];

display.frame.clear = [16 / 255, 16 / 255, 16 / 255];

const topTexture = display.terrain.texture(1, 1, new Uint8Array([255, 255, 255, 255]));
const overlayScene = new OverlayScene(display, createOverlayMediaLoader(decodeOverlayMedia));
const manager = new OverlayRuntime(overlayScene, overlayTransport);
const limits = { ...OVERLAY_RENDER_LIMITS, ...OVERLAY_ADMISSION_LIMITS, ...OVERLAY_RESOURCE_LIMITS };
const perspective = new PerspectiveCamera(50, 4 / 3, 0.1, 2000),
  orthographic = new OrthographicCamera(-80, 80, 60, -60, 0.1, 2000);
let camera: ActiveCamera = orthographic,
  topView = true,
  sky: 'normal' | 'nether' | 'end' = 'normal',
  dayFactor = 1;
let cpu: number[] = [],
  intervals: number[] = [],
  lastFrame = 0;
let profiling = false;

type Point = [number, number, number];

const terrain: number[] = [],
  blocks: number[] = [],
  liquids: number[] = [];

function remove(ids: number[]) {
  for (const id of ids) display.terrain.remove(id);
  ids.length = 0;
}

// The production vertex format stores normalized positions relative to a
// 16-block section or top-map tile. Keep each synthetic quad inside a section.
function quad(
  ids: number[],
  layer: 'opaque' | 'lod' | 'top' | 'translucent',
  origin: Point,
  vertices: Point[],
  rgb: Point,
) {
  const side = layer === 'top' ? 512 : layer === 'lod' ? 16 : 18;
  const scale = [side, side === 18 ? 18 : 4096, side],
    offset = side === 18 ? [-1, -1, -1] : [0, -2048, 0];
  const positions = new Uint16Array(
    vertices.flatMap((point) => point.map((v, i) => Math.round(((v - offset[i]) * 65535) / scale[i]))),
  );
  ids.push(
    display.terrain.upload(
      layer,
      {
        positions,
        uvs: new Uint16Array(8).fill(layer === 'translucent' ? 49151 : 16384),
        colors: new Uint8Array([...rgb, ...rgb, ...rgb, ...rgb]),
        lights: new Uint8Array(8).fill(255),
        indices: new Uint16Array([0, 2, 1, 0, 3, 2]),
      },
      ...origin,
      layer === 'top' ? topTexture : undefined,
    ),
  );
}

function plane(
  ids: number[],
  layer: 'opaque' | 'lod' | 'top' | 'translucent',
  x0: number,
  x1: number,
  z0: number,
  z1: number,
  y: number,
  color: Point,
) {
  for (let x = x0; x < x1; x += 16)
    for (let z = z0; z < z1; z += 16) {
      const w = Math.min(16, x1 - x),
        d = Math.min(16, z1 - z);
      quad(
        ids,
        layer,
        [x, y, z],
        [
          [0, 0, 0],
          [w, 0, 0],
          [w, 0, d],
          [0, 0, d],
        ],
        color,
      );
    }
}

function surface(mode: 'online' | 'lod' | 'topmap' | 'mixed' | 'none') {
  remove(terrain);
  if (mode === 'none') return;
  for (let i = 0; i < 3; i++) {
    const kind = mode === 'mixed' ? (['online', 'lod', 'topmap'] as const)[i] : mode;
    const x = -60 + i * 40;
    plane(
      terrain,
      kind === 'online' ? 'opaque' : kind === 'lod' ? 'lod' : 'top',
      x,
      x + 40,
      -40,
      40,
      i * 12,
      [64, 64, 64],
    );
  }
}

function setCamera(
  mode: 'player' | 'topPerspective' | 'topOrthographic',
  position: [number, number, number] = [0, 150, 0],
  target: [number, number, number] = [0, 0, 0],
) {
  topView = mode !== 'player';
  camera = mode === 'topOrthographic' ? orthographic : perspective;
  camera.position.set(...position);
  camera.lookAt(...target);
}

function draw() {
  const start = performance.now();
  if (profiling) {
    if (lastFrame) intervals.push(start - lastFrame);
    lastFrame = start;
  }
  manager.tick(performance.now());
  overlayScene.render({
    camera,
    topView,
    width: 800,
    height: 600,
    now: performance.now(),
    dayFactor,
    sky,
    ambient: 0.18,
    surfaceMaxY: 384,
  });
  display.draw(camera);
  if (profiling) cpu.push(performance.now() - start);
}

const readback = document.createElement('canvas');

readback.width = readback.height = 1;

const ctx = readback.getContext('2d', { willReadFrequently: true })!;

function pixel([a, b, c]: Point) {
  draw();
  const m = camera.viewProjection();
  const axis = (i: number) => a * m[i] + b * m[i + 4] + c * m[i + 8] + m[i + 12];
  const x = Math.floor((1 + axis(0) / axis(3)) * 400),
    y = Math.floor((1 - axis(1) / axis(3)) * 300);
  ctx.drawImage(canvas, x, y, 1, 1, 0, 0, 1, 1);
  return Array.from(ctx.getImageData(0, 0, 1, 1).data);
}

function block(visible: boolean) {
  remove(blocks);
  if (!visible) return;
  for (const y of [0, 12])
    quad(
      blocks,
      'opaque',
      [-4, y, 21.5],
      [
        [0, 0, 0],
        [0, 12, 0],
        [8, 12, 0],
        [8, 0, 0],
      ],
      [0, 255, 0],
    );
}

function water(visible: boolean) {
  remove(liquids);
  if (visible) plane(liquids, 'translucent', -25, 25, -25, 25, 8, [255, 255, 255]);
}

const memory = () => JSON.parse(display.gpu.overlay_memory()) as { textures: number; geometries: number };

surface('mixed');

setCamera('topOrthographic');

let animation = 0;

function animate() {
  draw();
  animation = requestAnimationFrame(animate);
}

animate();

const harness = {
  clearDownloads() {
    resourceDownloader.clear();
    return resourceCache.clear();
  },
  set: (mapId: string | null, dimension = 'overworld', enabled = true) => manager.configure(mapId, dimension, enabled),
  refresh: () => manager.refresh(),
  camera: setCamera,
  surface,
  block,
  water,
  pixel,
  lighting: (mode: 'normal' | 'nether' | 'end', day: number) => {
    sky = mode;
    dayFactor = day;
  },
  status: () => manager.diagnosticSnapshot(),
  memory,
  limits: () => limits,
  benchmark: async () => {
    cpu = [];
    intervals = [];
    lastFrame = 0;
    profiling = true;
    const checkpoints = [];
    let peakHeap = 0,
      peakMedia = 0,
      peakMask = 0,
      peakActive = 0,
      peakCurvePoints = 0;
    try {
      for (let frame = 0; frame < 180; frame++) {
        if (frame < 60) setCamera('topOrthographic', [-20 + (frame * 2) / 3, 150, 0], [-20 + (frame * 2) / 3, 0, 0]);
        else if (frame < 120)
          setCamera('topPerspective', [20 - ((frame - 60) * 2) / 3, 150, 0], [20 - ((frame - 60) * 2) / 3, 0, 0]);
        else if (frame < 140) setCamera('topOrthographic', [100000, 150, 100000], [100000, 0, 100000]);
        else setCamera('topOrthographic', [0, 150, 0], [0, 0, 0]);
        await new Promise(requestAnimationFrame);
        const status = manager.diagnosticSnapshot();
        peakMedia = Math.max(peakMedia, status.resourceBytes);
        peakMask = Math.max(peakMask, status.maskBytes);
        peakActive = Math.max(peakActive, status.active);
        peakCurvePoints = Math.max(peakCurvePoints, status.curvePoints);
        peakHeap = Math.max(
          peakHeap,
          (performance as Performance & { memory?: { usedJSHeapSize: number } }).memory?.usedJSHeapSize ?? 0,
        );
        if ([59, 119, 139, 179].includes(frame)) checkpoints.push({ frame, status, memory: memory() });
      }
    } finally {
      profiling = false;
    }
    const summarize = (values: number[]) => {
      const sorted = values.slice().sort((a, b) => a - b);
      return {
        median: sorted[Math.floor(sorted.length / 2)],
        p95: sorted[Math.floor(sorted.length * 0.95)],
        max: sorted.at(-1),
      };
    };
    return {
      cpuMs: summarize(cpu),
      frameMs: summarize(intervals),
      heapBytes: peakHeap,
      peakMedia,
      peakMask,
      peakActive,
      peakCurvePoints,
      checkpoints,
      gpu: manager.diagnosticSnapshot(),
      memory: memory(),
    };
  },
  objects: () => overlayScene.objects(),
  dispose: () => {
    cancelAnimationFrame(animation);
    manager.dispose();
    remove(terrain);
    remove(blocks);
    remove(liquids);
    display.terrain.removeTexture(topTexture);
    display.dispose();
  },
};

export type OverlayHarness = typeof harness;

declare global {
  interface Window {
    overlayHarness: OverlayHarness;
  }
}

window.overlayHarness = harness;
