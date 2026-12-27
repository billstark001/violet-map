// Node entry point. Only callers which explicitly request analysis load WASM.
import { average_texture, ColumnAnalysis } from '../generated/violet.js';
import { initNode } from './node.js';

await initNode();

export type Rgba = readonly [number, number, number, number];

export interface AnalysisInput {
  bundle: { blockstates: object; models: object };
  blockInfo?: object;
  biomes?: object | null;
  avgColors?: Record<string, Rgba>;
  grass?: Uint8Array | null;
  foliage?: Uint8Array | null;
}

export function averageTexture(rgba: Uint8Array): Rgba | null {
  const result = average_texture(rgba);
  return result.length === 4 ? [result[0], result[1], result[2], result[3]] : null;
}

/** A job owns its stream and model cache. Call free() at the end of the job. */
export function createAnalysis(input: AnalysisInput) {
  const { bundle, blockInfo = {}, biomes, avgColors = {}, grass, foliage } = input;
  const init = { bundle, blockInfo, biomes: biomes ?? {}, avgColors };
  return new ColumnAnalysis(JSON.stringify(init), grass ?? new Uint8Array(), foliage ?? new Uint8Array());
}
