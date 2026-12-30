import type { BiomeMap, DimensionDef, VisualAttributes, VisualTrack } from '@violet-map/core/domain';
import type { Climate } from '../worker/protocol';
import type { Rgb } from './display';

interface ClimateSource {
  climateAt(cx: number, cz: number): Climate | undefined;
}

const kernel = [0, 1, 4, 6, 4, 1, 0];

function axis(pos: number) {
  const center = pos / 4 - 0.5;
  const base = Math.floor(center);
  const f = center - base;
  const weights: number[] = [];
  for (let i = 0; i < 6; i++) weights.push((kernel[i + 1] * (1 - f) + kernel[i] * f) / 16);
  return { start: base - 2, weights };
}

// A six-cell kernel crosses two or three chunks on each horizontal axis.
function spans({ start, weights }: ReturnType<typeof axis>) {
  const result = [];
  for (let i = 0; i < weights.length;) {
    const chunk = Math.floor((start + i) / 4);
    const first = i;
    const end = Math.min(weights.length, i + 4 - ((start + i) & 3));
    let weight = 0;
    while (i < end) weight += weights[i++];
    result.push({ chunk, first, end, weight });
  }
  return result;
}

// Climate objects are immutable worker/cache snapshots. Replacement and
// eviction retire the corresponding lookup without coordinate invalidation.
const verticalSlots = new WeakMap<Climate, Int16Array | null>();

function fillMissingY(column: Climate) {
  const cached = verticalSlots.get(column);
  if (cached !== undefined) return cached;
  const { samples } = column;
  if (!samples.includes(' ')) {
    verticalSlots.set(column, null);
    return null;
  }

  // At most 1024 rows. The first pass stores the nearest measured row
  // below, the second replaces it with the closest palette slot. Ties go
  // down. A vertical line without a single measurement retains slot zero.
  const rows = samples.length / 16;
  const slots = new Int16Array(samples.length);
  for (let xz = 0; xz < 16; xz++) {
    let lower = -1;
    for (let y = 0; y < rows; y++) {
      const index = y * 16 + xz;
      if (samples.charCodeAt(index) !== 32) lower = y;
      slots[index] = lower;
    }
    let upper = -1;
    for (let y = rows - 1; y >= 0; y--) {
      const index = y * 16 + xz;
      lower = slots[index];
      if (lower === y) upper = y;
      const nearest = lower < 0 || (upper >= 0 && upper - y < y - lower) ? upper : lower;
      slots[index] = nearest < 0 ? 0 : samples.charCodeAt(nearest * 16 + xz) - 32;
    }
  }
  verticalSlots.set(column, slots);
  return slots;
}

// Count raw sample positions before filling. Unknown stage is valid input
// when the column actually carries a biome. An unavailable column need not
// be downloaded merely to complete the fog kernel.
export interface BiomeSamples {
  valid: number;
  unknown: number;
  missing: number;
  unavailable: number;
}

// Visit each column once, summing local palette indices before resolving
// biome names. Uniform columns contribute one weight regardless of height.
function sampleClimate(source: ClimateSource | null, home: string, x: number, y: number, z: number) {
  const samples = new Map<string, number>();
  const biomeSamples: BiomeSamples = { valid: 0, unknown: 0, missing: 0, unavailable: 0 };
  if (!source) return { samples: samples.set(home, 1), wet: false, biomeSamples };
  const xs = axis(x),
    ys = axis(y),
    zs = axis(z);
  const zSpans = spans(zs);
  let wet = false;
  for (const a of spans(xs))
    for (const c of zSpans) {
      const column = source.climateAt(a.chunk, c.chunk);
      if (a.chunk === Math.floor(x / 16) && c.chunk === Math.floor(z / 16)) wet = underwater(column, x, y, z);
      const count = (a.end - a.first) * (c.end - c.first) * ys.weights.length;
      if (!column) {
        biomeSamples.unavailable += count;
        continue;
      }
      if (column.biomesGenerated === false || !column.palette.length) {
        biomeSamples.missing += count;
        continue;
      }
      const provenance = column.biomesGenerated ? 'valid' : 'unknown';
      if (!column.samples) {
        biomeSamples[provenance] += count;
        const id = column.palette[0];
        samples.set(id, (samples.get(id) ?? 0) + a.weight * c.weight);
        continue;
      }
      // ASCII space means missing data. Palette slots start at '!'.
      const filled = fillMissingY(column);
      let missing = 0;
      const local = new Array<number>(column.palette.length + 1).fill(0);
      for (let j = 0; j < ys.weights.length; j++) {
        const row = Math.max(0, Math.min(column.samples.length / 16 - 1, ys.start + j - column.minY / 4));
        for (let k = c.first; k < c.end; k++) {
          const offset = row * 16 + ((zs.start + k) & 3) * 4;
          const weight = ys.weights[j] * zs.weights[k];
          for (let i = a.first; i < a.end; i++) {
            const index = offset + ((xs.start + i) & 3);
            const raw = column.samples.charCodeAt(index) - 32;
            if (!raw) missing++;
            const slot = raw || filled?.[index] || 0;
            local[slot >= 0 && slot < local.length ? slot : 0] += weight * xs.weights[i];
          }
        }
      }
      biomeSamples.missing += missing;
      biomeSamples[provenance] += count - missing;
      for (let i = 1; i < local.length; i++) {
        if (!local[i]) continue;
        const id = column.palette[i - 1];
        samples.set(id, (samples.get(id) ?? 0) + local[i]);
      }
    }
  let total = 0;
  for (const weight of samples.values()) total += weight;
  if (!total) samples.set(home, 1);
  else if (total !== 1) for (const [id, weight] of samples) samples.set(id, weight / total);
  return { samples, wet, biomeSamples };
}

