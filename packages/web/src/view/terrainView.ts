import { CHUNK_SIZE_BLOCKS } from './worldGeometry';

/** Fog distances are in blocks. A disabled band never contributes to visibility. */
export interface FogBand {
  enabled: boolean;
  near: number;
  far: number;
}

/** All three radii are measured from the camera in chunks. */
export interface TerrainViewSettings {
  fullRadius: number;
  onlineRadius: number;
  distantTerrain: boolean;
  horizonRadius: number;
  fogMode: 'vanilla' | 'distant' | 'custom';
  airFog: FogBand;
  edgeFog: FogBand;
}

export interface TerrainViewContext {
  activeRadiusChunks: number;
  hasTopMap: boolean;
  horizonCapChunks?: number;
  topView: boolean;
  wet: boolean;
  envFogNear: number;
  envFogFar: number;
}

export interface ResolvedTerrainView {
  onlineRadius: number;
  coverageBlocks: number;
  visibleBlocks: number;
  /** Separate from the planned radius, sampled only at the UI report interval. */
  tiles?: { ready: number; available: number; missing: number; overBudget: number };
  envFog: FogBand;
  edgeFog: FogBand;
  wet: boolean;
  topView: boolean;
  hasTopMap: boolean;
  coverageLimit: 'viewport' | 'disabled' | 'unavailable' | 'online' | 'budget' | 'horizon';
  visibleLimit: 'viewport' | 'terrain' | 'air' | 'water' | 'edge';
}

const disabled: FogBand = Object.freeze({ enabled: false, near: 0, far: 0 });

/** Resolve the planned horizon independently of individual tile arrivals. The
 * renderer and scheduler both consume the same two bands, including water. */
export function resolveTerrainView(settings: TerrainViewSettings, context: TerrainViewContext): ResolvedTerrainView {
  const { topView, wet, hasTopMap, activeRadiusChunks, horizonCapChunks } = context;
  const onlineRadius = Math.max(settings.fullRadius, Math.min(settings.onlineRadius, activeRadiusChunks));
  let radius = onlineRadius;
  let coverageLimit: ResolvedTerrainView['coverageLimit'];
  if (topView) coverageLimit = 'viewport';
  else if (!settings.distantTerrain) coverageLimit = 'disabled';
  else if (!hasTopMap) coverageLimit = 'unavailable';
  else if (settings.horizonRadius <= onlineRadius) coverageLimit = 'online';
  else {
    const horizon = Math.min(settings.horizonRadius, horizonCapChunks ?? settings.horizonRadius);
    radius = Math.max(onlineRadius, horizon);
    coverageLimit = horizon < settings.horizonRadius ? 'budget' : 'horizon';
  }
  const coverageBlocks = radius * CHUNK_SIZE_BLOCKS;
  let envFog: FogBand, edgeFog: FogBand;
  if (topView) {
    envFog = edgeFog = disabled;
  } else if (wet || settings.fogMode === 'vanilla') {
    envFog = { enabled: true, near: context.envFogNear, far: context.envFogFar };
    const width = Math.min(64, Math.max(4, coverageBlocks / 10));
    edgeFog = { enabled: true, near: coverageBlocks - width, far: coverageBlocks };
  } else if (settings.fogMode === 'distant') {
    envFog = { enabled: true, near: coverageBlocks * 0.35, far: coverageBlocks * 1.5 };
    edgeFog = { enabled: true, near: coverageBlocks * 0.85, far: coverageBlocks };
  } else {
    envFog = settings.airFog;
    edgeFog = settings.edgeFog;
  }
  let visibleBlocks = coverageBlocks;
  let visibleLimit: ResolvedTerrainView['visibleLimit'] = topView ? 'viewport' : 'terrain';
  if (edgeFog.enabled && edgeFog.far <= visibleBlocks) {
    visibleBlocks = edgeFog.far;
    visibleLimit = 'edge';
  }
  if (envFog.enabled && envFog.far <= visibleBlocks) {
    visibleBlocks = Math.max(0, envFog.far);
    visibleLimit = wet ? 'water' : 'air';
  }
  return {
    onlineRadius,
    coverageBlocks,
    visibleBlocks,
    envFog,
    edgeFog,
    wet,
    topView,
    hasTopMap,
    coverageLimit,
    visibleLimit,
  };
}

function transmission(band: FogBand, distance: number): number {
  if (!band.enabled) return 1;
  return 1 - Math.min(1, Math.max(0, (distance - band.near) / Math.max(0.0001, band.far - band.near)));
}

/** Same straight-line and capped cylindrical distances as map/terrain.wgsl.
 * Use distances to the nearest point of the bounds for conservative culling. */
export function fogVisibility(
  view: Pick<ResolvedTerrainView, 'envFog' | 'edgeFog'>,
  horizontal: number,
  vertical: number,
): number {
  return Math.min(
    transmission(view.envFog, Math.hypot(horizontal, vertical)),
    transmission(view.edgeFog, Math.max(horizontal, Math.abs(vertical))),
  );
}
