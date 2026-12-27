import { type AtlasIndex, type TextureAlphaMap } from '@violet-map/core/assets';
import type { TextureAverages } from '@violet-map/core/contracts';
import { ResourceError } from '@violet-map/core/resources';
import { fetchTexture, fetchTextureAtlas } from './api';
import { loadBrowserImage } from './browserImage';
import { resourceDownloader } from './resources/download';

export interface BuiltAtlas {
  canvas: HTMLCanvasElement;
  index: AtlasIndex;
  avgColors: TextureAverages;
  hasAlpha: TextureAlphaMap;
  animations: TextureAnimationData;
}

/** Same storage layout as the Rust atlas. Entry zero means a static sprite. */
export interface TextureAnimationData {
  ids: Record<string, number>;
  table: Float32Array;
}

const MAX_ANIMATION_TABLE_ENTRIES = 65535;
const MAX_ANIMATION_FRAME_TICKS = 255;

/** Keep the worker sprite IDs stable and cap total animation memory. */
export function textureAnimationData(index: AtlasIndex): TextureAnimationData {
  const ids: Record<string, number> = {};
  const sequences: { id: string; frames: { u0: number; v0: number; u1: number; v1: number }[] }[] = [];
  let remainingFrames = MAX_ANIMATION_TABLE_ENTRIES;
  for (const [id, rect] of Object.entries(index).sort(([a], [b]) => a.localeCompare(b))) {
    const animation = rect.animation;
    if (!animation || animation.frames.length < 2) continue;
    const expanded: { u0: number; v0: number; u1: number; v1: number }[] = [];
    for (let i = 0; i < animation.frames.length && expanded.length < remainingFrames; i++) {
      const time = Math.max(1, Math.min(MAX_ANIMATION_FRAME_TICKS, Math.floor(animation.times[i] ?? 1)));
      for (let tick = 0; tick < time && expanded.length < remainingFrames; tick++) expanded.push(animation.frames[i]);
    }
    if (expanded.length > 1 && sequences.length < MAX_ANIMATION_TABLE_ENTRIES) {
      sequences.push({ id, frames: expanded });
      remainingFrames -= expanded.length;
    }
    if (remainingFrames < 2) break;
  }
  let start = sequences.length + 1;
  const table = new Float32Array((start + MAX_ANIMATION_TABLE_ENTRIES - remainingFrames) * 4);
  sequences.forEach((sequence, i) => {
    ids[sequence.id] = i + 1;
    table.set([start, sequence.frames.length], (i + 1) * 4);
    for (const { u0, v0, u1, v1 } of sequence.frames) table.set([u0, v0, u1, v1], 4 * start++);
  });
  return { ids, table };
}

export async function resourceImage(
  reference: import('@violet-map/core/resources').ResourceRef,
  signal?: AbortSignal,
): Promise<HTMLImageElement> {
  const bytes = await resourceDownloader.download(reference, signal);
  const url = URL.createObjectURL(new Blob([bytes], { type: reference.artifact.mediaType }));
  try {
    return await loadBrowserImage(url, signal);
  } finally {
    URL.revokeObjectURL(url);
  }
}

export async function loadTextureImage(id: string, signal?: AbortSignal): Promise<HTMLImageElement | null> {
  const reference = await fetchTexture(id, signal);
  return reference ? resourceImage(reference, signal) : null;
}

export async function buildAtlas(ids: string[], signal?: AbortSignal): Promise<BuiltAtlas> {
  const manifest = await fetchTextureAtlas(ids, signal);
  const image = await resourceImage(manifest.image, signal);
  if (image.naturalWidth !== manifest.width || image.naturalHeight !== manifest.height)
    throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'atlas image dimensions differ from the manifest');
  const canvas = document.createElement('canvas');
  canvas.width = manifest.width;
  canvas.height = manifest.height;
  const context = canvas.getContext('2d', { willReadFrequently: true });
  if (!context) throw new Error('atlas canvas is unavailable');
  context.imageSmoothingEnabled = false;
  context.drawImage(image, 0, 0);
  return {
    canvas,
    index: manifest.index,
    avgColors: manifest.avgColors,
    hasAlpha: manifest.hasAlpha,
    animations: textureAnimationData(manifest.index),
  };
}

/** 载入原版 colormap（256×256 RGBA）。 */
export async function loadColormap(id: string, signal?: AbortSignal): Promise<Uint8Array | null> {
  const image = await loadTextureImage(id, signal);
  if (!image) return null;
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 256;
  const context = canvas.getContext('2d', { willReadFrequently: true });
  if (!context) throw new Error('colormap canvas is unavailable');
  context.drawImage(image, 0, 0, 256, 256);
  return new Uint8Array(context.getImageData(0, 0, 256, 256).data.buffer);
}
