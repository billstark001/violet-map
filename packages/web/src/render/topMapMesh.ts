import type { MeshBuffers } from '@violet-renderer/data/mesh';
import { TOP_MAP_MISSING_HEIGHT, type PreparedTopMapTile } from '@violet-map/core/formats/top-map';
import { Float32Writer, Uint32Writer } from './utils.js';

export const TOP_MAP_POSITION_SCALE = [512, 4096, 512] as const;
export const TOP_MAP_POSITION_OFFSET = [0, -2048, 0] as const;

export interface BuildTopMapMeshOptions {
  step: number;
  /** Step-aligned square in tile-local blocks. UVs and positions stay tile-local. */
  patch?: { x: number; z: number; size: number };
  onlineChunks?: ReadonlySet<string>;
  /** 32x32 local chunk occupancy bitmap (128 bytes), used to avoid allocating
   * thousands of coordinate strings while rebuilding an offline tile. */
  onlineChunkMask?: Uint8Array;
}

interface TopMapMeshBuilder {
  positions: Float32Writer;
  uvs: Float32Writer;
  colors: Float32Writer;
  lights: Float32Writer;
  indices: Uint32Writer;
  verts: number;
}

interface CellBuildResult {
  stride: number;
  cellHeights: Int16Array;
  cellStatus: Uint8Array;
  cellLights: Float32Array;
}

const CELL_STATUS_ABSENT = 0;
const CELL_STATUS_PRESENT = 1;
const CELL_STATUS_ONLINE_BOUNDARY = 2;
const FULL_TILE_CHUNKS = 32 * 32;
const EPS = 1e-4;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function clamp01(value: number): number {
  return clamp(value, 0, 1);
}

function packTopMapPositions(values: Float32Array) {
  const positions = new Uint16Array(values.length);
  const min: [number, number, number] = [Infinity, Infinity, Infinity];
  const max: [number, number, number] = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i < values.length; i += 3) {
    for (let axis = 0; axis < 3; axis++) {
      const v = values[i + axis];
      min[axis] = Math.min(min[axis], v);
      max[axis] = Math.max(max[axis], v);
      positions[i + axis] = Math.round(
        clamp01((v - TOP_MAP_POSITION_OFFSET[axis]) / TOP_MAP_POSITION_SCALE[axis]) * 65535,
      );
    }
  }
  return { positions, bounds: { min, max } };
}

function normalized<T extends Uint8Array | Uint16Array>(values: Float32Array, out: T): T {
  const max = out.BYTES_PER_ELEMENT === 1 ? 255 : 65535;
  for (let i = 0; i < values.length; i++) out[i] = Math.round(clamp01(values[i]) * max);
  return out;
}

function createBuilder(cells: number): TopMapMeshBuilder {
  const capacity = Math.min(cells, 1024);
  return {
    positions: new Float32Writer(capacity * 4 * 3),
    uvs: new Float32Writer(capacity * 4 * 2),
    colors: new Float32Writer(capacity * 4 * 3),
    lights: new Float32Writer(capacity * 4 * 2),
    indices: new Uint32Writer(capacity * 6),
    verts: 0,
  };
}

function buildBuffers(builder: TopMapMeshBuilder): MeshBuffers {
  const positions = builder.positions.view();
  const uvs = builder.uvs.view();
  const colors = builder.colors.view();
  const lights = builder.lights.view();
  const indices = builder.indices.view();
  return {
    ...packTopMapPositions(positions),
    uvs: normalized(uvs, new Uint16Array(uvs.length)),
    colors: normalized(colors, new Uint8Array(colors.length)),
    lights: normalized(lights, new Uint8Array(lights.length)),
    indices: builder.verts <= 65536 ? new Uint16Array(indices) : indices,
  };
}

function uvCoord(value: number, size: number): number {
  return clamp(value / size, 0, 1);
}

function addVertex(
  builder: TopMapMeshBuilder,
  size: number,
  x: number,
  y: number,
  z: number,
  shade: number,
  light: readonly [number, number],
) {
  builder.positions.push3(x, y, z);
  builder.uvs.push2(uvCoord(x, size), uvCoord(z, size));
  builder.colors.push3(shade, shade, shade);
  builder.lights.push2(light[0], light[1]);
  builder.verts++;
}

function addQuad(
  builder: TopMapMeshBuilder,
  size: number,
  verts: readonly [
    readonly [number, number, number],
    readonly [number, number, number],
    readonly [number, number, number],
    readonly [number, number, number],
  ],
  shade: number,
  light: readonly [number, number],
  flip = false,
) {
  const base = builder.verts;
  for (const [x, y, z] of verts) addVertex(builder, size, x, y, z, shade, light);
  if (flip) builder.indices.push6(base, base + 1, base + 2, base, base + 2, base + 3);
  else builder.indices.push6(base, base + 2, base + 1, base, base + 3, base + 2);
}

