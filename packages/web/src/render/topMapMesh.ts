import type { MeshBuffers } from '@violet-renderer/data/mesh';
import {
  TOP_MAP_MISSING_HEIGHT,
  topMapEdge,
  type TopMapWallLayer,
  type PreparedTopMapTile,
} from '@violet-map/core/formats/top-map';

export const TOP_MAP_POSITION_SCALE = [512, 4096, 512] as const;
export const TOP_MAP_POSITION_OFFSET = [0, -2048, 0] as const;

export interface TopMapMaterialOptions {
  cardinalLighting?: boolean;
  useWallColors?: boolean;
}

export interface BuildTopMapMeshOptions extends TopMapMaterialOptions {
  step: number;
  /** Step-aligned square in tile-local blocks. UVs and positions stay tile-local. */
  patch?: { x: number; z: number; size: number };
  onlineChunks?: ReadonlySet<string>;
  /** 32x32 local chunk occupancy bitmap (128 bytes), used to avoid allocating
   * thousands of coordinate strings while rebuilding an offline tile. */
  onlineChunkMask?: Uint8Array;
}

interface TopMapMeshBuilder {
  walls?: TopMapWallLayer;
  size: number;
  inset: number;
  bottom: boolean;
  cardinal: boolean;
  positions: Uint16Array;
  uvs: Uint16Array;
  colors: Uint8Array;
  lights: Uint8Array;
  indices: Uint16Array | Uint32Array;
  animations?: Uint16Array;
  min: [number, number, number];
  max: [number, number, number];
  verts: number;
}

interface CellBuildResult {
  stride: number;
  cellHeights: Int16Array;
  cellStatus: Uint8Array;
  cellLights: Uint8Array;
}

const CELL_STATUS_ABSENT = 0;
const CELL_STATUS_PRESENT = 1;
const CELL_STATUS_ONLINE_BOUNDARY = 2;
const FULL_TILE_CHUNKS = 32 * 32;

function clamp(value: number, min: number, max: number): number {
  return Math.min(max, Math.max(min, value));
}

function clamp01(value: number): number {
  return clamp(value, 0, 1);
}

function createBuilder(quads: number, data: PreparedTopMapTile, opts: BuildTopMapMeshOptions): TopMapMeshBuilder {
  const capacity = quads * 4;
  // A step-2 mesh on a stride-4 height field subdivides exactly the same
  // parent edges. Finer height fields carry their own step-2 wall samples.
  const wallStep = opts.step === 2 && data.payload.sampleStride >= 4 ? 4 : opts.step;
  return {
    walls: opts.useWallColors === false ? undefined : data.payload.walls?.find((w) => w.step === wallStep),
    size: data.payload.size.blocks,
    inset: Math.min(data.payload.colorStride ?? 1, opts.step) * 0.5,
    bottom: data.payload.approach === 'bottom',
    cardinal: !!opts.cardinalLighting,
    positions: new Uint16Array(capacity * 3),
    uvs: new Uint16Array(capacity * 2),
    colors: new Uint8Array(capacity * 3),
    lights: new Uint8Array(capacity * 2),
    indices: capacity <= 65536 ? new Uint16Array(quads * 6) : new Uint32Array(quads * 6),
    min: [Infinity, Infinity, Infinity],
    max: [-Infinity, -Infinity, -Infinity],
    verts: 0,
  };
}

// Match the old Float32 staging precision at half-byte rounding boundaries.
function byte(value: number) {
  return Math.round(clamp01(Math.fround(value)) * 255);
}

function uvCoord(value: number, size: number): number {
  return Math.round(Math.fround(clamp01(value / size)) * 65535);
}

/** The two opposite corners describe either a horizontal surface or a
 * vertical face. Emit the final packed attributes directly in winding order. */
