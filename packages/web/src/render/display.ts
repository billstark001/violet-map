import type { MeshBuffers, RenderLayer } from '@violet-renderer/data/mesh';
import init, { MapRenderer } from '@violet-renderer/wasm/display';
import type { ActiveCamera } from './camera';
import type { BuiltAtlas } from '../atlas';
import type { SkyTextureImages } from '../runtime/skyTextures';

type Layer = RenderLayer | 'lod' | 'top';

export interface TerrainDisplay {
  upload(layer: Layer, mesh: MeshBuffers, x: number, y: number, z: number, texture?: number, lodStep?: number): number;
  visible(id: number, value: boolean): void;
  remove(id: number): void;
  texture(width: number, height: number, rgba: Uint8Array): number;
  removeTexture(id: number): void;
}

export type Rgb = [number, number, number];

interface DisplayAtlas {
  width: number;
  height: number;
  pixels: Uint8Array;
  table: Float32Array;
}

export interface TransparencyDiagnosticSnapshot {
  algorithm: 'depth-binned';
  bins: number;
  width: number;
  height: number;
  bufferBytes: number;
  materials: number;
  transparentDraws: number;
  contextLost: boolean;
  atomicBounds: boolean;
  triangles: number;
  passTriangles: number;
  batches: number;
  residentBatches: number;
  textures: number;
  adapter: string;
}

function readPixels(canvas: HTMLCanvasElement) {
  const ctx = canvas.getContext('2d');
  if (!ctx) throw new Error('Cannot read texture pixels');
  return new Uint8Array(ctx.getImageData(0, 0, canvas.width, canvas.height).data.buffer);
}

function displayAtlas(atlas: BuiltAtlas): DisplayAtlas {
  return {
    width: atlas.canvas.width,
    height: atlas.canvas.height,
    pixels: readPixels(atlas.canvas),
    table: atlas.animations.table,
  };
}

export function skyFrame(width: number, height: number, layout: 'single' | 'moon-sheet') {
  return layout === 'single' ? [width, height] : [Math.floor(width / 4), Math.floor(height / 2)];
}

export async function prepareDisplay() {
  if (!isSecureContext) throw new Error('WebGPU requires HTTPS or localhost. Open this map over a secure connection.');
  if (!('gpu' in navigator) || !navigator.gpu)
    throw new Error(
      'WebGPU is unavailable. Use a WebGPU browser with hardware acceleration and an up-to-date graphics driver.',
    );
  // wasm-bindgen shares the in-flight instance and clears it on failure.
  await init();
}

type TerrainDevice = Pick<MapRenderer, 'upload' | 'visible' | 'remove' | 'texture' | 'remove_texture'>;

/** The scheduler can finish its initial meshes while WebGPU is opening.
 * IDs stay stable. Only live layers and their final visibility reach the GPU. */
export class TerrainBuffers implements TerrainDisplay {
  private next = 1;
  private device?: TerrainDevice;
  private readonly queued = new Map<number, { args: Parameters<TerrainDisplay['upload']>; visible: boolean }>();
  onRejectedColumn?: (cx: number, cz: number, error: unknown) => void;

  attach(device: TerrainDevice) {
    if (this.device) throw new Error('terrain already attached');
    this.device = device;
    for (const [id, { args, visible }] of this.queued) {
      try {
        this.write(device, id, ...args);
        if (!visible) device.visible(id, false);
      } catch (error) {
        // Cached meshes first reach Rust validation here. Discard every
        // layer in the failed column, including those still in this queue.
        if (!this.onRejectedColumn) throw error;
        const [, , x, , z] = args;
        this.onRejectedColumn(x / 16, z / 16, error);
      }
    }
    this.onRejectedColumn = undefined;
    this.queued.clear();
  }
  private write(
    device: TerrainDevice,
    id: number,
    layer: Layer,
    mesh: MeshBuffers,
    x: number,
    y: number,
    z: number,
    texture?: number,
    lodStep?: number,
  ) {
    const { positions, colors, lights, uvs, atlasRects, animations, indices } = mesh;
    device.upload(
      id,
      layer === 'lod' && lodStep ? `lod${lodStep}` : layer,
      x,
      y,
      z,
      positions,
      colors,
      lights,
      uvs,
      atlasRects,
      animations,
      indices,
      texture,
    );
  }
  upload(layer: Layer, mesh: MeshBuffers, x: number, y: number, z: number, texture?: number, lodStep?: number) {
    const id = this.next++;
    if (this.device) this.write(this.device, id, layer, mesh, x, y, z, texture, lodStep);
    else this.queued.set(id, { args: [layer, mesh, x, y, z, texture, lodStep], visible: true });
    return id;
  }
  visible(id: number, value: boolean) {
    if (this.device) this.device.visible(id, value);
    else {
      const pending = this.queued.get(id);
      if (pending) pending.visible = value;
    }
  }
  remove(id: number) {
    if (this.queued.size) this.queued.delete(id);
    this.device?.remove(id);
  }
  texture(width: number, height: number, rgba: Uint8Array) {
    if (!this.device) throw new Error('top map requires an attached device');
    const id = this.next++;
    this.device.texture(id, width, height, rgba);
    return id;
  }
  removeTexture(id: number) {
    this.device?.remove_texture(id);
  }
}

