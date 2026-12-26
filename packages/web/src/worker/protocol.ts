import type { MeshBuffers, SectionMesh } from '@violet-renderer/data/mesh';
import type { LodStep } from '../view/terrain';
import type { AssetBundle, AtlasIndex, BlockInfoMap, TextureAlphaMap } from '@violet-map/core/assets';
import type { BiomeMap, DimensionDef } from '@violet-map/core/domain';

export interface WorkerInit {
  type: 'init';
  bundle: AssetBundle;
  blockInfo: BlockInfoMap;
  biomes: BiomeMap;
  atlasIndex: AtlasIndex;
  avgColors: Record<string, [number, number, number]>;
  textureHasAlpha: TextureAlphaMap;
  textureAnimationIds: Record<string, number>;
  grassColormap: Uint8Array | null;
  foliageColormap: Uint8Array | null;
}

export type WorkerRequest =
  | WorkerInit
  | {
      type: 'chunk';
      key: string;
      contentDigest: string;
      cx: number;
      cz: number;
      dimension: DimensionDef;
      chunk: ArrayBuffer;
      entities?: ArrayBuffer;
    }
  | { type: 'mesh'; key: string; version: number }
  | { type: 'lod'; key: string; step: LodStep; version: number }
  | { type: 'drop'; key: string };

export interface WorkerChunkProfile {
  chunkBytes: number;
  parseMs: number;
  storedColumns: number;
  estimatedColumnBytes: number;
}

export interface WorkerMeshProfile {
  meshBytes: number;
  meshMs: number;
  storedColumns: number;
  sectionCount?: number;
  missingInput?: boolean;
}

export type WorkerResponse =
  | {
      type: 'chunkReady';
      key: string;
      contentDigest: string;
      biome: string;
      surfaceY: number;
      profile?: WorkerChunkProfile;
    }
  | { type: 'chunkError'; key: string; contentDigest: string; error: string }
  | { type: 'meshError'; key: string; version: number; kind: 'full' | 'lod'; error: string }
  | { type: 'meshResult'; key: string; version: number; sections: SectionMesh[]; profile?: WorkerMeshProfile }
  | {
      type: 'lodResult';
      key: string;
      version: number;
      step: LodStep;
      mesh: MeshBuffers | null;
      profile?: WorkerMeshProfile;
    };

export const chunkKey = (world: string, dim: string, cx: number, cz: number) => `${world}|${dim}|${cx},${cz}`;
