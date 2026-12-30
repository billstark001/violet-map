import { TOP_MAP_TILE_BLOCKS, type PreparedTopMapTile } from '@violet-map/core/formats/top-map';
import { CHUNK_SIZE_BLOCKS } from '../view/worldGeometry';
import type { TopMapDisplay, TopMapTileDisplay } from '../runtime/topMapDisplay';
import { meshByteLength } from '../view/meshBuffers';
import type { TerrainDisplay } from './display';
import { buildTopMapMesh } from './topMapMesh';

interface Patch {
  id: number;
  bytes: number;
}

interface Tile {
  data: PreparedTopMapTile;
  texture: number;
  patches: Map<number, Patch>;
  patchSize: number;
  mask?: Uint8Array;
  step: number;
  coverageKey: string;
  meshBytes: number;
  wanted: boolean;
}

// Keep distant, untouched tiles as one draw. Once subdivided, keep that
// layout when the last chunk leaves so crossing an edge stays inexpensive.
function patchSizeFor(tile: Tile, step: number, covered: boolean): number {
  const size = tile.data.payload.size.blocks;
  if (size !== TOP_MAP_TILE_BLOCKS || ![1, 2, 4, 8].includes(step)) return size;
  if (step <= 2) return 64;
  return covered || (tile.step === step && tile.patchSize < size) ? 128 : size;
}

function changedPatches(tile: Tile, size: number, step: number, mask?: Uint8Array) {
  const width = tile.data.payload.size.blocks / size;
  if (tile.step !== step || tile.patchSize !== size || width === 1)
    return Array.from({ length: width * width }, (_, i) => i);

  const changed = new Set<number>();
  const columns = TOP_MAP_TILE_BLOCKS / CHUNK_SIZE_BLOCKS;
  // An exposed wall reads its neighbor, and that cell's seam decision
  // reads one further neighbor. The mask is local even at negative origins.
  const pad = 2 * step;
  for (let byte = 0; byte < (columns * columns) / 8; byte++) {
    let diff = (tile.mask?.[byte] ?? 0) ^ (mask?.[byte] ?? 0);
    while (diff) {
      const index = byte * 8 + 31 - Math.clz32(diff & -diff);
      diff &= diff - 1;
      const x = (index % columns) * CHUNK_SIZE_BLOCKS;
      const z = Math.floor(index / columns) * CHUNK_SIZE_BLOCKS;
      const x0 = Math.max(0, Math.floor((x - pad) / size));
      const z0 = Math.max(0, Math.floor((z - pad) / size));
      const x1 = Math.min(width, Math.ceil((x + CHUNK_SIZE_BLOCKS + pad) / size));
      const z1 = Math.min(width, Math.ceil((z + CHUNK_SIZE_BLOCKS + pad) / size));
      for (let row = z0; row < z1; row++) for (let col = x0; col < x1; col++) changed.add(row * width + col);
    }
  }
  return changed;
}

/** A tile owns its color texture across geometry and coverage changes. */
export class TopMapScene implements TopMapDisplay {
  private enabled = false;
  private readonly tiles = new Map<string, Tile>();

  constructor(
    private readonly display: Pick<TerrainDisplay, 'upload' | 'visible' | 'remove' | 'texture' | 'removeTexture'>,
  ) {}

  setEnabled(enabled: boolean) {
    if (this.enabled === enabled) return;
    this.enabled = enabled;
    for (const tile of this.tiles.values()) {
      if (tile.wanted) for (const patch of tile.patches.values()) this.display.visible(patch.id, enabled);
    }
  }

  add(key: string, data: PreparedTopMapTile) {
    if (this.tiles.has(key)) throw new Error('Top Map tile already has GPU resources: ' + key);
    const size = data.payload.size.colorSamples;
    this.tiles.set(key, {
      data,
      texture: this.display.texture(size, size, data.colors),
      patches: new Map(),
      patchSize: 0,
      step: 0,
      coverageKey: '',
      meshBytes: 0,
      wanted: false,
    });
  }

  update(key: string, step: number, coverageKey: string, mask: Uint8Array | undefined) {
    const tile = this.tiles.get(key);
    if (!tile) throw new Error('Top Map tile has no GPU resources: ' + key);
    if (tile.step === step && tile.coverageKey === coverageKey) return this.setTileWanted(tile, true);
    const size = patchSizeFor(tile, step, !!mask);
    const width = tile.data.payload.size.blocks / size;
    const { x, z } = tile.data.payload.origin;
    const dirty = changedPatches(tile, size, step, mask);
    const replacements = new Map<number, Patch>();
    // Stage a complete change before retiring any old handles. A rejected
    // upload must not leave a gap or leak the other patches from this pass.
    try {
      for (const index of dirty) {
        const patch =
          width === 1 ? undefined : { x: (index % width) * size, z: Math.floor(index / width) * size, size };
        const mesh = buildTopMapMesh(tile.data, { step, onlineChunkMask: mask, patch });
        if (!mesh) continue;
        const id = this.display.upload('top', mesh, x, 0, z, tile.texture);
        replacements.set(index, { id, bytes: meshByteLength(mesh) });
        if (!this.enabled) this.display.visible(id, false);
      }
    } catch (error) {
      for (const { id } of replacements.values()) this.display.remove(id);
      throw error;
    }
    const retired = tile.patchSize === size ? dirty : tile.patches.keys();
    for (const index of retired) {
      const previous = tile.patches.get(index);
      if (!previous) continue;
      this.display.remove(previous.id);
      tile.meshBytes -= previous.bytes;
      tile.patches.delete(index);
    }
    this.setTileWanted(tile, true);
    for (const [index, patch] of replacements) {
      tile.patches.set(index, patch);
      tile.meshBytes += patch.bytes;
    }
    tile.patchSize = size;
    tile.step = step;
    tile.mask = mask?.slice();
    tile.coverageKey = coverageKey;
  }

  private setTileWanted(tile: Tile, wanted: boolean) {
    if (wanted === tile.wanted) return;
    tile.wanted = wanted;
    if (this.enabled) for (const patch of tile.patches.values()) this.display.visible(patch.id, wanted);
  }

  setWanted(wanted: ReadonlySet<string>) {
    for (const [key, tile] of this.tiles) this.setTileWanted(tile, wanted.has(key));
  }

  snapshot(key: string): TopMapTileDisplay {
    const tile = this.tiles.get(key);
    if (!tile) throw new Error('Top Map tile has no GPU resources: ' + key);
    return {
      step: tile.step,
      coverageKey: tile.coverageKey,
      visible: this.enabled && tile.patches.size > 0 && tile.wanted,
      meshBytes: tile.meshBytes,
    };
  }

  remove(key: string) {
    const tile = this.tiles.get(key);
    if (!tile) return;
    for (const { id } of tile.patches.values()) this.display.remove(id);
    this.display.removeTexture(tile.texture);
    this.tiles.delete(key);
  }

  dispose() {
    for (const key of this.tiles.keys()) this.remove(key);
  }
}
