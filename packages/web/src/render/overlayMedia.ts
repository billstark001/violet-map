import type { MediaFeature, MediaVersion } from '@violet-map/core/overlays';
import { loadBrowserImage } from '../browserImage';
import type { DisposableOverlayResource } from '../resources/overlayPool';
import { OVERLAY_RESOURCE_LIMITS } from '../resources/overlayLimits';
import { OVERLAY_RENDER_LIMITS } from './overlayLimits';
import type { Display } from './display';

export type MediaDevice = Pick<Display['gpu'], 'overlay_upload' | 'overlay_instance' | 'overlay_release'>;

export type Raster = [number, number, Uint8Array];

export interface OverlayMediaResource extends DisposableOverlayResource {
  instantiate(feature: MediaFeature, order: number): number;
}

/** Every placement borrows the same GPU asset. Its pool lease outlives the
 * placement and releases the asset after the final instance is removed. */
export function modelResource(gpu: MediaDevice, glb: Uint8Array, images: Raster[]): OverlayMediaResource {
  const { id, bytes } = JSON.parse(gpu.overlay_upload(glb, images)) as { id: number; bytes: number };
  let disposed = false;
  return {
    bytes,
    instantiate(feature, order) {
      if (disposed) throw new Error('media resource disposed');
      return gpu.overlay_instance(id, order, JSON.stringify(feature));
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      gpu.overlay_release(id);
    },
  };
}

async function raster(
  blob: Blob,
  limit: number,
  signal: AbortSignal,
  budget: number,
  version?: MediaVersion,
): Promise<Raster> {
  const url = URL.createObjectURL(blob);
  try {
    const source = await loadBrowserImage(url, signal);
    signal.throwIfAborted();
    const w = version?.width ?? source.naturalWidth,
      h = version?.height ?? source.naturalHeight;
    if (!(w > 0 && h > 0)) throw new Error('invalid overlay image dimensions');
    const largest = Math.max(w, h);
    const scale = Math.min(limit / largest, version?.mediaType === 'image/svg+xml' ? Math.max(1, 1024 / largest) : 1);
    const width = Math.max(1, Math.round(w * scale)),
      height = Math.max(1, Math.round(h * scale));
    if (width * height * 4 > budget) throw new Error('overlay media budget exceeded');
    const canvas = document.createElement('canvas');
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext('2d');
    if (!context) throw new Error('image rasterization is unavailable');
    context.drawImage(source, 0, 0, width, height);
    const pixels = new Uint8Array(context.getImageData(0, 0, width, height).data.buffer);
    canvas.width = canvas.height = 0;
    return [width, height, pixels];
  } finally {
    URL.revokeObjectURL(url);
  }
}

export async function decodeOverlayMedia(
  buffer: ArrayBuffer,
  version: MediaVersion,
  signal: AbortSignal,
  maxTextureSize: number,
  gpu: MediaDevice,
): Promise<OverlayMediaResource> {
  signal.throwIfAborted();
  const limit = Math.min(OVERLAY_RENDER_LIMITS.mediaTexturePixels, maxTextureSize);
  const images: Raster[] = [];
  const model = version.mediaType === 'model/gltf-binary';
  let budget = OVERLAY_RESOURCE_LIMITS.mediaBytes;
  if (model) {
    const { embeddedImages } = await import('./overlay-gltf');
    signal.throwIfAborted();
    for (const blob of embeddedImages(buffer)) {
      const image = await raster(blob, limit, signal, budget);
      budget -= image[2].byteLength;
      images.push(image);
    }
  } else {
    images.push(await raster(new Blob([buffer], { type: version.mediaType }), limit, signal, budget, version));
  }
  signal.throwIfAborted();
  return modelResource(gpu, model ? new Uint8Array(buffer) : new Uint8Array(), images);
}
