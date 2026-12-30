import { TOP_MAP_MISSING_HEIGHT, type PreparedTopMapTile } from '@violet-map/core/formats/top-map';
import { CHUNK_SIZE_BLOCKS } from './worldGeometry';

export interface SurfaceDetail {
  readonly complete?: boolean;
  readonly minY: number;
  readonly maxY: number;
  readonly complexity: number;
}

// Inspect consecutive pixels on a few lines in both directions. Sampling
// every nth pixel instead would skip narrow roads between sample points.
function contrastAlong(colors: Uint8Array, offset: number, delta: number, count: number) {
  let contrast = 0;
  for (let i = 1; i < count; i++) {
    const previous = offset;
    offset += delta;
    if (!colors[previous + 3] || !colors[offset + 3]) continue;
    const difference =
      Math.abs(colors[offset] - colors[previous]) +
      Math.abs(colors[offset + 1] - colors[previous + 1]) +
      Math.abs(colors[offset + 2] - colors[previous + 2]);
    // Ignore small tint changes. A mean channel change of 48 is a full edge.
    contrast += Math.min(1, Math.max(0, (difference - 48) / 96));
  }
  return contrast;
}

/** Local block coordinates of the chunk's northwest corner. Bounds
 * describe available surface samples, not a guarantee about underground geometry. */
export function sampleSurfaceDetail(tile: PreparedTopMapTile, x: number, z: number): SurfaceDetail | null {
  const {
    sampleStride,
    colorStride,
    size: { samples, colorSamples },
  } = tile.payload;
  const last = CHUNK_SIZE_BLOCKS - 1;
  const x0 = Math.min(samples - 1, Math.floor(x / sampleStride));
  const z0 = Math.min(samples - 1, Math.floor(z / sampleStride));
  const x1 = Math.min(samples - 1, Math.floor((x + last) / sampleStride));
  const z1 = Math.min(samples - 1, Math.floor((z + last) / sampleStride));
  let complete = true;
  let minY = Infinity;
  let maxY = -Infinity;
  for (let row = z0; row <= z1; row++) {
    for (let col = x0; col <= x1; col++) {
      const y = tile.heights[row * samples + col];
      if (y === TOP_MAP_MISSING_HEIGHT) {
        complete = false;
        continue;
      }
      minY = Math.min(minY, y);
      maxY = Math.max(maxY, y);
    }
  }
  if (minY === Infinity) return null;
  // One chunk of relief saturates the hint. Flat terrain can still earn
  // half the score with a pair of strong edges crossing the chunk.
  const relief = (maxY - minY) / CHUNK_SIZE_BLOCKS;
  if (relief >= 1) return { minY, maxY, complete, complexity: 1 };
  const left = Math.min(colorSamples - 1, Math.floor(x / colorStride));
  const top = Math.min(colorSamples - 1, Math.floor(z / colorStride));
  const width = Math.min(colorSamples - 1, Math.floor((x + last) / colorStride)) - left + 1;
  const height = Math.min(colorSamples - 1, Math.floor((z + last) / colorStride)) - top + 1;
  const lines = Math.min(3, width, height);
  let edges = 0;
  for (let i = 0; i < lines; i++) {
    const fraction = (i + 0.5) / lines;
    const row = top + Math.floor(height * fraction);
    const col = left + Math.floor(width * fraction);
    edges += contrastAlong(tile.colors, (row * colorSamples + left) * 4, 4, width);
    edges += contrastAlong(tile.colors, (top * colorSamples + col) * 4, colorSamples * 4, height);
  }
  return { minY, maxY, complete, complexity: Math.min(1, relief + 0.5 * Math.min(1, edges / (2 * lines))) };
}
