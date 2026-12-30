import { fogVisibility, type ResolvedTerrainView } from '../view/terrainView';
import type { ViewState } from '../view/state';
import { CHUNK_SIZE_BLOCKS } from '../view/worldGeometry';

const half = CHUNK_SIZE_BLOCKS / 2;

/** Project the horizontal extent of the frustum without assuming a terrain
 * height. Near vertical the camera can see in all horizontal directions. */
export function horizontalFrustum(view: ViewState, halfSize: number) {
  const { direction, projection } = view;
  const horizontal = Math.hypot(direction.x, direction.z);
  if (projection.kind !== 'perspective' || horizontal === 0) return null;
  const slope = Math.tan(projection.fovYRadians / 2) / projection.zoom;
  const minimumForward = horizontal - Math.abs(direction.y) * slope;
  if (minimumForward <= 0) return null;
  const spread = (projection.aspect * slope * Math.hypot(horizontal, direction.y)) / minimumForward;
  const hx = direction.x / horizontal,
    hz = direction.z / horizontal;
  const support = halfSize * (Math.abs(hx) + Math.abs(hz));
  return (dx: number, dz: number, margin = 0) => {
    const depth = dx * hx + dz * hz + support + margin;
    return depth >= 0 && Math.abs(dx * hz - dz * hx) <= support + margin + depth * spread;
  };
}

/** Screen-space estimates for surface detail in the flight camera. Set up
 * the camera basis and scratch space once per scheduler tick. */
export function createViewportProjection(
  view: ViewState,
  pixelHeight: number,
  fogFar: number,
  terrain?: ResolvedTerrainView,
) {
  const { projection, position, direction } = view;
  if (view.mode !== 'perspective' || projection.kind !== 'perspective') return null;
  const { fovYRadians, zoom, aspect, near } = projection;
  const horizontal = Math.hypot(direction.x, direction.z);
  const length = Math.hypot(horizontal, direction.y);
  if (
    !(length > 0 && near > 0 && pixelHeight > 0 && fogFar > 0 && zoom > 0 && aspect > 0) ||
    !(fovYRadians > 0 && fovYRadians < Math.PI) ||
    ![length, near, pixelHeight, zoom, aspect, position.x, position.y, position.z].every(Number.isFinite)
  )
    return null;

  // Match Camera.view(): yaw about Y, then pitch about the local X axis.
  // A precisely vertical direction with no heading uses the default yaw.
  const hx = horizontal ? direction.x / horizontal : 0;
  const hz = horizontal ? direction.z / horizontal : -1;
  const sin = direction.y / length;
  const cos = horizontal / length;
  const radius = half * (Math.abs(hx) + Math.abs(hz));
  const scaleY = zoom / Math.tan(fovYRadians / 2);
  const scaleX = scaleY / aspect;
  const focal = (pixelHeight * scaleY) / 2;
  const diagonal = Math.hypot(aspect, 1);
  const fogWidth = Math.min(64, Math.max(4, fogFar / 10));
  const corners = new Float64Array(8 * 3);

  return (cx: number, cz: number, minY: number, maxY: number) => {
    if (
      !Number.isSafeInteger(cx) ||
      !Number.isSafeInteger(cz) ||
      !Number.isFinite(minY) ||
      !Number.isFinite(maxY) ||
      minY > maxY
    )
      return null;
    const x = cx * CHUNK_SIZE_BLOCKS + half - position.x;
    const z = cz * CHUNK_SIZE_BLOCKS + half - position.z;
    const y = (minY + maxY) * 0.5 - position.y;
    const halfY = (maxY - minY) * 0.5;
    const forward = hx * x + hz * z;
    const depth = forward * cos + y * sin;
    const depthRadius = radius * cos + halfY * Math.abs(sin);
    const far = depth + depthRadius;
    // Conservative camera-space bounds reject most cells before projection.
    if (
      far < near ||
      (Math.abs(hx * z - hz * x) - radius) * scaleX > far ||
      (Math.abs(y * cos - forward * sin) - halfY * cos - radius * Math.abs(sin)) * scaleY > far
    )
      return null;

    // The render-distance fog in terrain.wgsl uses a cylinder with caps.
    // Use the nearest point so partial coverage survives at the horizon.
    const dx = Math.max(0, Math.abs(x) - half);
    const dz = Math.max(0, Math.abs(z) - half);
    const horizontalDistance = Math.sqrt(dx * dx + dz * dz);
    const vertical = Math.max(0, Math.abs(y) - halfY);
    const visibility = terrain
      ? fogVisibility(terrain, horizontalDistance, vertical)
      : Math.min(1, (fogFar - Math.max(horizontalDistance, vertical)) / fogWidth);
    if (visibility <= 0) return null;

    let left = 1,
      right = -1,
      bottom = 1,
      top = -1;
    const crossesNear = depth - depthRadius < near;
    const count = halfY === 0 && !crossesNear ? 4 : 8;
    for (let i = 0; i < count; i++) {
      const px = x + (i & 1 ? half : -half);
      const pz = z + (i & 2 ? half : -half);
      const py = y + (i & 4 ? halfY : -halfY);
      const along = hx * px + hz * pz;
      const d = along * cos + py * sin;
      const u = (hx * pz - hz * px) * scaleX;
      const v = (py * cos - along * sin) * scaleY;
      if (crossesNear) {
        corners[i] = d;
        corners[i + 8] = u;
        corners[i + 16] = v;
      }
      if (d < near) continue;
      left = Math.min(left, u / d);
      right = Math.max(right, u / d);
      bottom = Math.min(bottom, v / d);
      top = Math.max(top, v / d);
    }
    // Include the intersection of each crossing edge with the near plane.
    // Projecting only the surviving corners can miss a whole screen edge.
    if (crossesNear) {
      for (let bit = 1; bit <= 4; bit *= 2) {
        for (let i = 0; i < 8; i++) {
          if (i & bit) continue;
          const j = i | bit;
          const iBehind = corners[i] < near;
          const jBehind = corners[j] < near;
          if (iBehind === jBehind) continue;
          const t = (near - corners[i]) / (corners[j] - corners[i]);
          const u = (corners[i + 8] * (1 - t) + corners[j + 8] * t) / near;
          const v = (corners[i + 16] * (1 - t) + corners[j + 16] * t) / near;
          left = Math.min(left, u);
          right = Math.max(right, u);
          bottom = Math.min(bottom, v);
          top = Math.max(top, v);
        }
      }
    }
    left = Math.max(-1, left);
    right = Math.min(1, right);
    bottom = Math.max(-1, bottom);
    top = Math.min(1, top);
    if (left >= right || bottom >= top) return null;
    const midX = ((left + right) * aspect) / 2;
    const midY = (bottom + top) / 2;
    return {
      pixelsPerBlock: focal / Math.max(near, depth),
      coverage: ((right - left) * (top - bottom)) / 4,
      centrality: Math.max(0, 1 - Math.sqrt(midX * midX + midY * midY) / diagonal),
      visibility,
    };
  };
}
