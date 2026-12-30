import { signal } from '@preact/signals';
import {
  WORLD_MIN_Y,
  WORLD_MAX_Y,
  TOP_CLIP_STEP,
  normalizeTopClipRange,
  type TopClipRange,
} from '../view/worldGeometry';
import type { ViewMode } from '../render/viewerEngine';
import { FRAME_RATES, RENDER_SCALES, type FrameSettings } from '../render/framePacing';
import { SCHEDULER_PRESETS, type SchedulerPreset } from '../scheduling/profiles';
import type { TerrainViewSettings } from '../view/terrainView';
import { terrainPreferences, type TerrainScope } from './terrainSettings';

export type DiagnosticDetail = 'off' | 'simple' | 'standard' | 'detailed';

export const SETTINGS_STORAGE_KEY = 'violet-map:settings';
const mobileDefaults = {
  schedulerPreset: 'low',
  renderScale: 'auto',
  frameRate: '30',
  idleThrottle: true,
} as const satisfies Partial<ViewerSettings>;
const profileKeys = Object.keys(mobileDefaults);

export interface ViewerSettings extends FrameSettings {
  world: string;
  overlayMapId: string;
  overlaysEnabled: boolean;
  dimension: string;
  terrainView: TerrainViewSettings;
  viewDistance: number;
  lodDistance: number;
  fastMoveMultiplier: number;
  alwaysFast: boolean;
  inertiaEnabled: boolean;
  viewMode: ViewMode;
  topClipRange: TopClipRange;
  timeOfDay: number;
  debugLoggingEnabled: boolean;
  diagnosticDetail: DiagnosticDetail;
  schedulerPreset: SchedulerPreset;
  idbCacheEnabled: boolean;
  resourceCacheEnabled: boolean;
}

type SettingsStorage = Pick<Storage, 'getItem' | 'setItem'>;

function record(value: unknown): Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
}

export function defaultTopClipRange(dimension: string): TopClipRange {
  if (dimension === 'minecraft:the_nether') return { minY: WORLD_MIN_Y, maxY: 96 };
  if (dimension === 'minecraft:overworld') return { minY: 16, maxY: WORLD_MAX_Y };
  return { minY: WORLD_MIN_Y, maxY: WORLD_MAX_Y };
}

/** Query overrides are session-local. Saved values retain their existing keys
 * and per-dimension clip ranges; unavailable or malformed storage is harmless. */
