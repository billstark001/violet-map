import type { BiomeMap } from './domain.js';

const COLOR_FIELDS = [
  'sky_color',
  'fog_color',
  'water_fog_color',
  'sky_light_color',
  'ambient_light_color',
  'block_light_tint',
  'water_color',
  'grass_color',
  'foliage_color',
] as const;
const GRASS_MODIFIERS = new Set(['none', 'dark_forest', 'swamp']);

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

/** Validate editable biome metadata without dropping extension fields. Temperature
 * and downfall may exceed vanilla ranges; colormap sampling clamps them later.
 * Colors are opaque 24-bit RGB integers. Return the original validated object. */
export function parseBiomeMap(value: unknown): BiomeMap {
  if (!record(value)) throw new TypeError('biomes must be an object');
  for (const [name, biome] of Object.entries(value)) {
    if (
      !record(biome) ||
      !Number.isFinite(biome.temperature) ||
      !Number.isFinite(biome.downfall) ||
      !record(biome.effects)
    )
      throw new TypeError(`invalid biome definition: ${name}`);
    const effects = biome.effects;
    for (const key of [
      'fog_start_distance',
      'fog_end_distance',
      'sky_light_factor',
      'water_fog_start_distance',
      'water_fog_end_distance',
      'waterFogMultiplier',
    ]) {
      if (key in effects && !Number.isFinite(effects[key]))
        throw new TypeError(`invalid biome attribute: ${name}.${key}`);
    }
    for (const field of COLOR_FIELDS) {
      const color = effects[field];
      if (color === undefined && field !== 'water_color') continue;
      if (typeof color !== 'number' || !Number.isInteger(color) || color < 0 || color > 0xffffff)
        throw new TypeError(`invalid biome color: ${name}.${field}`);
    }
    if (
      effects.grass_color_modifier !== undefined &&
      (typeof effects.grass_color_modifier !== 'string' || !GRASS_MODIFIERS.has(effects.grass_color_modifier))
    )
      throw new TypeError(`invalid grass color modifier: ${name}`);
  }
  return value as BiomeMap;
}