function addWall(
  builder: TopMapMeshBuilder,
  size: number,
  ax: number,
  az: number,
  bx: number,
  bz: number,
  topY: number,
  bottomY: number,
  shade: number,
  light: readonly [number, number],
) {
  if (topY <= bottomY + EPS) return;
  addQuad(
    builder,
    size,
    [
      [ax, topY, az],
      [bx, topY, bz],
      [bx, bottomY, bz],
      [ax, bottomY, az],
    ],
    shade,
    light,
  );
}

function sampleIndex(data: PreparedTopMapTile, x: number, z: number): number {
  const stride = data.payload.sampleStride;
  const samples = data.payload.size.samples;
  const sx = clamp(Math.floor(x / stride), 0, samples - 1);
  const sz = clamp(Math.floor(z / stride), 0, samples - 1);
  return sz * samples + sx;
}

function sampleHeight(data: PreparedTopMapTile, x: number, z: number): number {
  return data.heights[sampleIndex(data, x, z)];
}

function sampleLight(data: PreparedTopMapTile, x: number, z: number): [number, number] {
  const stride = data.payload.lightStride;
  const samples = data.payload.size.lightSamples;
  const sx = clamp(Math.floor(x / stride), 0, samples - 1);
  const sz = clamp(Math.floor(z / stride), 0, samples - 1);
  const offset = (sz * samples + sx) * 2;
  return [data.lights[offset] / 15, data.lights[offset + 1] / 15];
}

function chunkKeyForLocal(data: PreparedTopMapTile, x: number, z: number): string {
  const wx = data.payload.origin.x + x;
  const wz = data.payload.origin.z + z;
  return `${Math.floor(wx / 16)},${Math.floor(wz / 16)}`;
}

function buildCells(
  data: PreparedTopMapTile,
  step: number,
  startX: number,
  startZ: number,
  width: number,
  onlineChunks: ReadonlySet<string> | undefined,
  onlineChunkMask: Uint8Array | undefined,
): CellBuildResult {
  const size = data.payload.size.blocks;
  const cellCount = Math.ceil(size / step);
  // Walls and shading sample the next cell outside the patch. Leave the
  // halo absent only at the outer tile edge, never at internal seams.
  const stride = width + 2;
  const cellHeights = new Int16Array(stride * stride);
  const cellStatus = new Uint8Array(stride * stride);
  const cellLights = new Float32Array(stride * stride * 2);
  const bottomApproach = data.payload.approach === 'bottom';

  const isOnlineCell = (cx: number, cz: number): boolean => {
    if (cx < 0 || cz < 0 || cx >= cellCount || cz >= cellCount) return false;
    if (onlineChunkMask) {
      const chunkX = Math.floor((cx * step) / 16);
      const chunkZ = Math.floor((cz * step) / 16);
      const index = chunkZ * 32 + chunkX;
      return index >= 0 && index < FULL_TILE_CHUNKS && (onlineChunkMask[index >> 3] & (1 << (index & 7))) !== 0;
    }
    if (!onlineChunks) return false;
    return onlineChunks.has(chunkKeyForLocal(data, cx * step, cz * step));
  };

  const hasOfflineNeighbor = (cx: number, cz: number): boolean =>
    !isOnlineCell(cx - 1, cz) || !isOnlineCell(cx + 1, cz) || !isOnlineCell(cx, cz - 1) || !isOnlineCell(cx, cz + 1);

  const endX = Math.min(startX + width + 1, cellCount);
  const endZ = Math.min(startZ + width + 1, cellCount);
  for (let cz = Math.max(startZ - 1, 0); cz < endZ; cz++) {
    for (let cx = Math.max(startX - 1, 0); cx < endX; cx++) {
      const index = (cz - startZ + 1) * stride + (cx - startX + 1);
      const x0 = cx * step;
      const z0 = cz * step;
      const currentOnline = isOnlineCell(cx, cz);
      const onlineBoundaryCell =
        (onlineChunkMask !== undefined || onlineChunks !== undefined) && currentOnline && hasOfflineNeighbor(cx, cz);
      if (currentOnline && !onlineBoundaryCell) continue;

      const x1 = Math.min(size, x0 + step);
      const z1 = Math.min(size, z0 + step);
      let height = 0;
      let sampleCount = 0;
      let sky = 0;
      let block = 0;

      for (let z = z0; z < z1; z += data.payload.sampleStride) {
        for (let x = x0; x < x1; x += data.payload.sampleStride) {
          const h = sampleHeight(data, x, z);
          if (h <= TOP_MAP_MISSING_HEIGHT) continue;
          const light = sampleLight(data, x, z);
          sky += light[0];
          block += light[1];
          if (sampleCount === 0) {
            height = h;
          } else if (onlineBoundaryCell) {
            height = bottomApproach ? Math.max(height, h) : Math.min(height, h);
          } else {
            height += h;
          }
          sampleCount++;
        }
      }

      if (sampleCount > 0) {
        cellStatus[index] = onlineBoundaryCell ? CELL_STATUS_ONLINE_BOUNDARY : CELL_STATUS_PRESENT;
        cellHeights[index] = onlineBoundaryCell ? height : Math.round(height / sampleCount);
        cellLights[index * 2] = sky / sampleCount;
        cellLights[index * 2 + 1] = block / sampleCount;
      }
    }
  }

  return { stride, cellHeights, cellStatus, cellLights };
}

