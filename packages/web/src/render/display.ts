import type { MeshBuffers, RenderLayer } from '@violet-renderer/data/mesh';
import init, { MapRenderer } from '@violet-renderer/wasm/display';
import type { ActiveCamera } from './camera';
import type { BuiltAtlas } from '../atlas';
import type { SkyTextureImages } from '../runtime/skyTextures';

type Layer = RenderLayer | 'lod' | 'top';

export interface TerrainDisplay {
  upload(layer: Layer, mesh: MeshBuffers, x: number, y: number, z: number, texture?: number): number;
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

let initialized: ReturnType<typeof init> | undefined;

async function prepareDisplay() {
  if (!isSecureContext) throw new Error('WebGPU requires HTTPS or localhost. Open this map over a secure connection.');
  if (!('gpu' in navigator) || !navigator.gpu)
    throw new Error(
      'WebGPU is unavailable. Use a WebGPU browser with hardware acceleration and an up-to-date graphics driver.',
    );
  initialized ??= init().catch((error) => {
    initialized = undefined;
    throw error;
  });
  await initialized;
}

export class Display implements TerrainDisplay {
  private next = 1;
  private disposed = false;
  private stats: Partial<TransparencyDiagnosticSnapshot> = {};
  readonly adapter: string;
  readonly frame = {
    skyDarken: 1,
    ambient: 0.18,
    ticks: 0,
    envFogDensity: 0,
    fogColor: [0, 0, 0] as Rgb,
    fogNear: 1e7,
    envFogColor: [0, 0, 0] as Rgb,
    fogFar: 2e7,
    sky: [0, 0, 0] as Rgb,
    skyVisible: false,
    horizon: [0, 0, 0] as Rgb,
    dayFactor: 1,
    timeOfDay: 0,
    clear: [0, 0, 0] as Rgb,
  };
  private constructor(
    readonly canvas: HTMLCanvasElement,
    readonly gpu: MapRenderer,
  ) {
    this.adapter = gpu.info();
  }
  static async open(
    canvas: HTMLCanvasElement,
    atlas?: DisplayAtlas,
    options: { mipmaps?: boolean; high?: boolean; atomic?: boolean } = {},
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
    return new Display(canvas, gpu);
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
      canvas.getContext('2d')!.drawImage(image, 0, 0);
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
  texture(width: number, height: number, rgba: Uint8Array) {
    const id = this.next++;
    this.gpu.texture(id, width, height, rgba);
    return id;
  }
  removeTexture(id: number) {
    this.gpu.remove_texture(id);
  }
  upload(layer: Layer, mesh: MeshBuffers, x: number, y: number, z: number, texture?: number) {
    const id = this.next++;
    const { positions, colors, lights, uvs, atlasRects, animations, indices } = mesh;
    this.gpu.upload(
      id,
      layer,
      x,
      y,
      z,
      positions,
      colors,
      lights,
      uvs,
      atlasRects,
      animations,
      indices instanceof Uint32Array ? indices : new Uint32Array(indices),
      texture,
    );
    return id;
  }
  visible(id: number, value: boolean) {
    this.gpu.visible(id, value);
  }
  remove(id: number) {
    this.gpu.remove(id);
  }
  draw(camera: ActiveCamera) {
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
          f.skyDarken,
          f.ambient,
          f.ticks,
          f.envFogDensity,
          ...f.fogColor,
          f.fogNear,
          ...f.envFogColor,
          f.fogFar,
          ...f.sky,
          Number(f.skyVisible),
          ...f.horizon,
          f.dayFactor,
          ...f.clear,
          1,
        ]),
      ),
    );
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
