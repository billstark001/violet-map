import type { ViewState } from '../view/state';
import type { LodStep } from '../view/terrain';
import { CHUNK_SIZE_BLOCKS, DEFAULT_SURFACE_Y } from '../view/worldGeometry';
import type { ChunkCandidate, ChunkSchedulerEntry, CriticalCell, SchedulerViewInput } from './contracts';
import { createViewportProjection, horizontalFrustum } from './viewportProjection';

interface VisibleSurface extends CriticalCell {
  key: string;
  presence: number;
  score: number;
  error: number;
  step: LodStep;
}

const SETTLE_MS = 260;
const FULL_MS = 850;
const HOLD_MS = 1250;

// The LOD mesher reads a one-block halo. A downgrade isn't worth
// re-fetching a neighbor whose Worker copy has already been released.
export function residentHalo(input: SchedulerViewInput, cx: number, cz: number) {
  for (let j = cz - 1; j <= cz + 1; j++) {
    for (let i = cx - 1; i <= cx + 1; i++) {
      const state = input.entries.get(input.keyFor(i, j))?.state;
      if (state && state !== 'stored' && state !== 'absent' && state !== 'error') return false;
    }
  }
  return true;
}

/** Allocate optional detail inside the existing disk. The per-view ranking
 * must not depend on whether our own previous upgrades have completed. */
export class ViewportDetail {
  readonly visible = new Map<string, VisibleSurface>();
  private readonly holdUntil = new Map<string, number>();
  private previous?: ViewState;
  private aerial = false;
  private lastMotion = 0;

  clear() {
    this.visible.clear();
    this.holdUntil.clear();
    this.previous = undefined;
    this.aerial = false;
  }

  begin(input: SchedulerViewInput, cx: number, cz: number, critical: ReadonlySet<string>, jumped: boolean) {
    const { viewport, view, now } = input;
    if (!viewport || input.options.disableLod || view.mode !== 'perspective') {
      this.clear();
      return;
    }
    if (jumped) this.clear();
    this.visible.clear();
    // Measure clearance relative to local ground, not absolute world Y.
    // Hysteresis keeps flying along a roof from repeatedly switching policies.
    const ground =
      input.cellInfoFor?.(cx, cz)?.topMapSurfaceY ??
      input.entries.get(input.keyFor(cx, cz))?.surfaceY ??
      DEFAULT_SURFACE_Y;
    const previous = this.previous;
    this.aerial = view.position.y - ground >= (this.aerial ? 48 : 56);
    if (!this.aerial && (!viewport.lodPolicy || viewport.lodPolicy === 'budget')) {
      this.previous = undefined;
      return;
    }
    const project = createViewportProjection(view, viewport.pixelHeight, viewport.fogFar, viewport.terrain);
    if (!project) return;
    const p = view.position,
      d = view.direction;
    if (
      !previous ||
      Math.hypot(p.x - previous.position.x, p.y - previous.position.y, p.z - previous.position.z) > 0.15 ||
      Math.hypot(d.x - previous.direction.x, d.y - previous.direction.y, d.z - previous.direction.z) > 0.004
    ) {
      this.lastMotion = now;
      this.previous = view;
    }

    // Avoid sampling height/color grids for columns outside the horizontal
    // field of view. This rejection is independent of the surface estimate.
    const inView = horizontalFrustum(view, CHUNK_SIZE_BLOCKS / 2);
    return (i: number, j: number, key: string) => {
      if (critical.has(key)) return;
      if (inView && !inView((i + 0.5) * CHUNK_SIZE_BLOCKS - p.x, (j + 0.5) * CHUNK_SIZE_BLOCKS - p.z)) return;
      const hint = input.surfaceDetailAt?.(i, j);
      const y = hint?.minY ?? input.entries.get(key)?.surfaceY ?? DEFAULT_SURFACE_Y;
      const screen = project(i, j, hint ? y - 2 : y - 12, hint ? hint.maxY + 2 : y + 20);
      if (!screen || screen.coverage < 0.00005 || screen.visibility < 0.1) return;
      if (input.cellInfoFor?.(i, j)?.hasChunkSource === false) return;
      // A block of simplification costs more on a roof edge than on a
      // uniform plain. Limit the area term so one tall column cannot win
      // purely by the empty space in its bounding box.
      const complexity = hint?.complexity ?? 0.3;
      const error = screen.pixelsPerBlock * (0.8 + complexity * 0.55) * screen.visibility;
      const area = Math.min(1, Math.sqrt(screen.coverage) * 11);
      const score =
        (0.4 + 0.6 * area) * (0.25 + 0.75 * screen.centrality) * (0.72 + 0.28 * complexity) * screen.visibility;
      // Admission gives projected footprint more weight than complexity.
      // A distant tall wall should not displace a broad nearby surface.
      const footprint = Math.min(1, (screen.pixelsPerBlock / 4) ** 2) * (0.45 + 0.55 * area);
      const presence = 0.78 * footprint * screen.visibility + 0.22 * score;
      this.visible.set(key, { i, j, key, presence, score, error, step: 8 });
    };
  }