function addQuad(
  builder: TopMapMeshBuilder,
  ax: number,
  az: number,
  bx: number,
  bz: number,
  top: number,
  bottom: number,
  shade: number,
  sky: number,
  block: number,
  du = 0,
  dv = 0,
  wall = -1,
) {
  const { positions, uvs, colors, lights, indices, min, max, size, verts: base } = builder;
  const flat = top === bottom;
  const x0 = Math.round((ax / TOP_MAP_POSITION_SCALE[0]) * 65535);
  const x1 = Math.round((bx / TOP_MAP_POSITION_SCALE[0]) * 65535);
  const z0 = Math.round((az / TOP_MAP_POSITION_SCALE[2]) * 65535);
  const z1 = Math.round((bz / TOP_MAP_POSITION_SCALE[2]) * 65535);
  const y0 = Math.round(clamp01((top - TOP_MAP_POSITION_OFFSET[1]) / TOP_MAP_POSITION_SCALE[1]) * 65535);
  const y1 = flat ? y0 : Math.round(clamp01((bottom - TOP_MAP_POSITION_OFFSET[1]) / TOP_MAP_POSITION_SCALE[1]) * 65535);
  min[0] = Math.min(min[0], ax, bx);
  max[0] = Math.max(max[0], ax, bx);
  min[1] = Math.min(min[1], bottom);
  max[1] = Math.max(max[1], top);
  min[2] = Math.min(min[2], az, bz);
  max[2] = Math.max(max[2], az, bz);
  const sameU = !du && size === TOP_MAP_POSITION_SCALE[0];
  const sameV = !dv && size === TOP_MAP_POSITION_SCALE[2];
  const u0 = sameU ? x0 : uvCoord(ax + du, size),
    u1 = sameU ? x1 : uvCoord(bx + du, size);
  const v0 = sameV ? z0 : uvCoord(az + dv, size),
    v1 = sameV ? z1 : uvCoord(bz + dv, size);
  const red = byte(wall < 0 ? shade : (shade * (wall >> 11)) / 31);
  const green = wall < 0 ? red : byte((shade * ((wall >> 5) & 63)) / 63);
  const blue = wall < 0 ? red : byte((shade * (wall & 31)) / 31);
  if (wall >= 0) {
    // Top maps have no animated sprites. The optional selector tells
    // the GPU that tint already contains the wall material.
    const flags = (builder.animations ??= new Uint16Array(positions.length / 3));
    flags[base] = flags[base + 1] = flags[base + 2] = flags[base + 3] = 1;
  }
  for (let i = 0; i < 4; i++) {
    const j = (base + i) * 3,
      k = (base + i) * 2;
    const right = i === 1 || i === 2,
      far = flat ? i >= 2 : right;
    positions[j] = right ? x1 : x0;
    positions[j + 1] = i >= 2 ? y1 : y0;
    positions[j + 2] = far ? z1 : z0;
    uvs[k] = right ? u1 : u0;
    uvs[k + 1] = far ? v1 : v0;
    colors[j] = red;
    colors[j + 1] = green;
    colors[j + 2] = blue;
    lights[k] = sky;
    lights[k + 1] = block;
  }
  const flip = flat && builder.bottom;
  const k = (base / 4) * 6;
  indices[k] = base;
  indices[k + 1] = base + (flip ? 1 : 2);
  indices[k + 2] = base + (flip ? 2 : 1);
  indices[k + 3] = base;
  indices[k + 4] = base + (flip ? 2 : 3);
  indices[k + 5] = base + (flip ? 3 : 2);
  builder.verts += 4;
}

