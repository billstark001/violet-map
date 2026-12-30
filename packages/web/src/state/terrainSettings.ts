import type { FogBand, TerrainViewSettings } from '../view/terrainView';

export type TerrainScope = 'device' | 'dimension';

type Patch = Partial<TerrainViewSettings>;

export const FOG_MIN = -128;
export const FOG_MAX = 4096;
export const ONLINE_MAX = 160; // Legacy maximum full radius (32) plus additional distance (128).
export const HORIZON_MAX = 256;

function factory(mobile: boolean, dimension: string, hasTopMap: boolean): TerrainViewSettings {
  const distant = !mobile && dimension === 'minecraft:overworld' && hasTopMap;
  return {
    fullRadius: mobile ? 4 : 8,
    onlineRadius: mobile ? 12 : 20,
    distantTerrain: distant,
    horizonRadius: mobile ? 48 : 96,
    fogMode: distant ? 'distant' : 'vanilla',
    airFog: { enabled: true, near: 0, far: 1024 },
    edgeFog: { enabled: true, near: mobile ? 160 : 288, far: mobile ? 192 : 320 },
  };
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
}

function integer(value: unknown, min: number, max: number) {
  return typeof value === 'number' && Number.isFinite(value)
    ? Math.max(min, Math.min(max, Math.round(value)))
    : undefined;
}

function readBand(raw: unknown, min: number): FogBand | undefined {
  const band = record(raw);
  const near = integer(band.near, min, FOG_MAX - 1);
  const far = integer(band.far, 1, FOG_MAX);
  if (typeof band.enabled !== 'boolean' || near === undefined || far === undefined) return;
  return { enabled: band.enabled, near, far: Math.max(near + 1, far) };
}

function readPatch(raw: unknown): Patch {
  const value = record(raw);
  const patch: Patch = {};
  const full = integer(value.fullRadius, 2, 32);
  const online = integer(value.onlineRadius, 2, ONLINE_MAX);
  const horizon = integer(value.horizonRadius, 2, HORIZON_MAX);
  const airFog = readBand(value.airFog, FOG_MIN);
  const edgeFog = readBand(value.edgeFog, 0);
  if (full !== undefined) patch.fullRadius = full;
  if (online !== undefined) patch.onlineRadius = online;
  if (horizon !== undefined) patch.horizonRadius = horizon;
  if (airFog) patch.airFog = airFog;
  if (edgeFog) patch.edgeFog = edgeFog;
  if (typeof value.distantTerrain === 'boolean') patch.distantTerrain = value.distantTerrain;
  if (value.fogMode === 'vanilla' || value.fogMode === 'distant' || value.fogMode === 'custom')
    patch.fogMode = value.fogMode;
  return patch;
}

function legacyDistances(full: unknown, extra: unknown, base: TerrainViewSettings): Patch {
  const radius = integer(full, 2, 32);
  const additional = integer(extra, 0, 128);
  if (radius === undefined && additional === undefined) return {};
  return {
    ...(radius === undefined ? {} : { fullRadius: radius }),
    onlineRadius: Math.min(
      ONLINE_MAX,
      (radius ?? base.fullRadius) + (additional ?? Math.max(0, base.onlineRadius - base.fullRadius)),
    ),
  };
}

function queryFields(params: URLSearchParams, base: TerrainViewSettings): Patch {
  const number = (key: string) => {
    const text = params.get(key);
    return text?.trim() && Number.isFinite(Number(text)) ? Number(text) : undefined;
  };
  const bool = (key: string) => {
    const text = params.get(key);
    if (text === 'true' || text === '1') return true;
    if (text === 'false' || text === '0') return false;
  };
  const band = (key: 'airFog' | 'edgeFog') => {
    const enabled = bool(key + 'Enabled');
    const near = number(key + 'Near');
    const far = number(key + 'Far');
    if (enabled === undefined && near === undefined && far === undefined) return;
    return { enabled: enabled ?? base[key].enabled, near: near ?? base[key].near, far: far ?? base[key].far };
  };
  const fullRadius = number('fullRadius');
  const onlineRadius = number('onlineRadius');
  const viewDistance = fullRadius === undefined ? number('viewDistance') : undefined;
  const lodDistance = onlineRadius === undefined ? number('lodDistance') : undefined;
  const oldLink = viewDistance !== undefined || lodDistance !== undefined;
  return {
    ...(oldLink
      ? ({
          ...legacyDistances(fullRadius ?? viewDistance, lodDistance, base),
          distantTerrain: false,
          fogMode: 'vanilla',
        } as const)
      : {}),
    ...readPatch({
      fullRadius,
      onlineRadius,
      horizonRadius: number('horizonRadius'),
      distantTerrain: bool('distantTerrain'),
      fogMode: params.get('fogMode'),
      airFog: band('airFog'),
      edgeFog: band('edgeFog'),
    }),
  };
}

