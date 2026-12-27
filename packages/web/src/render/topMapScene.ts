import type { PreparedTopMapTile } from '@violet-map/core/formats/top-map';
import type { TopMapDisplay, TopMapTileDisplay } from '../runtime/topMapDisplay';
import { meshByteLength } from '../view/meshBuffers';
import type { TerrainDisplay } from './display';
import { buildTopMapMesh } from './topMapMesh';

interface Tile {
  data: PreparedTopMapTile;
  texture: number;
  mesh: number | null;
  step: number;
  coverageKey: string;
  meshBytes: number;
  wanted: boolean;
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
      if (tile.wanted && tile.mesh !== null) this.display.visible(tile.mesh, enabled);
    }
  }

  add(key: string, data: PreparedTopMapTile) {
    if (this.tiles.has(key)) throw new Error('Top Map tile already has GPU resources: ' + key);
    const size = data.payload.size.colorSamples;
    this.tiles.set(key, {
      data,
      texture: this.display.texture(size, size, data.colors),
      mesh: null,
      step: 0,
      coverageKey: '',
      meshBytes: 0,
      wanted: false,
    });
  }

  update(key: string, step: number, coverageKey: string, mask: Uint8Array | undefined) {
    const tile = this.tiles.get(key);
    if (!tile) throw new Error('Top Map tile has no GPU resources: ' + key);
    if (tile.step !== step || tile.coverageKey !== coverageKey) {
      const mesh = buildTopMapMesh(tile.data, { step, onlineChunkMask: mask });
      const { x, z } = tile.data.payload.origin;
      const bytes = mesh ? meshByteLength(mesh) : 0;
      const id = mesh ? this.display.upload('top', mesh, x, 0, z, tile.texture) : null;
      if (tile.mesh !== null) this.display.remove(tile.mesh);
      tile.mesh = id;
      tile.meshBytes = bytes;
      tile.step = step;
      tile.coverageKey = coverageKey;
      if (id !== null && !this.enabled) this.display.visible(id, false);
      tile.wanted = true;
    } else {
      this.setTileWanted(tile, true);
    }
  }

  private setTileWanted(tile: Tile, wanted: boolean) {
    if (wanted === tile.wanted) return;
    tile.wanted = wanted;
    if (this.enabled && tile.mesh !== null) this.display.visible(tile.mesh, wanted);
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
      visible: this.enabled && tile.mesh !== null && tile.wanted,
      meshBytes: tile.meshBytes,
    };
  }

  remove(key: string) {
    const tile = this.tiles.get(key);
    if (!tile) return;
    if (tile.mesh !== null) this.display.remove(tile.mesh);
    this.display.removeTexture(tile.texture);
    this.tiles.delete(key);
  }

  dispose() {
    for (const key of this.tiles.keys()) this.remove(key);
  }
}