function addWall(
  builder: TopMapMeshBuilder,
  size: number,
  ax: number,
  az: number,
  bx: number,
  bz: number,
  ownerY: number,
  otherY: number,
  shade: number,
  sky: number,
  block: number,
  otherStatus = CELL_STATUS_ABSENT,
) {
  const topY = builder.bottom ? otherY : ownerY;
  const bottomY = builder.bottom ? ownerY : otherY;
  if (topY <= bottomY) return;
  const dx = Math.sign(az - bz);
  const dz = Math.sign(bx - ax);
  const layer = builder.walls;
  let wall = -1;
  // A masked neighbor can change the side and extent of the wall. Never
  // reuse an undirected baked edge for this artificial seam or a skirt.
  if (layer && otherStatus === CELL_STATUS_PRESENT && (dx ? ax : az) % layer.step === 0) {
    const x = Math.floor(Math.min(ax, bx) / layer.step) - Number(dx !== 0);
    const z = Math.floor(Math.min(az, bz) / layer.step) - Number(dz !== 0);
    const edge = topMapEdge(size / layer.step, x, z, dx !== 0);
    if (layer.present[edge >> 3] & (1 << (edge & 7))) {
      wall = layer.colors[edge * 2] | (layer.colors[edge * 2 + 1] << 8);
    }
  }
  addQuad(
    builder,
    ax,
    az,
    bx,
    bz,
    topY,
    bottomY,
    builder.cardinal ? (dx ? 0.6 : 0.8) : shade,
    sky,
    block,
    -dx * builder.inset,
    -dz * builder.inset,
    wall,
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
  const cellLights = new Uint8Array(stride * stride * 2);
  const bottomApproach = data.payload.approach === 'bottom';
  const {
    sampleStride,
    lightStride,
    size: { samples, lightSamples },
  } = data.payload;
  const single = step <= sampleStride && size === samples * sampleStride && size === lightSamples * lightStride;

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
    const z0 = cz * step;
    const heightRow = Math.floor(z0 / sampleStride) * samples;
    const lightRow = Math.floor(z0 / lightStride) * lightSamples;
    for (let cx = Math.max(startX - 1, 0); cx < endX; cx++) {
      const index = (cz - startZ + 1) * stride + (cx - startX + 1);
      const x0 = cx * step;
      const currentOnline = isOnlineCell(cx, cz);
      // Common steps 2 and 4 read one height. An online cell is only
      // inspected from an offline neighbor, which makes it a seam cell.
      if (single) {
        const h = data.heights[heightRow + Math.floor(x0 / sampleStride)];
        if (h === TOP_MAP_MISSING_HEIGHT) continue;
        cellHeights[index] = h;
        if (currentOnline) {
          cellStatus[index] = CELL_STATUS_ONLINE_BOUNDARY;
          continue;
        }
        cellStatus[index] = CELL_STATUS_PRESENT;
        const offset = (lightRow + Math.floor(x0 / lightStride)) * 2;
        cellLights[index * 2] = Math.min(255, data.lights[offset] * 17);
        cellLights[index * 2 + 1] = Math.min(255, data.lights[offset + 1] * 17);
        continue;
      }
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
        cellLights[index * 2] = byte(sky / sampleCount);
        cellLights[index * 2 + 1] = byte(block / sampleCount);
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
  const flipTop = data.payload.approach === 'bottom';
  const skirtBaseY = flipTop ? data.payload.maxY + 16 : data.payload.minY - 16;
  // Find exposed edges before allocating. Large patches and almost
  // completely masked patches use exactly the storage they will upload.
  const faces = new Uint8Array(cellStatus.length);
  let quads = 0;
  for (let cz = startZ; cz < startZ + width; cz++) {
    for (let cx = startX; cx < startX + width; cx++) {
      const i = (cz - startZ + 1) * stride + (cx - startX + 1);
      if (cellStatus[i] !== CELL_STATUS_PRESENT) continue;
      const h = cellHeights[i];
      const north = cz === 0 ? skirtBaseY : heightAt(i - stride);
      const south = cz === cellCount - 1 ? skirtBaseY : heightAt(i + stride);
      const west = cx === 0 ? skirtBaseY : heightAt(i - 1);
      const east = cx === cellCount - 1 ? skirtBaseY : heightAt(i + 1);
      const n = north !== null && (flipTop ? h < north : h > north);
      const s = south !== null && (flipTop ? h < south : h > south);
      const w = west !== null && (flipTop ? h < west : h > west);
      const e = east !== null && (flipTop ? h < east : h > east);
      faces[i] = Number(n) | (Number(s) << 1) | (Number(w) << 2) | (Number(e) << 3);
      quads += 1 + Number(n) + Number(s) + Number(w) + Number(e);
    }
  }
  if (!quads) return null;
  const builder = createBuilder(quads, data, opts);

  for (let cz = startZ; cz < startZ + width; cz++) {
    for (let cx = startX; cx < startX + width; cx++) {
      const index = (cz - startZ + 1) * stride + (cx - startX + 1);
      if (cellStatus[index] !== CELL_STATUS_PRESENT) continue;
      const h = cellHeights[index];
      const x0 = cx * step;
      const z0 = cz * step;
      const x1 = Math.min(size, x0 + step);
      const z1 = Math.min(size, z0 + step);
      const sky = cellLights[index * 2],
        block = cellLights[index * 2 + 1];
      const north = heightAt(index - stride);
      const south = heightAt(index + stride);
      const west = heightAt(index - 1);
      const east = heightAt(index + 1);

      addQuad(builder, x0, z0, x1, z1, h, h, topShade(north ?? h, south ?? h, west ?? h, east ?? h), sky, block);
      const bits = faces[index];
      if (!bits) continue;
      // A corner may face two skirts. Emit interior walls first to keep
      // the same order as the rest of the mesh.
      if (bits & 1 && north !== null)
        addWall(builder, size, x1, z0, x0, z0, h, north, 0.62, sky, block, cellStatus[index - stride]);
      if (bits & 2 && south !== null)
        addWall(builder, size, x0, z1, x1, z1, h, south, 0.76, sky, block, cellStatus[index + stride]);
      if (bits & 4 && west !== null)
        addWall(builder, size, x0, z0, x0, z1, h, west, 0.55, sky, block, cellStatus[index - 1]);
      if (bits & 8 && east !== null)
        addWall(builder, size, x1, z1, x1, z0, h, east, 0.68, sky, block, cellStatus[index + 1]);
      if (cz === 0) addWall(builder, size, x1, z0, x0, z0, h, skirtBaseY, 0.62, sky, block);
      if (cz === cellCount - 1) addWall(builder, size, x0, z1, x1, z1, h, skirtBaseY, 0.76, sky, block);
      if (cx === 0) addWall(builder, size, x0, z0, x0, z1, h, skirtBaseY, 0.55, sky, block);
      if (cx === cellCount - 1) addWall(builder, size, x1, z1, x1, z0, h, skirtBaseY, 0.68, sky, block);
    }
  }

  const { positions, uvs, colors, lights, indices, min, max, animations } = builder;
  return { positions, uvs, colors, lights, indices, bounds: { min, max }, ...(animations ? { animations } : {}) };
}
