import type { BiomeMap, DimensionMap, VisualAttributes } from './domain.js';

const VISUAL_COLORS = [
  'sky_color',
  'fog_color',
  'water_fog_color',
  'sky_light_color',
  'ambient_light_color',
  'block_light_tint',
] as const satisfies readonly (keyof VisualAttributes)[];
const VISUAL_NUMBERS = [
  'fog_start_distance',
  'fog_end_distance',
  'sky_light_factor',
  'water_fog_start_distance',
  'water_fog_end_distance',
] as const satisfies readonly (keyof VisualAttributes)[];
const COLOR_FIELDS = [...VISUAL_COLORS, 'water_color', 'grass_color', 'foliage_color'] as const;
const NUMERIC_FIELDS = [...VISUAL_NUMBERS, 'waterFogMultiplier'] as const;
const GRASS_MODIFIERS = new Set(['none', 'dark_forest', 'swamp']);

function record(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === 'object' && !Array.isArray(value);
}

function rgb(value: unknown) {
  return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 0xffffff;
}

/** Reject legacy files, missing channels and unusable time spans before a
 * frame can read undefined values or interpolate across a zero-length span. */
export function parseDimensionMap(value: unknown): DimensionMap {
  if (!record(value)) throw new TypeError('dimensions must be an object');
  for (const [name, dim] of Object.entries(value)) {
    const visual = record(dim) ? dim.visual : undefined;
    if (
      !record(dim) ||
      typeof dim.hasSkyLight !== 'boolean' ||
      (dim.cardinalLight !== 'default' && dim.cardinalLight !== 'nether') ||
      (dim.sky !== 'normal' && dim.sky !== 'nether' && dim.sky !== 'end') ||
      typeof dim.defaultBiome !== 'string' ||
      !dim.defaultBiome ||
      !record(visual) ||
      !VISUAL_COLORS.every((key) => rgb(visual[key])) ||
      !VISUAL_NUMBERS.every((key) => Number.isFinite(visual[key])) ||
      !Array.isArray(dim.tracks)
    )
      throw new TypeError(`invalid dimension definition: ${name}. Re-import the client and republish resources.`);
    for (const track of dim.tracks) {
      const color = VISUAL_COLORS.some((key) => key === track?.field);
      if (
        (!color && !VISUAL_NUMBERS.some((key) => key === track?.field)) ||
        !Number.isSafeInteger(track.period) ||
        track.period <= 0 ||
        (track.modifier !== 'multiply' && track.modifier !== 'override') ||
        !Array.isArray(track.keyframes) ||
        !track.keyframes.length
      )
        throw new TypeError(`invalid dimension track: ${name}`);
      let previous = -1;
      for (const keyframe of track.keyframes) {
        if (
          !Number.isSafeInteger(keyframe?.ticks) ||
          keyframe.ticks <= previous ||
          keyframe.ticks >= track.period ||
          !(color ? rgb(keyframe.value) : Number.isFinite(keyframe.value))
        )
          throw new TypeError(`invalid dimension keyframe: ${name}.${track.field}`);
        previous = keyframe.ticks;
      }
    }
  }
  return value as DimensionMap;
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
    for (const key of NUMERIC_FIELDS) {
      if (key in effects && !Number.isFinite(effects[key]))
        throw new TypeError(`invalid biome attribute: ${name}.${key}`);
    }
    for (const field of COLOR_FIELDS) {
      const color = effects[field];
      if (color === undefined && field !== 'water_color') continue;
      if (!rgb(color)) throw new TypeError(`invalid biome color: ${name}.${field}`);
    }
    if (
      effects.grass_color_modifier !== undefined &&
      (typeof effects.grass_color_modifier !== 'string' || !GRASS_MODIFIERS.has(effects.grass_color_modifier))
    )
      throw new TypeError(`invalid grass color modifier: ${name}`);
  }
  return value as BiomeMap;
}
