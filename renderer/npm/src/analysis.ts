// Node entry point. Only callers which explicitly request analysis load WASM.
import { average_texture, ColumnAnalysis } from '../generated/violet.js';
import { initNode } from './node.js';

await initNode();

export type Rgb = readonly [number, number, number];

export interface AnalysisInput {
  bundle: { blockstates: object; models: object };
  blockInfo?: object;
  biomes?: object | null;
  avgColors?: Record<string, Rgb>;
  grass?: Uint8Array | null;
  foliage?: Uint8Array | null;
}

export function averageTexture(rgba: Uint8Array): Rgb | null {
  const result = average_texture(rgba);
  return result.length === 3 ? [result[0], result[1], result[2]] : null;
}

/** A job owns its stream and model cache. Call free() at the end of the job. */
export function createAnalysis(input: AnalysisInput) {
  const { bundle, blockInfo = {}, biomes, avgColors = {}, grass, foliage } = input;
  const air = { occludes: false, emit: 0, filter: 0, layer: 'cutout', tint: 'none' };
  const init = {
    bundle,
    blockInfo: {
      ...blockInfo,
      __default__: { occludes: true, emit: 0, filter: 15, layer: 'opaque', tint: 'none' },
      'minecraft:air': air,
      'minecraft:cave_air': air,
      'minecraft:void_air': air,
    },
    biomes: biomes ?? {},
    atlasIndex: Object.fromEntries(['__missing__', ...Object.keys(avgColors)].map((key) => [key, {}])),
    avgColors,
    textureHasAlpha: {},
    textureAnimationIds: {},
  };
  return new ColumnAnalysis(JSON.stringify(init), grass ?? new Uint8Array(), foliage ?? new Uint8Array());
}