function amountAt(runs: string, index: number) {
  let lo = 0,
    hi = runs.length / 3;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1,
      i = mid * 3;
    const code = runs.charCodeAt(i + 1);
    const start = (runs.charCodeAt(i) - 32) * 4096 + (code & 4095);
    if (index < start) hi = mid;
    else if (index >= start + runs.charCodeAt(i + 2) - 32) lo = mid + 1;
    else return code >>> 12;
  }
  return 0;
}

function underwater(column: Climate | undefined, x: number, y: number, z: number) {
  if (!column?.water) return false;
  const index = (Math.floor(y) - column.minY) * 256 + (Math.floor(z) & 15) * 16 + (Math.floor(x) & 15);
  const amount = amountAt(column.water, index);
  return amount > 0 && (y - Math.floor(y) < amount / 9 || amountAt(column.water, index + 256) > 0);
}

function channel(value: number, shift: number) {
  return ((value >>> shift) & 255) / 255;
}

function timed(track: VisualTrack, ticks: number, base: number, component?: number) {
  const { keyframes, period } = track;
  const t = ((ticks % period) + period) % period;
  const i = keyframes.findIndex((k) => k.ticks > t);
  const a = keyframes[i < 1 ? keyframes.length - 1 : i - 1],
    b = keyframes[i < 0 ? 0 : i];
  const left = i === 0 ? a.ticks - period : a.ticks;
  const right = i < 0 ? b.ticks + period : b.ticks;
  const read = (v: number) => (component === undefined ? v : channel(v, component));
  const mix = (t - left) / (right - left);
  const value = read(a.value) * (1 - mix) + read(b.value) * mix;
  return track.modifier === 'multiply' ? base * value : value;
}

export function environmentAt(
  dim: DimensionDef,
  biomes: BiomeMap,
  source: ClimateSource | null,
  pos: { x: number; y: number; z: number },
  time: number,
) {
  const { x, y, z } = pos;
  const home = dim.defaultBiome;
  const { samples, wet, biomeSamples } = sampleClimate(source, home, x, y, z);
  // UI time zero is local noon, Minecraft time zero is sunrise.
  const ticks = (time + 0.25) * 24000;
  const sample = (field: keyof VisualAttributes, shift?: number) => {
    let result = 0;
    for (const [id, weight] of samples) {
      const effects = (biomes[id] ?? biomes[home])?.effects;
      let value = effects?.[field] ?? dim.visual[field];
      if (field === 'water_fog_end_distance') value *= effects?.waterFogMultiplier ?? 1;
      result += weight * (shift === undefined ? value : channel(value, shift));
    }
    for (const track of dim.tracks) if (track.field === field) result = timed(track, ticks, result, shift);
    return result;
  };
  const rgb = (field: keyof VisualAttributes, scale = 1): Rgb => [
    sample(field, 16) * scale,
    sample(field, 8) * scale,
    sample(field, 0) * scale,
  ];
  const skyFactor = sample('sky_light_factor');
  const sky = rgb('sky_color');
  const fog = rgb(wet ? 'water_fog_color' : 'fog_color');
  return {
    wet,
    biomeSamples,
    ambient: rgb('ambient_light_color'),
    blockTint: rgb('block_light_tint'),
    skyLight: rgb('sky_light_color', skyFactor),
    sky,
    fogColor: fog,
    horizon: fog,
    clear: fog,
    envFogNear: sample(wet ? 'water_fog_start_distance' : 'fog_start_distance'),
    envFogFar: sample(wet ? 'water_fog_end_distance' : 'fog_end_distance'),
    timeOfDay: time,
    skyVisible: dim.sky === 'normal' && !wet,
    dayFactor: dim.sky === 'normal' ? Math.max(0, Math.min(1, Math.cos(time * Math.PI * 2) * 2 + 0.5)) : 0,
  };
}
