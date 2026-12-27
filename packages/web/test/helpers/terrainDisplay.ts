import assert from 'node:assert/strict';
import type { MeshBuffers, RenderLayer } from '@violet-renderer/data/mesh';
import type { PreparedTopMapTile, TopMapTilePayload } from '@violet-map/core/formats/top-map';

type Layer = RenderLayer | 'lod' | 'top';

interface Resident {
  layer: Layer;
  mesh: MeshBuffers;
  origin: number[];
  texture?: number;
  visible: boolean;
}

/** Start both namespaces at zero so truthiness checks and double releases fail. */
export class RecordingDisplay {
  readonly meshes = new Map<number, Resident>();
  readonly textures = new Map<number, { width: number; height: number; rgba: Uint8Array }>();
  readonly removed: number[] = [];
  readonly removedTextures: number[] = [];
  private nextMesh = 0;
  private nextTexture = 0;

  texture(width: number, height: number, rgba: Uint8Array) {
    const id = this.nextTexture++;
    this.textures.set(id, { width, height, rgba });
    return id;
  }
  upload(layer: Layer, mesh: MeshBuffers, x: number, y: number, z: number, texture?: number) {
    if (layer === 'top') assert.ok(texture !== undefined && this.textures.has(texture));
    const id = this.nextMesh++;
    this.meshes.set(id, { layer, mesh, origin: [x, y, z], texture, visible: true });
    return id;
  }
  visible(id: number, visible: boolean) {
    const resident = this.meshes.get(id);
    assert.ok(resident);
    resident.visible = visible;
  }
  remove(id: number) {
    assert.ok(this.meshes.delete(id));
    this.removed.push(id);
  }
  removeTexture(id: number) {
    for (const mesh of this.meshes.values()) assert.notEqual(mesh.texture, id, 'texture is still bound');
    assert.ok(this.textures.delete(id));
    this.removedTextures.push(id);
  }
}

export function topTile(x = 0, z = 0): PreparedTopMapTile {
  const size = 4;
  return {
    payload: {
      size: { blocks: size, samples: size, colorSamples: size, lightSamples: size },
      origin: { x, z },
      sampleStride: 1,
      colorStride: 1,
      lightStride: 1,
      minY: 0,
      approach: 'top',
    } as TopMapTilePayload,
    heights: new Int16Array(size * size).fill(10),
    colors: new Uint8Array(size * size * 4),
    lights: new Uint8Array(size * size * 2).fill(15),
  };
}