function topShade(north: number, south: number, west: number, east: number): number {
  return clamp(0.94 + (south - north) * 0.004 + (west - east) * 0.0025, 0.72, 1.08);
}

/**
 * Build a stepped terrain tile, omitting online chunks except seam cells.
 * The returned geometry is tile-local and null when no offline surface remains.
 */
export function buildTopMapMesh(data: PreparedTopMapTile, opts: BuildTopMapMeshOptions): MeshBuffers | null {
  const step = Math.max(1, Math.floor(opts.step));
  if (!Number.isFinite(step)) return null;
  const size = data.payload.size.blocks;
  const { patch } = opts;
  if (
    patch &&
    (patch.x < 0 ||
      patch.z < 0 ||
      patch.size <= 0 ||
      patch.x + patch.size > size ||
      patch.z + patch.size > size ||
      patch.x % step !== 0 ||
      patch.z % step !== 0 ||
      patch.size % step !== 0)
  )
    throw new RangeError('Top Map patch must be inside the tile and aligned to the mesh step');
  const cellCount = Math.ceil(size / step);
  const startX = patch ? patch.x / step : 0;
  const startZ = patch ? patch.z / step : 0;
  const width = patch ? patch.size / step : cellCount;
  const { stride, cellHeights, cellStatus, cellLights } = buildCells(
    data,
    step,
    startX,
    startZ,
    width,
    opts.onlineChunks,
    opts.onlineChunkMask,
  );
  const heightAt = (i: number) => (cellStatus[i] === CELL_STATUS_ABSENT ? null : cellHeights[i]);
  const skirtBaseY = data.payload.minY - 16;
  const builder = createBuilder(width * width);
  const flipTop = data.payload.approach === 'bottom';

  for (let cz = startZ; cz < startZ + width; cz++) {
    for (let cx = startX; cx < startX + width; cx++) {
      const index = (cz - startZ + 1) * stride + (cx - startX + 1);
      if (cellStatus[index] !== CELL_STATUS_PRESENT) continue;
      const h = cellHeights[index];
      const x0 = cx * step;
      const z0 = cz * step;
      const x1 = Math.min(size, x0 + step);
      const z1 = Math.min(size, z0 + step);
      const light = [cellLights[index * 2], cellLights[index * 2 + 1]] as const;
      const north = heightAt(index - stride);
      const south = heightAt(index + stride);
      const west = heightAt(index - 1);
      const east = heightAt(index + 1);

      addQuad(
        builder,
        size,
        [
          [x0, h, z0],
          [x1, h, z0],
          [x1, h, z1],
          [x0, h, z1],
        ],
        topShade(north ?? h, south ?? h, west ?? h, east ?? h),
        light,
        flipTop,
      );

      if (north !== null) addWall(builder, size, x1, z0, x0, z0, h, north, 0.62, light);
      if (south !== null) addWall(builder, size, x0, z1, x1, z1, h, south, 0.76, light);
      if (west !== null) addWall(builder, size, x0, z0, x0, z1, h, west, 0.55, light);
      if (east !== null) addWall(builder, size, x1, z1, x1, z0, h, east, 0.68, light);
      if (cz === 0) addWall(builder, size, x1, z0, x0, z0, h, skirtBaseY, 0.62, light);
      if (cz === cellCount - 1) addWall(builder, size, x0, z1, x1, z1, h, skirtBaseY, 0.76, light);
      if (cx === 0) addWall(builder, size, x0, z0, x0, z1, h, skirtBaseY, 0.55, light);
      if (cx === cellCount - 1) addWall(builder, size, x1, z1, x1, z0, h, skirtBaseY, 0.68, light);
    }
  }

  if (!builder.indices.length) return null;
  return buildBuffers(builder);
}