  allocate(input: SchedulerViewInput, admitted: ReadonlySet<string>, forecast: ReadonlySet<string>) {
    for (const key of this.holdUntil.keys()) {
      if (!admitted.has(key) || !input.entries.has(key)) this.holdUntil.delete(key);
    }
    if (!this.visible.size) return;
    const mobile = input.viewport!.mobile;
    const elapsed = input.now - this.lastMotion;
    // During a pan first fill the screen inexpensively. After the camera
    // settles spend the remaining geometry budget in descending screen value.
    // Desktop already has 197 full columns at the default radius, and
    // typically shows more of them at once than the 49-column phone disk.
    let full = this.aerial && elapsed >= FULL_MS ? (mobile ? 32 : 28) : 0;
    // At street level almost every projected column can exceed the aerial
    // threshold. Reserve a small stable set for building edges and skylines.
    let fine = this.aerial ? (elapsed >= SETTLE_MS ? (mobile ? 96 : 128) : mobile ? 16 : 28) : mobile ? 10 : 24;
    let medium = this.aerial ? Infinity : mobile ? 24 : 64;
    let remaining = input.viewport!.outerMeshBytes ?? Infinity;
    // Rank by projected error and visible area. Mesh cost is estimated by
    // target tier, never by whether a previous upgrade has finished.
    const value = (cell: VisibleSurface) => cell.score * Math.min(6, cell.error);
    const ordered: VisibleSurface[] = [];
    for (const cell of this.visible.values()) {
      if (admitted.has(cell.key) && !forecast.has(cell.key)) ordered.push(cell);
    }
    ordered.sort((a, b) => value(b) - value(a) || a.i - b.i || a.j - b.j);
    for (const cell of ordered) {
      if (full && remaining >= 512 * 1024 && cell.error * 2 > 4 && cell.score > 0.22) {
        remaining -= 512 * 1024;
        cell.step = 1;
        full--;
      } else if (fine && remaining >= 96 * 1024 && cell.error * 4 > (this.aerial ? 6 : 8)) {
        remaining -= 96 * 1024;
        cell.step = 2;
        fine--;
      } else if (medium && remaining >= 48 * 1024 && cell.error * 8 > 7) {
        remaining -= 48 * 1024;
        cell.step = 4;
        medium--;
      }
    }
  }

  apply(input: SchedulerViewInput, candidate: ChunkCandidate, entry: ChunkSchedulerEntry | null) {
    const { key, targetStep: base, updatedAt: now } = candidate;
    if (base === 1) {
      this.holdUntil.delete(key);
      return;
    }
    const cell = this.visible.get(key);
    const until = this.holdUntil.get(key);
    if (!cell && until === undefined) return;
    const desired = cell && cell.step < base ? cell.step : base;
    // A turn can interrupt an upgrade. Retain and retire the actual mesh,
    // even if the last requested step never reached the screen.
    const step = entry?.displayedLodStep;
    const displayed = entry?.displayed === 'full' ? 1 : step === 2 || step === 4 ? step : 8;
    const valid = !!entry && !entry.dirty && entry.displayed !== 'none';
    if (until !== undefined && valid && displayed < desired) {
      if (now < until || !residentHalo(input, entry.cx, entry.cz)) {
        // Only retain an existing mesh. Do not start a new build on reversal.
        candidate.targetStep = displayed;
        return;
      }
      // Release a paid-for refinement without invalidating the old mesh.
      // Never download an evicted column solely to coarsen its LOD.
      candidate.exactLod = true;
      candidate.refinement = true;
      candidate.targetStep = desired;
      return;
    }
    if (desired < base) {
      this.holdUntil.set(key, now + HOLD_MS);
      candidate.targetStep = desired;
      if (valid) candidate.refinement = true;
    } else if (until !== undefined) this.holdUntil.delete(key);
  }
}
