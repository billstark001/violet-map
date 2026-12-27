export interface BlockStateRef {
  name: string;
  properties: Record<string, string>;
}

/** Canonical block-state identity, independent of property insertion order. */
export function blockStateKey(state: BlockStateRef): string {
  const keys = Object.keys(state.properties).sort();
  return JSON.stringify([state.name, keys.map((key) => [key, state.properties[key]])]);
}

export interface VisualAttributes {
  sky_color: number;
  fog_color: number;
  fog_start_distance: number;
  fog_end_distance: number;
  ambient_light_color: number;
  block_light_tint: number;
  sky_light_color: number;
  sky_light_factor: number;
  water_fog_color: number;
  water_fog_start_distance: number;
  water_fog_end_distance: number;
}

export interface VisualTrack {
  field: keyof VisualAttributes;
  period: number;
  modifier: 'multiply' | 'override';
  keyframes: { ticks: number; value: number }[];
}

export interface BiomeDef {
  temperature: number;
  downfall: number;
  effects: Partial<VisualAttributes> & {
    waterFogMultiplier?: number;
    water_color: number;
    grass_color?: number;
    foliage_color?: number;
    grass_color_modifier?: 'none' | 'dark_forest' | 'swamp';
  };
}

export type BiomeMap = Record<string, BiomeDef>;

export interface DimensionDef {
  hasSkyLight: boolean;
  cardinalLight: 'default' | 'nether';
  visual: VisualAttributes;
  tracks: VisualTrack[];
  sky: 'normal' | 'nether' | 'end';
  defaultBiome: string;
}

export type DimensionMap = Record<string, DimensionDef>;

export { normalizeId } from './resourceId.js';

export * from './world.js';
export * from './dimensionId.js';
export * from './worldName.js';
export * from './chunkCoordinate.js';
export { parseBiomeMap, parseDimensionMap } from './biomes.js';