function withRadius(value: TerrainViewSettings): TerrainViewSettings {
  return { ...value, onlineRadius: Math.max(value.fullRadius, value.onlineRadius) };
}

/** The profile belongs to one device class. A tuple key also handles world names
 * containing punctuation, including names that collide with Object properties. */
export function terrainPreferences(saved: Record<string, unknown>, params: URLSearchParams, mobile: boolean) {
  const raw = record(saved.terrainView);
  const migrated = legacyDistances(saved.viewDistance, saved.lodDistance, factory(mobile, '', false));
  let defaults: Patch =
    raw.version === 1
      ? readPatch(raw.defaults)
      : migrated.onlineRadius === undefined
        ? {}
        : { ...migrated, distantTerrain: false, fogMode: 'vanilla' };
  const overrides = new Map<string, Patch>();
  if (raw.version === 1)
    for (const [key, value] of Object.entries(record(raw.dimensions))) {
      const patch = readPatch(value);
      if (Object.keys(patch).length) overrides.set(key, patch);
    }
  // The link is shared across the session. Edits to its fields belong only to
  // the current world and dimension and must never enter the saved profile.
  const sessions = new Map<string, Patch>();
  const read = (world: string, dimension: string, hasTopMap: boolean) => {
    const key = JSON.stringify([world, dimension]);
    const device = withRadius({ ...factory(mobile, dimension, hasTopMap), ...defaults });
    const local = overrides.get(key) ?? {};
    const saved = withRadius({ ...device, ...local });
    const url = { ...queryFields(params, saved), ...sessions.get(key) };
    return { key, device, local, url, hasSessionEdits: sessions.has(key), value: withRadius({ ...saved, ...url }) };
  };
  return {
    read,
    update(scope: TerrainScope, current: ReturnType<typeof read>, input: Patch) {
      const patch = readPatch(input);
      if (scope === 'device') {
        defaults = { ...defaults, ...patch };
        return;
      }
      const session = sessions.get(current.key) ?? {};
      for (const key of Object.keys(patch) as (keyof Patch)[]) {
        if (!(key in current.url)) continue;
        Object.assign(session, { [key]: patch[key] });
        delete patch[key];
      }
      if (Object.keys(session).length) sessions.set(current.key, session);
      if (Object.keys(patch).length) overrides.set(current.key, { ...current.local, ...patch });
    },
    updateLegacy(full: number | undefined, extra: number | undefined, current: ReturnType<typeof read>) {
      const patch = legacyDistances(full, extra, current.device);
      const temporary = legacyDistances(full, extra, current.value);
      for (const key of ['fullRadius', 'onlineRadius'] as const) {
        if (patch[key] === undefined) continue;
        if (key in current.url) sessions.set(current.key, { ...sessions.get(current.key), [key]: temporary[key] });
        else defaults[key] = patch[key];
      }
    },
    reset(scope: TerrainScope, key: string) {
      if (scope === 'device') defaults = {};
      else {
        overrides.delete(key);
        sessions.delete(key);
      }
    },
    persist(profile: Record<string, unknown>) {
      profile.terrainView = { version: 1, defaults, dimensions: Object.fromEntries(overrides) };
      // Older readers can still use the device default, without leaking URL or per-world edits.
      const device = withRadius({ ...factory(mobile, '', false), ...defaults });
      profile.viewDistance = device.fullRadius;
      profile.lodDistance = device.onlineRadius - device.fullRadius;
    },
  };
}
