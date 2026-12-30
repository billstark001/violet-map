import { surfaceRepresentationAllowed } from '../view/representation';
import { TOP_MAP_TILE_BLOCKS } from '@violet-map/core/formats/top-map';
import type { ViewState } from '../view/state';
import { buildTileCoverage, type TileCoverage, type RegionCoordinate } from '../view/topMapCoverage';
import { flightTileVisibility, planTopMapTiles, topMapViewMetrics } from './topMapPlanner';
import { resourceLoadRetryDelayMs } from './resourcePolicy';
import {
  TOP_MAP_MAX_BUSY_RETRY_MS,
  TOP_MAP_MAX_RADIUS_BLOCKS,
  TOP_MAP_MAX_WANTED_TILES,
  TOP_MAP_MAX_PENDING_TILES,
  TOP_MAP_TILE_RETRY_MS,
  TOP_MAP_UPDATE_INTERVAL_MS,
} from './topMapPolicy';

export interface TopMapDemand extends RegionCoordinate {
  step: number;
  visible: boolean;
  coverageKey: string;
  mask: Uint8Array | undefined;
}

export interface TopMapFramePlan {
  wanted: ReadonlyMap<string, TopMapDemand>;
  load: TopMapDemand[];
  cancel: string[];
  evict: string[];
}

export class TopMapScheduler {
  private wanted = new Map<string, TopMapDemand>();
  private readonly resident = new Map<string, number>();
  private coverageSource: ReadonlySet<string> | null = null;
  private coverage = new Map<string, TileCoverage>();
  private lastUpdate = -Infinity;
  private busyRetryAt = 0;
  private busyAttempts = 0;
  private surfaceAllowed = false;
  private perspectiveRadius?: number;
  private previous?: { x: number; z: number; now: number };
  private gaps = { missing: 0, overBudget: 0, visible: 0 };

  diagnostics() {
    let waiting = 0,
      maskedColumns = 0;
    for (const [key, demand] of this.wanted) {
      if (demand.visible && !this.resident.has(key)) waiting++;
      if (demand.coverageKey) maskedColumns += demand.coverageKey.split('.').length;
    }
    return { ...this.gaps, waiting, maskedColumns };
  }

  constructor(private readonly residentLimit: number) {
    if (!Number.isSafeInteger(residentLimit) || residentLimit < 1)
      throw new RangeError('invalid Top Map resident limit');
  }

  demandFor(key: string): Readonly<TopMapDemand> | undefined {
    return this.wanted.get(key);
  }

  wantedKeys(): ReadonlySet<string> {
    return new Set(this.wanted.keys());
  }

  residentSince(key: string): number {
    const used = this.resident.get(key);
    if (used === undefined) throw new Error('Top Map resident was not registered: ' + key);
    return used;
  }

  loaded(key: string, now: number) {
    this.resident.set(key, now);
    this.busyAttempts = 0;
  }

  // All tiles share one download budget. Count a burst of rejections only
  // once and probe with the most important current tile after the cooldown.
  downloadBusy(now: number) {
    if (now < this.busyRetryAt) return;
    this.busyRetryAt = now + Math.min(TOP_MAP_MAX_BUSY_RETRY_MS, resourceLoadRetryDelayMs(this.busyAttempts++));
  }

  removed(key: string) {
    this.resident.delete(key);
  }

  clear() {
    this.wanted.clear();
    this.resident.clear();
    this.coverage.clear();
    this.coverageSource = null;
    this.previous = undefined;
    this.gaps = { missing: 0, overBudget: 0, visible: 0 };
    this.lastUpdate = -Infinity;
    this.busyRetryAt = this.busyAttempts = 0;
  }

  private lostCoverage(current: ReadonlySet<string>) {
    if (this.coverageSource) for (const key of this.coverageSource) if (!current.has(key)) return true;
    return false;
  }

