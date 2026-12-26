import { collectTextureIds } from '@violet-map/core/assets';
import type { BiomeMap, DimensionMap } from '@violet-map/core/domain';
import { fetchBiomes, fetchBlockInfo, fetchBundle, fetchDimensions } from '../api';
import { buildAtlas, loadColormap, type BuiltAtlas } from '../atlas';
import { resourceClient } from '../resources/client';
import { loadResource } from '../resources/load';
import { workerInit, type WorkerInit } from '../worker/protocol';
import { loadSkyTextures, type SkyTextureImages } from './skyTextures';

export interface ViewerResources {
  initPayload: WorkerInit;
  biomes: BiomeMap;
  dimensions: DimensionMap;
  atlas: BuiltAtlas;
  sky: SkyTextureImages;
  renderRoot: string;
}

/** Prepare one complete render root before any display or terrain work starts. */
export async function loadViewerResources(signal: AbortSignal): Promise<ViewerResources> {
  const head = await loadResource((lifetime) => resourceClient.head('', false, lifetime), signal);
  const [bundle, blockInfo, biomes, dimensions, grassMap, foliageMap, sky] = await Promise.all([
    loadResource(fetchBundle, signal),
    loadResource(fetchBlockInfo, signal),
    loadResource(fetchBiomes, signal),
    loadResource(fetchDimensions, signal),
    loadResource((lifetime) => loadColormap('minecraft:colormap/grass', lifetime), signal),
    loadResource((lifetime) => loadColormap('minecraft:colormap/foliage', lifetime), signal),
    loadSkyTextures(signal),
  ]);
  const atlas = await loadResource((lifetime) => buildAtlas(collectTextureIds(bundle, blockInfo), lifetime), signal);
  resourceClient.assertCurrent(head);
  const initPayload = workerInit(
    {
      bundle,
      blockInfo,
      biomes,
      atlasIndex: atlas.index,
      avgColors: atlas.avgColors,
      textureHasAlpha: atlas.hasAlpha,
      textureAnimationIds: atlas.animations.ids,
    },
    grassMap,
    foliageMap,
  );
  return { initPayload, biomes, dimensions, atlas, sky, renderRoot: head.renderRoot };
}
