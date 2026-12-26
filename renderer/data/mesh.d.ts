export type RenderLayer =
  | 'opaque'
  | 'opaqueTiled'
  | 'cutout'
  | 'translucent'
  /** Resource-driven block entities / entities. Kept separate so the viewer
   * can apply its full-chunk radius policy without affecting terrain. */
  | 'specialOpaque'
  | 'specialCutout'
  | 'specialTranslucent';

export interface MeshBuffers {
  positions: Uint16Array;
  uvs?: Uint16Array;
  atlasRects?: Uint16Array;
  colors: Uint8Array;
  lights: Uint8Array;
  /** Per-vertex animated-sprite id. Omitted entirely when a mesh is static. */
  animations?: Uint16Array;
  indices: Uint16Array | Uint32Array;
  bounds?: { min: [number, number, number]; max: [number, number, number] };
}

export interface SectionMesh {
  sy: number;
  layers: Partial<Record<RenderLayer, MeshBuffers>>;
  visibility: number;
}