export class Display {
  private disposed = false;
  private stats: Partial<TransparencyDiagnosticSnapshot> = {};
  readonly adapter: string;
  readonly frame = {
    skyLight: [1, 1, 1] as Rgb,
    ambient: [0, 0, 0] as Rgb,
    blockTint: [1, 1, 1] as Rgb,
    brightness: 0.5,
    ticks: 0,
    debugSources: false,
    horizon: [0, 0, 0] as Rgb,
    terrainRadius: 0,
    envFogNear: 0,
    envFogFar: 0,
    fogColor: [0, 0, 0] as Rgb,
    fogNear: 0,
    fogFar: 0,
    sky: [0, 0, 0] as Rgb,
    skyVisible: false,
    dayFactor: 1,
    timeOfDay: 0,
    clear: [0, 0, 0] as Rgb,
  };
  private constructor(
    readonly canvas: HTMLCanvasElement,
    readonly gpu: MapRenderer,
    readonly terrain: TerrainBuffers,
  ) {
    this.adapter = gpu.info();
    terrain.attach(gpu);
  }
  static async open(
    canvas: HTMLCanvasElement,
    atlas?: DisplayAtlas,
    options: { mipmaps?: boolean; high?: boolean; atomic?: boolean; terrain?: TerrainBuffers } = {},
  ) {
    await prepareDisplay();
    const { width, height, pixels, table } = atlas ?? {
      width: 1,
      height: 1,
      pixels: new Uint8Array(4).fill(255),
      table: new Float32Array(4),
    };
    const gpu = await MapRenderer.open(
      canvas,
      width,
      height,
      pixels,
      table,
      options.mipmaps ?? false,
      options.high ?? true,
      options.atomic ?? false,
    );
    try {
      return new Display(canvas, gpu, options.terrain ?? new TerrainBuffers());
    } catch (error) {
      gpu.free();
      throw error;
    }
  }

  setAtlas(atlas: BuiltAtlas) {
    const { width, height, pixels, table } = displayAtlas(atlas);
    this.gpu.set_atlas(width, height, pixels, table);
  }
  setSky(sources: SkyTextureImages) {
    for (const kind of ['sun', 'moon'] as const) {
      const source = sources[kind];
      if (!source) continue;
      const { image, layout } = source;
      const canvas = document.createElement('canvas');
      [canvas.width, canvas.height] = skyFrame(image.width, image.height, layout);
      canvas.getContext('2d', { willReadFrequently: true })!.drawImage(image, 0, 0);
      this.gpu.celestial(kind === 'moon', canvas.width, canvas.height, readPixels(canvas));
    }
    return { sun: sources.sun?.id ?? null, moon: sources.moon?.id ?? null };
  }
  resize(width: number, height: number) {
    const w = Math.max(1, Math.floor(width)),
      h = Math.max(1, Math.floor(height));
    if (this.canvas.width === w && this.canvas.height === h) return;
    this.gpu.resize(w, h);
  }
  measureQueue = false;
  private waiting = false;
  private lastSample = -Infinity;
  private readonly timings = { samples: 0, submitMs: 0, completionMs: 0 };

  timingSnapshot() {
    return { ...this.timings, debugSources: this.frame.debugSources };
  }

  draw(camera: ActiveCamera) {
    const start = this.measureQueue ? performance.now() : 0;
    const { x, y, z } = camera.position,
      f = this.frame;
    this.stats = JSON.parse(
      this.gpu.draw(
        new Float32Array(camera.projection()),
        new Float32Array(camera.relativeView()),
        new Float32Array([
          x,
          y,
          z,
          f.timeOfDay,
          f.ticks,
          f.brightness,
          f.envFogNear,
          f.envFogFar,
          ...f.fogColor,
          f.fogNear,
          ...f.ambient,
          f.fogFar,
          ...f.sky,
          Number(f.skyVisible),
          ...f.horizon,
          f.dayFactor,
          ...f.clear,
          1,
          ...f.skyLight,
          Number(f.debugSources),
          ...f.blockTint,
          f.terrainRadius,
        ]),
      ),
    );
    // Sample the queue fence only on request. Never block the next draw.
    if (this.measureQueue && !this.waiting && start - this.lastSample >= 250) {
      const submitMs = performance.now() - start;
      this.lastSample = start;
      this.waiting = true;
      void this.gpu
        .wait()
        .then(
          () => {
            this.timings.samples++;
            this.timings.submitMs += submitMs;
            this.timings.completionMs += performance.now() - start;
          },
          () => {},
        )
        .finally(() => {
          this.waiting = false;
        });
    }
  }
  diagnosticSnapshot(): TransparencyDiagnosticSnapshot {
    return {
      width: 0,
      height: 0,
      materials: 0,
      bufferBytes: 0,
      transparentDraws: 0,
      triangles: 0,
      batches: 0,
      residentBatches: 0,
      textures: 0,
      passTriangles: 0,
      atomicBounds: false,
      ...this.stats,
      algorithm: 'depth-binned',
      bins: 16,
      contextLost: this.disposed || this.gpu.lost(),
      adapter: this.adapter,
    };
  }
  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.gpu.free();
  }
}
