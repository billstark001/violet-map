import type { MeshBuffers, SectionMesh } from '@violet-renderer/data/mesh';
import type { LodStep } from '../view/terrain';
import type { AssetBundle, AtlasIndex, BlockInfoMap, TextureAlphaMap } from '@violet-map/core/assets';
import type { BiomeMap, DimensionDef } from '@violet-map/core/domain';
import type { TextureAverages } from '@violet-map/core/contracts';

interface MeshAssets {
  bundle: AssetBundle;
  blockInfo: BlockInfoMap;
  biomes: BiomeMap;
  atlasIndex: AtlasIndex;
  avgColors: TextureAverages;
  textureHasAlpha: TextureAlphaMap;
  textureAnimationIds: Record<string, number>;
}

export interface WorkerInit {
  type: 'init';
  assets: string;
  grassColormap: Uint8Array | null;
  foliageColormap: Uint8Array | null;
}

// ColumnRenderer consumes JSON. Encode once per resource root so each worker
// can load it without cloning a graph of model objects and serializing it again.
export function workerInit(
  assets: MeshAssets,
  grassColormap: Uint8Array | null,
  foliageColormap: Uint8Array | null,
): WorkerInit {
  return { type: 'init', assets: JSON.stringify(assets), grassColormap, foliageColormap };
}

export type WorkerRequest =
  | WorkerInit
  | {
      type: 'chunk';
      key: string;
      contentDigest: string;
      cx: number;
      cz: number;
      dimension: Pick<DimensionDef, 'hasSkyLight' | 'cardinalLight'>;
      /** All workers store the column, only one returns the camera grid and water runs. */
      includeClimate?: boolean;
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

/** YZX order in four-block cells. Space denotes a missing sample. A complete
 * uniform column needs no sample string. An absent Climate means no source. */
export interface Climate {
  /** Undefined in older exports and for unrecognized generation stages. */
  biomesGenerated?: boolean;
  minY: number;
  samples: string;
  water: string;
  palette: string[];
}

export type WorkerResponse =
  | {
      type: 'chunkReady';
      key: string;
      contentDigest: string;
      biome: string;
      climate?: Climate;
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
