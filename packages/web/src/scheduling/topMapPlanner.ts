import { horizontalFrustum } from './viewportProjection';
import type { ViewState } from '../view/state';
import { TOP_MAP_MAX_RADIUS_BLOCKS } from './topMapPolicy';
import { TOP_MAP_TILE_BLOCKS } from '@violet-map/core/formats/top-map';
import type { RegionCoordinate, TileCoverage } from '../view/topMapCoverage';

export interface RegionBounds {
  minRx: number;
  maxRx: number;
  minRz: number;
  maxRz: number;
}

/** Enumerate visible regions using the smaller of the view grid and manifest. */
function* candidateRegionCoords(
  regions: ReadonlyMap<string, RegionCoordinate>,
  bounds: RegionBounds,
): Generator<RegionCoordinate> {
  const width = bounds.maxRx - bounds.minRx + 1;
  const height = bounds.maxRz - bounds.minRz + 1;
  if (width <= 0 || height <= 0) return;
  if (width * height <= regions.size) {
    for (let rz = bounds.minRz; rz <= bounds.maxRz; rz++) {
      for (let rx = bounds.minRx; rx <= bounds.maxRx; rx++) {
        const region = regions.get(`${rx},${rz}`);
        if (region) yield region;
      }
    }
    return;
  }
  for (const region of regions.values()) {
    if (
      region.rx >= bounds.minRx &&
      region.rx <= bounds.maxRx &&
      region.rz >= bounds.minRz &&
      region.rz <= bounds.maxRz
    )
      yield region;
  }
}

export interface TopMapPlanInput {
  bounds: RegionBounds;
  viewport?: { width: number; height: number };
  flight?: (x: number, z: number) => 'visible' | 'margin' | null;
  coverage?: ReadonlyMap<string, TileCoverage>;
  cameraX: number;
  cameraZ: number;
  maxDistanceBlocks?: number;
  limit: number;
  mode: 'perspective' | 'top';
  zoom: number;
}

/** Conservative horizontal cone. A steep view can see ground in every
 * direction. Use the closest point on a tile for the circular range test. */
export function flightTileVisibility(view: ViewState, radius: number, aheadX: number, aheadZ: number) {
  const { position, projection } = view;
  if (projection.kind !== 'perspective') return;
  const half = TOP_MAP_TILE_BLOCKS / 2;
  const inView = horizontalFrustum(view, half);
  const nearest = (x: number, z: number) =>
    Math.hypot(Math.max(0, Math.abs(x) - half), Math.max(0, Math.abs(z) - half));
  return (x: number, z: number) => {
    const dx = x - position.x,
      dz = z - position.z;
    const distance = nearest(dx, dz);
    if (distance <= radius && (!inView || inView(dx, dz))) return 'visible' as const;
    // Retain the immediate neighborhood for reversals. Only prefetch beyond
    // it at the frustum edges or along the actual direction of translation.
    if (
      distance <= Math.min(radius, half) ||
      (distance <= radius + 64 && (!inView || inView(dx, dz, 64))) ||
      (distance > radius && nearest(dx - aheadX, dz - aheadZ) <= radius)
    )
      return 'margin' as const;
    return null;
  };
}

/** Geometry-independent demand: clipped, ranked and bounded before any IO or GPU allocation. */
export function planTopMapTiles(regions: ReadonlyMap<string, RegionCoordinate>, input: TopMapPlanInput) {
  const maxDistance = Number.isFinite(input.maxDistanceBlocks) ? Math.max(0, input.maxDistanceBlocks!) : Infinity;
  const halfDiagonal = (TOP_MAP_TILE_BLOCKS * Math.SQRT2) / 2;
  const candidates = [];
  for (const region of candidateRegionCoords(regions, input.bounds)) {
    if (input.coverage?.get(region.key)?.key === '*') continue;
    const x = region.rx * TOP_MAP_TILE_BLOCKS + TOP_MAP_TILE_BLOCKS / 2;
    const z = region.rz * TOP_MAP_TILE_BLOCKS + TOP_MAP_TILE_BLOCKS / 2;
    const distance = Math.hypot(x - input.cameraX, z - input.cameraZ);
    if (distance + halfDiagonal > maxDistance) continue;
    // The padded search area includes an extra tile for panning. On a
    // narrow screen these can be nearer than tiles at the visible ends.
    const flight = input.flight?.(x, z);
    if (flight === null) continue;
    const visible =
      flight !== undefined
        ? flight === 'visible'
        : !input.viewport ||
          (Math.abs(x - input.cameraX) * 2 < input.viewport.width + TOP_MAP_TILE_BLOCKS &&
            Math.abs(z - input.cameraZ) * 2 < input.viewport.height + TOP_MAP_TILE_BLOCKS);
    // Beyond the cylindrical fog cutoff only the silhouette can contribute.
    const step =
      !visible && input.mode === 'perspective' && (!flight || distance > TOP_MAP_TILE_BLOCKS)
        ? 8
        : topMapLodStep(distance, input.mode, input.zoom);
    candidates.push({ ...region, visible, distance, step });
  }
  candidates.sort(
    (a, b) => Number(b.visible) - Number(a.visible) || a.distance - b.distance || a.rx - b.rx || a.rz - b.rz,
  );
  return candidates.slice(0, Math.max(0, Math.floor(input.limit)));
}

export function topMapLodStep(distance: number, mode: TopMapPlanInput['mode'], zoom: number): number {
  if (mode === 'perspective') return distance <= 32 * 16 ? 2 : distance <= 128 * 16 ? 4 : 8;
  return zoom >= 2.25 ? 2 : zoom >= 1.15 ? 4 : 8;
}

export function topMapViewMetrics(view: ViewState, perspectiveRadius = TOP_MAP_MAX_RADIUS_BLOCKS) {
  if (view.mode === 'perspective') return { width: perspectiveRadius * 2, height: perspectiveRadius * 2, zoom: 1 };
  const projection = view.projection;
  if (projection.kind === 'orthographic') {
    const height = (projection.top - projection.bottom) / projection.zoom;
    return { width: (projection.right - projection.left) / projection.zoom, height, zoom: projection.zoom };
  }
  const height = (2 * Math.max(1, view.position.y) * Math.tan(projection.fovYRadians * 0.5)) / projection.zoom;
  return { width: height * projection.aspect, height, zoom: TOP_MAP_TILE_BLOCKS / Math.max(1, height) };
}