  plan(input: {
    view: ViewState;
    perspectiveRadiusBlocks?: number;
    now: number;
    regions: ReadonlyMap<string, RegionCoordinate>;
    pending: ReadonlySet<string>;
    failed: ReadonlyMap<string, number>;
    onlineChunks: ReadonlySet<string>;
  }): TopMapFramePlan | null {
    const allowed = surfaceRepresentationAllowed(input.view.mode, input.view.clip);
    const radius = input.view.mode === 'perspective' ? input.perspectiveRadiusBlocks : undefined;
    if (
      allowed === this.surfaceAllowed &&
      radius === this.perspectiveRadius &&
      // Restore a tile immediately on removal. An arriving online mesh can
      // overlap briefly, so batch additions to avoid remeshing every frame.
      !(
        allowed &&
        this.coverageSource !== input.onlineChunks &&
        (input.view.projection.kind === 'orthographic' || this.lostCoverage(input.onlineChunks))
      ) &&
      input.now - this.lastUpdate < TOP_MAP_UPDATE_INTERVAL_MS
    )
      return null;
    this.perspectiveRadius = radius;
    this.surfaceAllowed = allowed;
    this.lastUpdate = input.now;
    if (allowed && this.coverageSource !== input.onlineChunks) {
      this.coverageSource = input.onlineChunks;
      this.coverage = buildTileCoverage(input.onlineChunks);
    }
    const view = topMapViewMetrics(input.view, radius);
    const radiusX = view.width / 2 + TOP_MAP_TILE_BLOCKS,
      radiusZ = view.height / 2 + TOP_MAP_TILE_BLOCKS;
    const { x, z } = input.view.position;
    const prev = this.previous;
    const dt = prev ? input.now - prev.now : 0;
    const lead = dt > 0 && dt < 600 ? 400 / dt : 0;
    const ahead = (delta: number) => Math.max(-128, Math.min(128, delta * lead));
    const flight =
      radius === undefined
        ? undefined
        : flightTileVisibility(input.view, radius, ahead(x - (prev?.x ?? x)), ahead(z - (prev?.z ?? z)));
    this.previous = flight ? { x, z, now: input.now } : undefined;
    const limitTiles = Math.min(TOP_MAP_MAX_WANTED_TILES, this.residentLimit);
    const candidates = allowed
      ? planTopMapTiles(input.regions, {
          bounds: {
            minRx: Math.floor((input.view.position.x - radiusX) / TOP_MAP_TILE_BLOCKS),
            maxRx: Math.floor((input.view.position.x + radiusX) / TOP_MAP_TILE_BLOCKS),
            minRz: Math.floor((input.view.position.z - radiusZ) / TOP_MAP_TILE_BLOCKS),
            maxRz: Math.floor((input.view.position.z + radiusZ) / TOP_MAP_TILE_BLOCKS),
          },
          viewport: view,
          flight,
          coverage: this.coverage,
          cameraX: input.view.position.x,
          cameraZ: input.view.position.z,
          maxDistanceBlocks: TOP_MAP_MAX_RADIUS_BLOCKS,
          limit: flight ? Infinity : limitTiles,
          mode: input.view.mode,
          zoom: view.zoom,
        })
      : [];
    const visible = candidates.filter((c) => c.visible).length;
    let missing = 0;
    if (flight && radius !== undefined) {
      for (
        let rx = Math.floor((x - radius) / TOP_MAP_TILE_BLOCKS);
        rx <= Math.floor((x + radius) / TOP_MAP_TILE_BLOCKS);
        rx++
      )
        for (
          let rz = Math.floor((z - radius) / TOP_MAP_TILE_BLOCKS);
          rz <= Math.floor((z + radius) / TOP_MAP_TILE_BLOCKS);
          rz++
        ) {
          const key = rx + ',' + rz;
          if (
            !input.regions.has(key) &&
            this.coverage.get(key)?.key !== '*' &&
            flight((rx + 0.5) * TOP_MAP_TILE_BLOCKS, (rz + 0.5) * TOP_MAP_TILE_BLOCKS) === 'visible'
          )
            missing++;
        }
    }
    this.gaps = { missing, overBudget: Math.max(0, visible - limitTiles), visible };
    this.wanted = new Map();
    for (const candidate of candidates.slice(0, limitTiles)) {
      const coverage = this.coverage.get(candidate.key);
      this.wanted.set(candidate.key, { ...candidate, coverageKey: coverage ? coverage.key : '', mask: coverage?.mask });
      if (this.resident.has(candidate.key)) this.resident.set(candidate.key, input.now);
    }
    const cancel = [...input.pending].filter((key) => !this.wanted.has(key));
    const limit = input.now < this.busyRetryAt ? 0 : this.busyAttempts ? 1 : TOP_MAP_MAX_PENDING_TILES;
    let capacity = limit - input.pending.size + cancel.length;
    const load: TopMapDemand[] = [];
    for (const demand of this.wanted.values()) {
      if (capacity <= 0) break;
      if (this.resident.has(demand.key) || input.pending.has(demand.key)) continue;
      const failed = input.failed.get(demand.key);
      if (failed !== undefined && input.now - failed < TOP_MAP_TILE_RETRY_MS) continue;
      load.push(demand);
      capacity--;
    }
    // A return to flight can leave an entire zoomed-out map in memory.
    // Keep one batch of recent tiles for backtracking on constrained views.
    const retain =
      radius === undefined
        ? this.residentLimit
        : Math.min(this.residentLimit, this.wanted.size + TOP_MAP_MAX_PENDING_TILES);
    const evict = [...this.resident]
      .filter(([key]) => !this.wanted.has(key))
      .sort((a, b) => a[1] - b[1] || a[0].localeCompare(b[0]))
      .slice(0, Math.max(0, this.resident.size - retain))
      .map(([key]) => key);
    return { wanted: this.wanted, load, cancel, evict };
  }
}