export function createSettingsStore(search: string, storage: SettingsStorage | null, mobile = false) {
  const params = new URLSearchParams(search);
  const read = () => {
    try {
      return record(JSON.parse(storage?.getItem(SETTINGS_STORAGE_KEY) ?? '{}'));
    } catch {
      return {};
    }
  };
  const saved = read();
  const defaults = mobile
    ? mobileDefaults
    : ({
        schedulerPreset: 'medium',
        renderScale: 'auto',
        frameRate: 'native',
        idleThrottle: false,
      } as const);
  // Earlier versions persisted desktop defaults even on the first phone visit.
  // Keep world, language and other preferences shared across input profiles.
  if (mobile) {
    const profile = record(saved.mobile);
    for (const key of profileKeys) saved[key] = profile[key];
  }
  const string = (key: string, fallback: string) =>
    params.get(key) ?? (typeof saved[key] === 'string' ? saved[key] : fallback);
  const bool = (key: string, fallback: boolean) => {
    const query = params.get(key);
    return query !== null ? query === 'true' || query === '1' : typeof saved[key] === 'boolean' ? saved[key] : fallback;
  };
  const number = (key: string, fallback: number, min: number, max: number) => {
    const query = params.get(key);
    const candidate = query !== null && query.trim() !== '' ? Number(query) : saved[key];
    const value = typeof candidate === 'number' && Number.isFinite(candidate) ? candidate : fallback;
    return Math.max(min, Math.min(max, value));
  };
  const choice = <T extends string>(key: string, fallback: T, choices: readonly T[]): T => {
    const value = string(key, fallback);
    return choices.includes(value as T) ? (value as T) : fallback;
  };
  const rangeFor = (dimension: string) => {
    const fallback = defaultTopClipRange(dimension);
    if (params.has('topClipMinY') || params.has('topClipMaxY')) {
      const coordinate = (key: string, fallback: number) => {
        const query = params.get(key);
        const value = query !== null && query.trim() !== '' ? Number(query) : NaN;
        return Number.isFinite(value) ? value : fallback;
      };
      return normalizeTopClipRange(
        {
          minY: coordinate('topClipMinY', fallback.minY),
          maxY: coordinate('topClipMaxY', fallback.maxY),
        },
        TOP_CLIP_STEP,
      );
    }
    const range = record(record(read().topClipRanges)[dimension]);
    return typeof range.minY === 'number' &&
      Number.isFinite(range.minY) &&
      typeof range.maxY === 'number' &&
      Number.isFinite(range.maxY)
      ? normalizeTopClipRange({ minY: range.minY, maxY: range.maxY }, TOP_CLIP_STEP)
      : fallback;
  };
  const dimension = string('dimension', 'minecraft:overworld');
  const world = string('world', '');
  const terrain = terrainPreferences(mobile ? record(saved.mobile) : saved, params, mobile);
  let hasTopMap = false;
  const terrainFields = (world: string, dimension: string) => {
    const terrainView = terrain.read(world, dimension, hasTopMap).value;
    return {
      terrainView,
      viewDistance: terrainView.fullRadius,
      lodDistance: terrainView.onlineRadius - terrainView.fullRadius,
    };
  };
  const state = signal<ViewerSettings>({
    world,
    overlayMapId: string('overlayMapId', ''),
    overlaysEnabled: bool('overlaysEnabled', true),
    dimension,
    ...terrainFields(world, dimension),
    renderScale: choice('renderScale', defaults.renderScale, RENDER_SCALES),
    frameRate: choice('frameRate', defaults.frameRate, FRAME_RATES),
    idleThrottle: bool('idleThrottle', defaults.idleThrottle),
    fastMoveMultiplier: number('fastMoveMultiplier', 4, 1, 16),
    alwaysFast: bool('alwaysFast', false),
    inertiaEnabled: bool('inertiaEnabled', false),
    viewMode: choice('viewMode', 'perspective', ['perspective', 'topPerspective', 'topOrthographic']),
    topClipRange: rangeFor(dimension),
    timeOfDay: number('timeOfDay', 0, 0, 1),
    debugLoggingEnabled: bool('debugLoggingEnabled', false),
    diagnosticDetail: choice('diagnosticDetail', 'standard', ['off', 'simple', 'standard', 'detailed']),
    schedulerPreset: choice('schedulerPreset', defaults.schedulerPreset, SCHEDULER_PRESETS),
    idbCacheEnabled: bool('idbCacheEnabled', true),
    resourceCacheEnabled: bool('resourceCacheEnabled', true),
  });
  const controls = ({ world, dimension }: ViewerSettings) => terrain.read(world, dimension, hasTopMap);
  const refresh = () => {
    const previous = state.peek();
    state.value = { ...previous, ...terrainFields(previous.world, previous.dimension) };
  };
  return {
    state,
    terrainControls: () => controls(state.value),
    setTopMapAvailable(available: boolean) {
      if (available === hasTopMap) return;
      hasTopMap = available;
      refresh();
    },
    updateTerrain(patch: Partial<TerrainViewSettings>, scope: TerrainScope = 'dimension') {
      terrain.update(scope, controls(state.peek()), patch);
      refresh();
    },
    resetTerrain(scope: TerrainScope = 'dimension') {
      terrain.reset(scope, controls(state.peek()).key);
      refresh();
    },
    /** Keep explicit world and dimension choices when restoring device defaults. */
    resetGraphics() {
      const previous = state.peek();
      terrain.reset('device', controls(previous).key);
      state.value = { ...previous, ...defaults, ...terrainFields(previous.world, previous.dimension) };
    },
    /** Apply related settings atomically; dimension changes restore that dimension's clip range. */
    update(patch: Partial<Omit<ViewerSettings, 'terrainView'>>): void {
      const previous = state.peek();
      const nextWorld = patch.world ?? previous.world;
      const nextDimension = patch.dimension ?? previous.dimension;
      const changed = nextWorld !== previous.world || nextDimension !== previous.dimension;
      if (changed) hasTopMap = false;
      const distances = patch.viewDistance !== undefined || patch.lodDistance !== undefined;
      if (distances)
        terrain.updateLegacy(patch.viewDistance, patch.lodDistance, terrain.read(nextWorld, nextDimension, hasTopMap));
      state.value = {
        ...previous,
        ...patch,
        ...(changed || distances ? terrainFields(nextWorld, nextDimension) : {}),
        ...(patch.dimension !== undefined && patch.dimension !== previous.dimension
          ? { topClipRange: rangeFor(patch.dimension) }
          : {}),
      };
    },
    /** Persist only fields that were not overridden by the startup URL. */
    persist(worldsLoaded: boolean): void {
      const value = state.value;
      const previous = read();
      const next = { ...previous };
      const profile = mobile ? (next.mobile = record(previous.mobile)) : next;
      for (const [key, field] of Object.entries(value)) {
        if (
          key === 'topClipRange' ||
          key === 'terrainView' ||
          key === 'viewDistance' ||
          key === 'lodDistance' ||
          params.has(key)
        )
          continue;
        if (key === 'world' && !value.world && !worldsLoaded) continue;
        if (profileKeys.includes(key)) profile[key] = field;
        else if (key === 'world' && !value.world) delete next.world;
        else next[key] = field;
      }
      terrain.persist(profile);
      if (!params.has('topClipMinY') && !params.has('topClipMaxY'))
        next.topClipRanges = { ...record(previous.topClipRanges), [value.dimension]: value.topClipRange };
      try {
        storage?.setItem(SETTINGS_STORAGE_KEY, JSON.stringify(next));
      } catch {
        /* restricted storage */
      }
    },
  };
}
