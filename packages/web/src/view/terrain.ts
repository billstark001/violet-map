import type { MeshBuffers, SectionMesh } from '@violet-renderer/data/mesh';

export const LOD_STEPS = [1, 2, 4, 8] as const;

export type LodStep = (typeof LOD_STEPS)[number];

export type MeshTaskKind = 'full' | 'lod';

export type TerrainMesh = { mode: 'full'; sections: SectionMesh[] } | { mode: 'lod'; mesh: MeshBuffers | null };

export interface TerrainChunk {
  key: string;
  cx: number;
  cz: number;
  surfaceY: number;
}

export interface ChunkDisplayState {
  displayed: 'none' | 'full' | 'lod';
  displayedVersion: number;
  displayedLodStep: number;
  meshBytes: number;
}

export const EMPTY_CHUNK_DISPLAY: Readonly<ChunkDisplayState> = Object.freeze({
  displayed: 'none',
  displayedVersion: -1,
  displayedLodStep: 0,
  meshBytes: 0,
});
