import { encode } from '@msgpack/msgpack';
import { bakeWalls, type SampleWalls } from './topMapWalls.js';
import {
  TOP_MAP_MISSING_HEIGHT,
  TOP_MAP_SCHEMA,
  TOP_MAP_WALL_SCHEMA,
  TOP_MAP_TILE_BLOCKS,
  type TopMapApproach,
} from '@violet-map/core/formats/top-map';

export interface TopMapBakeOptions {
  wallColors?: boolean;
  dim: string;
  sampleStride: number;
  colorStride: number;
  lightStride: number;
  approach: TopMapApproach;
  hasSkyLight: boolean;
}

export interface TopMapColumn {
  cx: number;
  cz: number;
  data: Uint8Array;
}

function shouldReplaceHeight(current: number, next: number, approach: TopMapApproach): boolean {
  if (current <= TOP_MAP_MISSING_HEIGHT) return true;
  return approach === 'top' ? next > current : next < current;
}

function bytesOf(values: Int16Array | Uint8Array): Uint8Array {
  return new Uint8Array(values.buffer, values.byteOffset, values.byteLength);
}

/** Pack 16x16 column samples in X-fastest order. Each sample consists of an
 * int16le height, RGBA bytes and sky/block light. Keep the renderer optional. */
export function generateTopMapTile(
  entries: ReadonlyMap<string, TopMapColumn>,
  region: { rx: number; rz: number },
  opts: TopMapBakeOptions,
  sampleColumn: (column: TopMapColumn) => Uint8Array,
  sampleWalls?: SampleWalls,
): Uint8Array | null {
  if (opts.wallColors && !sampleWalls) throw new Error('missing top-map wall sampler');
  const exact = opts.wallColors ? new Int16Array(TOP_MAP_TILE_BLOCKS ** 2).fill(TOP_MAP_MISSING_HEIGHT) : null;
  const samples = TOP_MAP_TILE_BLOCKS / opts.sampleStride;
  const colorSamples = TOP_MAP_TILE_BLOCKS / opts.colorStride;
  const lightSamples = TOP_MAP_TILE_BLOCKS / opts.lightStride;
  const heights = new Int16Array(samples * samples);
  const colorHeights = new Int16Array(colorSamples * colorSamples);
  const lightHeights = new Int16Array(lightSamples * lightSamples);
  const colors = new Uint8Array(colorSamples * colorSamples * 4);
  const lights = new Uint8Array(lightSamples * lightSamples * 2);
  heights.fill(TOP_MAP_MISSING_HEIGHT);
  colorHeights.fill(TOP_MAP_MISSING_HEIGHT);
  lightHeights.fill(TOP_MAP_MISSING_HEIGHT);
  let minY = Infinity;
  let maxY = -Infinity;
  let chunks = 0;

  for (const entry of entries.values()) {
    chunks++;
    const chunkLocalX = (entry.cx - region.rx * 32) * 16;
    const chunkLocalZ = (entry.cz - region.rz * 32) * 16;
    const data = sampleColumn(entry);
    if (data.byteLength !== 16 * 16 * 8) throw new Error('invalid top-map column sample length');
    const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
    for (let z = 0; z < 16; z++) {
      for (let x = 0; x < 16; x++) {
        const tileX = chunkLocalX + x;
        const tileZ = chunkLocalZ + z;
        if (tileX < 0 || tileX >= TOP_MAP_TILE_BLOCKS || tileZ < 0 || tileZ >= TOP_MAP_TILE_BLOCKS) continue;
        const offset = (z * 16 + x) * 8;
        const y = view.getInt16(offset, true);
        if (y === TOP_MAP_MISSING_HEIGHT) continue;
        if (exact) exact[tileZ * TOP_MAP_TILE_BLOCKS + tileX] = y;
        const sampleX = Math.floor(tileX / opts.sampleStride);
        const sampleZ = Math.floor(tileZ / opts.sampleStride);
        const i = sampleZ * samples + sampleX;
        if (shouldReplaceHeight(heights[i], y, opts.approach)) heights[i] = y;
        const colorX = Math.floor(tileX / opts.colorStride);
        const colorZ = Math.floor(tileZ / opts.colorStride);
        const colorIndex = colorZ * colorSamples + colorX;
        if (shouldReplaceHeight(colorHeights[colorIndex], y, opts.approach)) {
          colorHeights[colorIndex] = y;
          for (let c = 0; c < 4; c++) colors[colorIndex * 4 + c] = data[offset + 2 + c];
        }
        const lightX = Math.floor(tileX / opts.lightStride);
        const lightZ = Math.floor(tileZ / opts.lightStride);
        const lightIndex = lightZ * lightSamples + lightX;
        if (shouldReplaceHeight(lightHeights[lightIndex], y, opts.approach)) {
          lightHeights[lightIndex] = y;
          lights[lightIndex * 2] = opts.hasSkyLight ? data[offset + 6] : 0;
          lights[lightIndex * 2 + 1] = data[offset + 7];
        }
      }
    }
  }

  for (const y of heights) {
    if (y <= -32768) continue;
    minY = Math.min(minY, y);
    maxY = Math.max(maxY, y);
  }
  if (!Number.isFinite(minY)) return null;

  const payload = {
    schema: exact ? TOP_MAP_WALL_SCHEMA : TOP_MAP_SCHEMA,
    kind: 'topmap-region',
    dimension: opts.dim,
    approach: opts.approach,
    region: { x: region.rx, z: region.rz },
    origin: { x: region.rx * TOP_MAP_TILE_BLOCKS, z: region.rz * TOP_MAP_TILE_BLOCKS },
    size: { blocks: TOP_MAP_TILE_BLOCKS, samples, colorSamples, lightSamples },
    sampleStride: opts.sampleStride,
    colorStride: opts.colorStride,
    lightStride: opts.lightStride,
    chunks,
    minY: Number.isFinite(minY) ? minY : 0,
    maxY: Number.isFinite(maxY) ? maxY : 0,
    heightEncoding: 'int16le',
    colorEncoding: 'rgba8888',
    lightEncoding: 'sky-block-u4',
    heights: bytesOf(heights),
    colors,
    lights,
    ...(exact && sampleWalls
      ? { wallEncoding: 'rgb565le', walls: bakeWalls(entries, region, opts, heights, exact, sampleWalls) }
      : {}),
  };

  return encode(payload);
}
