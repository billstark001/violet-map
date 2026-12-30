import {
  TOP_MAP_MISSING_HEIGHT,
  TOP_MAP_TILE_BLOCKS,
  topMapEdge,
  topMapWallSteps,
  type TopMapWallLayer,
} from '@violet-map/core/formats/top-map';
import type { TopMapBakeOptions, TopMapColumn } from './topMapBake.js';

export type SampleWalls = (column: TopMapColumn, requests: Int16Array) => Uint8Array;

const size = TOP_MAP_TILE_BLOCKS;
const directions = [
  [0, -1],
  [0, 1],
  [-1, 0],
  [1, 0],
] as const;

/** Match the browser's normal (unmasked) mesh heights at each stored step. */
function surface(heights: Int16Array, stride: number, step: number) {
  const width = size / step;
  const levels = new Int16Array(width * width);
  for (let z = 0; z < size; z += step) {
    for (let x = 0; x < size; x += step) {
      let sum = 0,
        count = 0;
      for (let j = z; j < z + step; j += stride) {
        for (let i = x; i < x + step; i += stride) {
          const y = heights[Math.floor(j / stride) * (size / stride) + Math.floor(i / stride)];
          if (y === TOP_MAP_MISSING_HEIGHT) continue;
          sum += y;
          count++;
        }
      }
      levels[(z / step) * width + x / step] = count ? Math.round(sum / count) : TOP_MAP_MISSING_HEIGHT;
    }
  }
  const edges = 2 * width * (width - 1);
  const layer: TopMapWallLayer = {
    step,
    present: new Uint8Array(Math.ceil(edges / 8)),
    colors: new Uint8Array(2 * edges),
  };
  return { width, levels, layer };
}

/** After height reduction, revisit only columns owning a real step. Exterior
 * skirts are synthetic and never consult a neighboring region. */
export function bakeWalls(
  entries: ReadonlyMap<string, TopMapColumn>,
  region: { rx: number; rz: number },
  opts: TopMapBakeOptions,
  heights: Int16Array,
  exact: Int16Array,
  sample: SampleWalls,
) {
  const grids = topMapWallSteps(opts.sampleStride).map((step) => surface(heights, opts.sampleStride, step));
  for (const column of entries.values()) {
    const x0 = (column.cx - region.rx * 32) * 16,
      z0 = (column.cz - region.rz * 32) * 16;
    if (x0 < 0 || z0 < 0 || x0 >= size || z0 >= size) continue;
    const requests: number[] = [];
    const targets: { layer: TopMapWallLayer; edge: number }[] = [];
    for (const { width, levels, layer } of grids) {
      const { step } = layer;
      for (let z = z0; z < z0 + 16; z += step) {
        for (let x = x0; x < x0 + 16; x += step) {
          const cx = x / step,
            cz = z / step;
          const h = levels[cz * width + cx];
          if (h === TOP_MAP_MISSING_HEIGHT) continue;
          for (let dir = 0; dir < 4; dir++) {
            const [dx, dz] = directions[dir];
            const nx = cx + dx,
              nz = cz + dz;
            if (nx < 0 || nz < 0 || nx >= width || nz >= width) continue;
            const n = levels[nz * width + nx];
            if (n === TOP_MAP_MISSING_HEIGHT || (opts.approach === 'top' ? h <= n : h >= n)) continue;
            const edge = topMapEdge(width, Math.min(cx, nx), Math.min(cz, nz), dx !== 0);
            targets.push({ layer, edge });
            requests.push(x - x0, z - z0, step, dir, Math.min(h, n), Math.max(h, n));
            // The Rust sampler needs the exact neighbor boundary when this
            // wall lies at a chunk seam. These are from the first pass.
            for (let i = 0; i < 8; i++) {
              const px = x + (dx === 0 ? i : dx < 0 ? -1 : step);
              const pz = z + (dz === 0 ? i : dz < 0 ? -1 : step);
              requests.push(i < step ? exact[pz * size + px] : TOP_MAP_MISSING_HEIGHT);
            }
          }
        }
      }
    }
    if (!targets.length) continue;
    const result = sample(column, Int16Array.from(requests));
    if (result.byteLength !== targets.length * 3) throw new Error('invalid top-map wall sample length');
    for (const [i, { layer, edge }] of targets.entries()) {
      if (!result[i * 3]) continue;
      layer.present[edge >> 3] |= 1 << (edge & 7);
      layer.colors[edge * 2] = result[i * 3 + 1];
      layer.colors[edge * 2 + 1] = result[i * 3 + 2];
    }
  }
  return grids.map((grid) => grid.layer);
}
