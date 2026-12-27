import type { BiomeMap, DimensionDef, VisualAttributes, VisualTrack } from '@violet-map/core/domain';
import type { Climate } from '../worker/protocol';
import type { Rgb } from './display';

interface ClimateSource {
  climateAt(cx: number, cz: number): Climate | undefined;
}

const kernel = [0, 1, 4, 6, 4, 1, 0];

function axis(pos: number) {
  const center = pos / 4 - 0.5;
  const f = center - Math.floor(center);
  return Array.from({ length: 6 }, (_, i) => ({
    cell: Math.floor(center) + i - 2,
    weight: (kernel[i + 1] * (1 - f) + kernel[i] * f) / 16,
  }));
}

// The spatial interpolator samples quart centers. Group by biome before
// evaluating any visual attributes. At most nine column lookups per camera.
function weights(source: ClimateSource | null, home: string, x: number, y: number, z: number) {
  const counts = new Map<string, number>();
  if (!source) return counts.set(home, 1);
  const xs = axis(x),
    ys = axis(y),
    zs = axis(z);
  const columns = new Map<number, Climate | undefined>();
  for (const a of xs)
    for (const c of zs) {
      const cx = Math.floor(a.cell / 4),
        cz = Math.floor(c.cell / 4);
      const slot = (cx - Math.floor(xs[0].cell / 4)) * 3 + cz - Math.floor(zs[0].cell / 4);
      if (!columns.has(slot)) columns.set(slot, source.climateAt(cx, cz));
      const column = columns.get(slot);
      const offset = (c.cell & 3) * 4 + (a.cell & 3);
      const horizontal = a.weight * c.weight;
      if (!column?.samples) {
        const id = column?.palette[0] ?? home;
        counts.set(id, (counts.get(id) ?? 0) + horizontal);
        continue;
      }
      for (const b of ys) {
        const row = Math.max(0, Math.min(column.samples.length / 16 - 1, b.cell - column.minY / 4));
        const id = column.palette[column.samples.charCodeAt(row * 16 + offset) - 33] ?? home;
        counts.set(id, (counts.get(id) ?? 0) + horizontal * b.weight);
      }
    }
  return counts;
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
  const samples = weights(source, home, x, y, z);
  const wet = underwater(source?.climateAt(Math.floor(x / 16), Math.floor(z / 16)), x, y, z);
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
