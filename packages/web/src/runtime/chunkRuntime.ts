import {
  chunkRetryDelayMs,
  chunkWorkIdle,
  meshCoversTarget,
  workerProgressExpired,
  MESH_PREPARATIONS_PER_WORKER,
} from '../scheduling/chunkPolicy';
import type { ViewerResourceBudget } from '../scheduling/resourceBudget';
import { selectResidencyReleases, workerDataReleasable, WORKER_NEIGHBOR_HOLD_MS } from '../scheduling/chunkResidency';
import { EMPTY_CHUNK_DISPLAY, type ChunkDisplayState } from '../view/terrain';
import { ChunkIoBatch } from './chunkIo';
import { buildRenderKey } from '../resources/renderKey';
import type { ChunkDisplay } from './chunkDisplay';
import { LoadingMetrics } from '../diagnostics/loadingMetrics';

import { type ChunkPayload } from '@violet-map/core/contracts';
import type { DimensionDef } from '@violet-map/core/domain';
import { ResourceError } from '@violet-map/core/resources';

import type { ViewState } from '../view/state';
import type { TopClipRange } from '../view/worldGeometry';
import { resolveChunks, readChunks, fetchChunkSourceCoverage, type ResolvedChunk } from '../api';
import { debugLog, isDebugLoggingEnabled } from '../logger';
import { getCachedMesh, putCachedMesh, type MeshCacheKeyParts } from '../resources/meshCache';
import { hasChunkSource, type ChunkSourceCoverage } from '../resources/chunkCoverage';
import { resourceClient } from '../resources/client';
import { type TerrainMesh } from '../view/terrain';
import { chunkKey, type Climate, type WorkerInit, type WorkerRequest, type WorkerResponse } from '../worker/protocol';
import { ChunkScheduler } from '../scheduling/chunkScheduler';
import {
  type ChunkDemand,
  type ChunkSchedulerDiagnosticSnapshot,
  type ChunkSchedulerEntry,
  type ChunkSchedulingTuning,
  type ChunkState,
  type SchedulerAction,
  type SchedulerTickInput,
} from '../scheduling/contracts';
import { LOD_STEPS, type LodStep, type MeshTaskKind } from '../view/terrain';
import {
  EMPTY_CHUNK_SCHEDULER_STATS,
  type ChunkProfileStats,
  type ChunkRenderStats,
  type ChunkSchedulerStats,
} from '../diagnostics/contracts';

const UPDATE_INTERVAL_MS = 80;
const STATS_REPORT_INTERVAL_MS = 100;

type MeshCacheBaseParts = Omit<MeshCacheKeyParts, 'step'>;

interface CachePartsResult {
  parts: MeshCacheBaseParts;
  stable: boolean;
  unknownMask: number;
}

function neighborBit(dx: number, dz: number) {
  return 1 << (4 + 3 * dz + dx);
}

export interface ChunkEntryDiagnosticSnapshot {
  key: string;
  cx: number;
  cz: number;
  state: ChunkState;
  contentDigest: string | null;
  biome: string;
  surfaceY: number;
  displayed: ChunkEntry['displayed'];
  displayedLodStep: number;
  dirty: boolean;
  dirtyToken: number;
  pendingFull: boolean;
  pendingLod: boolean;
  pendingLodStep: number;
  workerReadyCount: number;
  workerPins: number;
  meshBytes: number;
  visible: boolean;
  upgrades: number;
  downgrades: number;
  demand: Readonly<ChunkDemand> | null;
  tracker: import('../scheduling/contracts').SchedulerCellDiagnostic | null;
  precision: number | null;
  height: number | null;
  bump: number | null;
  retryAt: number;
  lastError?: string;
}

export interface ChunkRuntimeDiagnosticSnapshot {
  schema: 2;
  capturedAt: string;
  world: string;
  dimension: string;
  renderKey: string;
  topDownView: boolean;
  topClipRange: TopClipRange;
  scheduling: ChunkSchedulerDiagnosticSnapshot;
  stats: ChunkSchedulerStats;
  workers: {
    count: number;
    loads: number[];
    activeMeshTasks: number;
    checking: number;
    fetching: number;
    cacheLookups: number;
    waitingMeshes: number;
    oldestTaskMs: number;
    restarts: number;
  };
  terrain: {
    resident: Record<string, number>;
    visible: Record<string, number>;
    fullGaps: Array<[number, number]>;
    outerMeshBytes: number;
  };
  activity: {
    discardedMeshes: number;
    installMs: number;
    chunkDispatches: number;
    meshRequests: number;
    meshApplications: number;
    retries: number;
    lastProgressAt: number;
  };
  coverage: {
    status: 'loading' | 'ready' | 'error';
    regionCount: number;
    directChunkCount: number;
    error: string | null;
  };
  chunks: ChunkEntryDiagnosticSnapshot[];
}

type IoQueueKind = 'hash' | 'fetch';

interface ChunkEntry extends ChunkSchedulerEntry, ChunkDisplayState {
  upgrades?: number;
  downgrades?: number;
  ioRequest?: ChunkIoBatch;
  bypassMeshCache?: boolean;
  retryAttempts: number;
  lastError?: string;
  announcedContentDigest?: string;
  displayedUnknownMask?: number;
  decodingStartedAt: number | null;
  estimatedColumnBytes: number;
  workerReadyMask: number;
  workerKeepUntil: number;
  pendingMeshVersion: number | null;
  dirtyToken: number;
  biome: string;
  climate?: Climate;
  surfaceY: number;
  contentDigest: string | null;
  resolution?: ResolvedChunk;
}

interface MeshJob {
  diagnosticId?: number;
  entry: ChunkEntry;
  kind: MeshTaskKind;
  step: LodStep;
  state: { phase: 'cache' | 'waiting-input' | 'ready' } | { phase: 'worker'; workerIndex: number };
  cacheParts: MeshCacheBaseParts | null;
  unknownMask?: number;
  dirtyToken: number;
  startedAt: number;
  dependencies: ChunkEntry[];
}

export interface ChunkRuntimeOptions {
  renderRoot: string;
  sourceScope: string;
  world: string;
  dimension: string;
  dimensionDef: DimensionDef;
  /** When true, chunk scheduling never requests LOD meshes; only full meshes are generated/displayed. */
  disableLod?: boolean;
  topMapSurfaceYAt?: (cx: number, cz: number) => number | null;
  hasSurface?: SchedulerTickInput['hasSurface'];
  surfaceDetailAt?: SchedulerTickInput['surfaceDetailAt'];
  /** Optional camera-grid tracker tuning. */
  scheduling?: ChunkSchedulingTuning;
}

export class ChunkRuntime {
  private readonly metrics = new LoadingMetrics();
  private workers: Worker[] = [];
  private readonly chunks = new Map<string, ChunkEntry>();
  private readonly scheduler: ChunkScheduler;
  private checking = 0;
  private hashTimer: ReturnType<typeof setTimeout> | null = null;
  private fetching = 0;
  private fetchTimer: ReturnType<typeof setTimeout> | null = null;
  private ioWakeAt = { hash: Infinity, fetch: Infinity };
  private deferredMeshTimers = new Map<string, ReturnType<typeof setTimeout>>();
  private meshJobs = new Map<number, MeshJob>();
  private meshFlushScheduled = false;
  private meshFlushing = false;
  private frameMeshBytes = 0;
  private frameMeshCount = 0;
  private frameRefinements = 0;
  private viewport?: SchedulerTickInput['viewport'];
  private resumeMeshes = false;
  private preloadTimer?: ReturnType<typeof setInterval>;
  private healthTimer?: ReturnType<typeof setInterval>;
  private workerRestartTimer?: ReturnType<typeof setTimeout>;
  private workerRestarts = 0;
  private versionCounter = 0;
  private lastStatsReport = -Infinity;
  private chunkBytesDecoded = 0;
  private activity = {
    discardedMeshes: 0,
    installMs: 0,
    chunkDispatches: 0,
    meshRequests: 0,
    meshApplications: 0,
    retries: 0,
    lastProgressAt: 0,
  };
  private fullCacheHits = 0;
  private fullCacheMisses = 0;
  private lodCacheHits = 0;
  private lodCacheMisses = 0;
  private schedulerStats: ChunkSchedulerStats = { ...EMPTY_CHUNK_SCHEDULER_STATS };
  private lastUpdate = 0;
  private disposed = false;
  private readonly requests = new AbortController();
  private coverageSeq = 0;
  private refreshSeq = 0;
  private chunkCoverage: ChunkSourceCoverage | null = null;
  private coverageError: string | null = null;
  onStats?: (s: ChunkSchedulerStats) => void;

  get loading() {
    return this.checking > 0 || this.fetching > 0 || this.meshJobs.size > 0 || this.resumeMeshes;
  }

  // #region Lifecycle

  constructor(
    private readonly terrain: ChunkDisplay,
    private readonly initPayload: WorkerInit,
    private opts: ChunkRuntimeOptions,
    private readonly budget: ViewerResourceBudget,
  ) {
    this.scheduler = new ChunkScheduler();
    void this.loadChunkSourceCoverage();
    try {
      for (let i = 0; i < this.budget.meshWorkers; i++) this.createWorker(i);
    } catch (error) {
      this.dispose();
      throw error;
    }
    this.healthTimer = setInterval(() => this.checkWorkerHealth(), 1000);
  }

  // #endregion

  // #region Keys and workers

  private createWorker(index: number) {
    const worker = new Worker(new URL('../worker/meshWorker.ts', import.meta.url), { type: 'module' });
    this.workers[index] = worker;
    worker.onmessage = (ev: MessageEvent<WorkerResponse>) => {
      if (this.workers[index] === worker) this.handleMessage(ev.data, index);
    };
    worker.onerror = (event) => {
      event.preventDefault();
      this.recoverWorkers(event.message || 'mesh worker failed');
    };
    worker.onmessageerror = () => this.recoverWorkers('mesh worker message could not be decoded');
    worker.postMessage(this.initPayload);
  }

  private checkWorkerHealth() {
    if (this.disposed) return;
    const now = performance.now();
    for (const job of this.meshJobs.values())
      if (job.state.phase === 'worker' && workerProgressExpired(job.startedAt, now)) {
        this.recoverWorkers('mesh worker exceeded its progress deadline');
        return;
      }
    for (const entry of this.chunks.values())
      if (entry.state === 'decoding' && workerProgressExpired(entry.decodingStartedAt, now)) {
        this.recoverWorkers('chunk decode lost its progress deadline');
        return;
      }
  }

  private recoverWorkers(reason: string) {
    if (this.disposed || this.workerRestartTimer) return;
    const count = this.budget.meshWorkers;
    const affected = new Set([...this.meshJobs.values()].map((job) => job.entry));
    for (const version of this.meshJobs.keys()) this.finishMeshJob(version);
    for (const worker of this.workers) worker.terminate();
    this.workers = [];
    this.workerRestarts++;
    for (const e of this.chunks.values()) {
      if (e.state === 'stored' || e.state === 'decoding') e.state = 'hashed';
      e.workerReadyMask = 0;
      e.decodingStartedAt = null;
      if (affected.has(e)) {
        e.dirty = true;
        e.dirtyToken++;
        this.queueIo('fetch', e.key);
      }
    }
    debugLog('chunk-runtime', 'worker-restart', { reason, count: this.workerRestarts });
    this.workerRestartTimer = setTimeout(
      () => {
        this.workerRestartTimer = undefined;
        if (this.disposed) return;
        try {
          for (let i = 0; i < count; i++) this.createWorker(i);
        } catch (error) {
          this.recoverWorkers(error instanceof Error ? error.message : String(error));
          return;
        }
        this.flushIoQueue('hash');
        this.flushIoQueue('fetch');
        this.flushMeshQueue();
      },
      Math.min(5000, 250 * this.workerRestarts),
    );
  }

  private key(cx: number, cz: number) {
    return chunkKey(this.opts.world, this.opts.dimension, cx, cz);
  }
  private allWorkersMask(): number {
    return (1 << this.workers.length) - 1;
  }
  private workerExecution() {
    const loads = Array<number>(this.workers.length).fill(0);
    let activeTasks = 0;
    for (const job of this.meshJobs.values()) {
      if (job.state.phase !== 'worker') continue;
      loads[job.state.workerIndex]++;
      activeTasks++;
    }
    return { loads, activeTasks };
  }
  private sendToWorker(workerIndex: number, msg: WorkerRequest, transfer: Transferable[] = []) {
    const worker = this.workers[workerIndex];
    if (!worker) throw new Error(`Worker dispatch selected unavailable Worker ${workerIndex}`);
    worker.postMessage(msg, transfer);
  }
  private broadcast(msg: WorkerRequest) {
    for (const worker of this.workers) worker.postMessage(msg);
  }
  private sendChunkToWorkers(
    msg: Omit<Extract<WorkerRequest, { type: 'chunk' }>, 'chunk' | 'entities' | 'includeClimate'>,
    chunk: ArrayBuffer,
    entities?: ArrayBuffer,
  ) {
    const last = this.workers.length - 1;
    for (let i = 0; i < this.workers.length; i++) {
      const copy = i === last ? chunk : chunk.slice(0);
      const entityCopy = entities ? (i === last ? entities : entities.slice(0)) : undefined;
      this.workers[i].postMessage(
        {
          ...msg,
          chunk: copy,
          includeClimate: i === 0,
          ...(entityCopy ? { entities: entityCopy } : {}),
        } satisfies WorkerRequest,
        entityCopy ? [copy, entityCopy] : [copy],
      );
    }
  }

  // #endregion

  // #region Source coverage

  private async loadChunkSourceCoverage() {
    const seq = ++this.coverageSeq;
    this.chunkCoverage = null;
    this.coverageError = null;
    try {
      const payload = await fetchChunkSourceCoverage(this.opts.world, this.opts.dimension, this.requests.signal);
      if (this.disposed || seq !== this.coverageSeq) return;
      this.chunkCoverage = payload;
      let markedAbsent = 0;
      for (const e of this.chunks.values()) {
        if (this.hasChunkSourceAt(e.cx, e.cz) !== false) continue;
        if (e.state !== 'absent') markedAbsent++;
        this.markUnavailable(e, 'absent', true);
      }
      if (markedAbsent > 0) this.scheduler.clear(this.chunks);
      debugLog('chunk-runtime', 'coverage-loaded', {
        world: this.opts.world,
        dimension: this.opts.dimension,
        regions: this.chunkCoverage.regions.size,
        chunks: this.chunkCoverage.chunks.size,
        markedAbsent,
      });
      this.reportStats();
    } catch (error) {
      if (this.disposed || seq !== this.coverageSeq) return;
      this.chunkCoverage = null;
      this.coverageError = error instanceof Error ? error.message : String(error);
      debugLog('chunk-runtime', 'coverage-error', {
        world: this.opts.world,
        dimension: this.opts.dimension,
        error: this.coverageError,
      });
    }
  }

  private hasChunkSourceAt(cx: number, cz: number): boolean | null {
    const coverage = this.chunkCoverage;
    return coverage ? hasChunkSource(coverage, cx, cz) : null;
  }

  // #endregion

  // #region Public queries

  get activeRadiusChunks() {
    return this.opts.scheduling?.activeRadiusChunks;
  }

  climateAt(cx: number, cz: number): Climate | undefined {
    const e = this.chunks.get(this.key(cx, cz));
    return e && e.state !== 'absent' && e.state !== 'error' ? e.climate : undefined;
  }

  setScheduling(scheduling: ChunkSchedulingTuning | undefined) {
    this.opts = { ...this.opts, scheduling };
  }

  /** A JSON-safe, point-in-time view used by the settings diagnosis export. */
  diagnosticSnapshot(): ChunkRuntimeDiagnosticSnapshot {
    const now = performance.now();
    const stats = this.syncSchedulerStats();
    const execution = this.workerExecution();
    const coverage = this.chunkCoverage;
    const chunks = [...this.chunks.values()]
      .sort((a, b) => a.cz - b.cz || a.cx - b.cx)
      .map((entry): ChunkEntryDiagnosticSnapshot => {
        const tracker = this.scheduler.cellDiagnostic(entry.cx, entry.cz);
        return {
          key: entry.key,
          cx: entry.cx,
          cz: entry.cz,
          state: entry.state,
          contentDigest: entry.contentDigest,
          biome: entry.biome,
          surfaceY: entry.surfaceY,
          displayed: entry.displayed,
          displayedLodStep: entry.displayedLodStep,
          dirty: entry.dirty,
          dirtyToken: entry.dirtyToken,
          pendingFull: entry.pendingFull,
          pendingLod: entry.pendingLod,
          pendingLodStep: entry.pendingLodStep,
          workerReadyCount: this.workerReadyCount(entry),
          workerPins: entry.workerPins,
          meshBytes: entry.meshBytes,
          visible: this.terrain.hasVisibleMesh(entry.key),
          upgrades: entry.upgrades ?? 0,
          downgrades: entry.downgrades ?? 0,
          demand: this.scheduler.demandFor(entry.key) ?? null,
          tracker,
          precision: tracker?.precision ?? null,
          height: tracker?.height ?? null,
          bump: tracker?.bump ?? null,
          retryAt: entry.retryAt ?? 0,
          lastError: entry.lastError,
        };
      });

    const scheduling = this.scheduler.diagnosticSnapshot(now, this.chunks);
    const { cx, cz } = scheduling.center;
    const radius = scheduling.fullDetailRadiusChunks;
    const counts = () => ({ full: 0, lod2: 0, lod4: 0, lod8: 0 }) as Record<string, number>;
    const resident = counts(),
      visible = counts();
    const fullGaps: Array<[number, number]> = [];
    let outerMeshBytes = 0;
    for (const chunk of chunks) {
      if (chunk.displayed === 'none') continue;
      const kind = chunk.displayed === 'full' ? 'full' : 'lod' + chunk.displayedLodStep;
      resident[kind]++;
      if (chunk.visible) visible[kind]++;
      if ((chunk.cx - cx) ** 2 + (chunk.cz - cz) ** 2 > radius ** 2) outerMeshBytes += chunk.meshBytes;
    }
    for (let x = cx - radius; x <= cx + radius; x++)
      for (let z = cz - radius; z <= cz + radius; z++) {
        if ((x - cx) ** 2 + (z - cz) ** 2 > radius ** 2 || this.hasChunkSourceAt(x, z) === false) continue;
        const entry = this.chunks.get(this.key(x, z));
        if (entry?.state !== 'absent' && (entry?.displayed !== 'full' || entry.dirty)) fullGaps.push([x, z]);
      }
    return {
      terrain: { resident, visible, fullGaps, outerMeshBytes },
      schema: 2,
      capturedAt: new Date().toISOString(),
      world: `${this.opts.sourceScope}:${this.opts.world}`,
      dimension: this.opts.dimension,
      renderKey: buildRenderKey(this.opts.renderRoot),
      topDownView: this.terrain.view.topDownView,
      topClipRange: { ...this.terrain.view.topClipRange },
      scheduling,
      stats: { ...stats, diagnostics: [...stats.diagnostics] },
      workers: {
        count: this.workers.length,
        loads: execution.loads,
        activeMeshTasks: execution.activeTasks,
        checking: this.checking,
        fetching: this.fetching,
        cacheLookups: [...this.meshJobs.values()].filter((job) => job.state.phase === 'cache').length,
        waitingMeshes: [...this.meshJobs.values()].filter(
          (job) => job.state.phase === 'waiting-input' || job.state.phase === 'ready',
        ).length,
        oldestTaskMs: Math.max(0, ...[...this.meshJobs.values()].map((job) => now - job.startedAt)),
        restarts: this.workerRestarts,
      },
      activity: { ...this.activity },
      coverage: {
        status: coverage ? 'ready' : this.coverageError ? 'error' : 'loading',
        regionCount: coverage?.regions.size ?? 0,
        directChunkCount: coverage?.chunks.size ?? 0,
        error: this.coverageError,
      },
      chunks,
    };
  }

  private schedulerOptions() {
    return {
      disableLod: this.opts.disableLod === true,
      scheduling: this.opts.scheduling,
    };
  }

  displayedChunkKeys(): ReadonlySet<string> {
    return this.terrain.displayedChunkKeys();
  }

  private applySchedulerAction(action: SchedulerAction) {
    switch (action.type) {
      case 'wantChunk':
        this.ensureEntry(action.cx, action.cz);
        return;
      case 'dropChunk': {
        const e = this.chunks.get(action.key);
        if (e) this.dropEntry(action.key, e);
        return;
      }
    }
  }

  /** Drive the normal scheduler until the first frame takes over. A single
   * tick is insufficient because incoming coverage can clear all demands. */
  preload(view: ViewState, onFailure: (error: unknown) => void) {
    this.endPreload();
    this.terrain.setView(view);
    this.preloadTimer = setInterval(() => {
      try {
        if (!this.stagingFull()) this.tick(view, performance.now());
      } catch (error) {
        this.endPreload();
        onFailure(error);
      }
    }, UPDATE_INTERVAL_MS);
    this.tick(view, performance.now());
  }

  rejectPreloadedColumn(cx: number, cz: number, error: unknown) {
    const entry = this.chunks.get(this.key(cx, cz));
    if (!entry || this.disposed) return;
    this.removeDisplayedMesh(entry);
    entry.bypassMeshCache = true;
    entry.lastError = String(error);
    this.markDirty(entry);
  }

  private endPreload() {
    if (this.preloadTimer === undefined) return;
    clearInterval(this.preloadTimer);
    this.preloadTimer = undefined;
  }

  // Bound work while waiting for a slow device. Already dispatched jobs
  // can finish. A regular view update resumes both queues.
  private stagingFull() {
    return this.preloadTimer !== undefined && this.terrain.meshBytes >= this.budget.workerBytes / 8;
  }

  /** 每帧调用（内部节流）。 */
  update(view: ViewState, now: number, force = false, viewport?: SchedulerTickInput['viewport']) {
    this.endPreload();
    if (viewport) this.viewport = viewport;
    this.terrain.setView(view);
    const resume = this.resumeMeshes;
    this.frameRefinements = this.frameMeshBytes = this.frameMeshCount = 0;
    this.resumeMeshes = false;
    if (!force && now - this.lastUpdate < UPDATE_INTERVAL_MS) {
      if (resume) this.flushMeshQueue();
      return;
    }
    this.tick(view, now);
  }

  private tick(view: ViewState, now: number) {
    this.lastUpdate = now;

    const entriesBefore = this.chunks.size;
    const frame = this.scheduler.tick({
      view,
      now,
      viewport: this.viewport,
      surfaceDetailAt: this.opts.surfaceDetailAt,
      hasSurface: this.opts.hasSurface,
      options: this.schedulerOptions(),
      keyFor: (cx, cz) => this.key(cx, cz),

      cellInfoFor: (cx, cz) => ({
        topMapSurfaceY: this.opts.topMapSurfaceYAt?.(cx, cz) ?? null,
        hasChunkSource: this.hasChunkSourceAt(cx, cz),
      }),
      entries: this.chunks,
    });

    for (const action of frame.actions) this.applySchedulerAction(action);
    this.applyResidencyPlan(frame.keepKeys, now);
    this.metrics.checkDelayed(now);
    this.flushMeshQueue();
    this.flushIoQueue('hash');
    this.flushIoQueue('fetch');
    this.flushMeshQueue();
    this.terrain.updateVisibility(frame.fullDetailKeys);
    if (isDebugLoggingEnabled()) {
      this.syncSchedulerStats();
      debugLog('chunk-runtime', 'update', {
        world: this.opts.world,
        dimension: this.opts.dimension,
        topDownView: view.mode === 'top',
        topClipRange: this.terrain.view.topClipRange,
        candidates: frame.candidateCount,
        keepKeys: frame.keepKeys.size,
        entriesBefore,
        entriesAfter: this.chunks.size,
        evicted: frame.evictedCount,
        stats: this.schedulerStats,
      });
    }
    this.reportStats();
  }

  // #endregion

  // #region Entry creation and scheduling

  private ensureEntry(cx: number, cz: number): ChunkEntry {
    const key = this.key(cx, cz);
    let e = this.chunks.get(key);
    if (e) return e;
    e = {
      key,
      cx,
      cz,
      state: 'checking',
      retryAt: 0,
      retryAttempts: 0,
      workerPins: 0,
      estimatedColumnBytes: 0,
      decodingStartedAt: null,
      workerReadyMask: 0,
      workerKeepUntil: 0,
      pendingMeshVersion: null,
      pendingFull: false,
      pendingLod: false,
      pendingLodStep: 0,
      displayed: 'none',
      displayedVersion: -1,
      displayedLodStep: 0,
      dirty: false,
      dirtyToken: 0,
      meshBytes: 0,
      biome: this.opts.dimensionDef.defaultBiome,
      surfaceY: 64,
      contentDigest: null,
    };
    this.chunks.set(key, e);
    return e;
  }

  private rescheduleStoredIfFresh(e: ChunkEntry) {
    const now = performance.now();
    this.scheduler.notify({ type: 'chunkStored', entry: e, now });
    this.flushMeshQueue();
  }

  // #endregion

  // #region Mesh task lifecycle

  private flushMeshQueue() {
    if (this.disposed || !this.workers.length || this.meshFlushing || this.stagingFull()) return;
    // Stop admitting new work after a burst of uploads. Already dispatched
    // jobs finish normally, including version checks, neighbor pins and errors.
    // This also breaks a chain of synchronous memory-cache hits between draws.
    if (this.budget.meshFrameBytes && (this.frameMeshBytes >= this.budget.meshFrameBytes || this.frameMeshCount >= 8)) {
      this.resumeMeshes = true;
      return;
    }
    this.meshFlushing = true;
    try {
      const now = performance.now();
      for (const [version, job] of this.meshJobs) {
        if (job.state.phase === 'cache' || job.state.phase === 'worker') continue;
        if (
          !this.isCurrentMeshJob(version, job) ||
          !this.scheduler.shouldAcceptMeshResult({
            entry: job.entry,
            kind: job.kind,
            step: job.step,
            version,
            now,
          })
        ) {
          this.finishMeshJob(version);
          continue;
        }
        const phase = this.ensureNeighborhoodWorkerData(job.entry, now, job.step);
        if (phase === 'withdraw') {
          this.finishMeshJob(version);
          continue;
        }
        job.state = { phase };
      }
      const dispatch = this.scheduler.dispatchWorkers({
        now,
        maxTasks: this.workers.length,
        workerLoads: this.workerExecution().loads,
        entries: this.chunks,
        ready: [...this.meshJobs]
          .filter(([, job]) => job.state.phase === 'ready')
          .map(([version, job]) => ({
            entry: job.entry,
            kind: job.kind,
            step: job.step,
            version,
          })),
      });
      for (const version of dispatch.discard) {
        this.activity.discardedMeshes++;
        this.finishMeshJob(version);
      }
      for (const { task, workerIndex } of dispatch.start)
        if (!this.dispatchWorkerMesh(task.entry as ChunkEntry, task.kind, task.step, task.version, workerIndex)) return;
      // Budget optional replacements across cache hits and Worker completions
      // between draws. Never hold a missing chunk for this limit.
      const limit = this.viewport?.mobile ? 2 : 4;
      while (this.meshJobs.size < this.workers.length * MESH_PREPARATIONS_PER_WORKER) {
        const work = this.scheduler.nextWork({
          now: performance.now(),
          activeHashBatches: this.checking,
          activeFetchBatches: this.fetching,
          activeMeshTasks: this.meshJobs.size,
          maxMeshTasks: this.workers.length * MESH_PREPARATIONS_PER_WORKER,
          entries: this.chunks,
          includeHash: false,
          includeFetch: false,
          includeMesh: true,
          refinementSlots: Math.max(0, limit - this.frameRefinements),
        });
        if (!work.meshTasks.length) break;
        let started = false;
        for (const task of work.meshTasks) {
          const entry = this.chunks.get(task.key);
          if (!entry || !this.requestMesh(entry, task.kind, task.step)) continue;
          started = true;
          if (this.scheduler.isRefinement(task.key) && ++this.frameRefinements >= limit) this.resumeMeshes = true;
        }
        if (!started) break;
      }
      this.flushIoQueue('hash');
      this.flushIoQueue('fetch');
    } finally {
      this.meshFlushing = false;
    }
  }

  private isCurrentMeshJob(version: number, job: MeshJob): boolean {
    return this.chunks.get(job.entry.key) === job.entry && job.entry.pendingMeshVersion === version;
  }

  private finishMeshJob(version: number, durationMs?: number): MeshJob | undefined {
    const job = this.meshJobs.get(version);
    if (!job) return;
    const current = this.isCurrentMeshJob(version, job);
    if (current) this.invalidatePendingMeshes(job.entry);
    if (job.diagnosticId !== undefined) this.metrics.finish(job.diagnosticId, durationMs);
    this.meshJobs.delete(version);
    for (const dependency of job.dependencies) dependency.workerPins--;
    // A result must update pending/displayed state before another task can
    // observe it. In particular cache hits must not synchronously re-enter.
    if (!this.meshFlushScheduled) {
      this.meshFlushScheduled = true;
      queueMicrotask(() => {
        this.meshFlushScheduled = false;
        if (!this.disposed) this.flushMeshQueue();
      });
    }
    return current ? job : undefined;
  }

  private deferMesh(entry: ChunkEntry) {
    this.scheduler.notify({ type: 'meshDeferred', key: entry.key, now: performance.now() });
    const demand = this.scheduler.demandFor(entry.key);
    if (!demand || this.deferredMeshTimers.has(entry.key)) return;
    const timer = setTimeout(
      () => {
        this.deferredMeshTimers.delete(entry.key);
        if (!this.disposed) this.flushMeshQueue();
      },
      Math.max(0, demand.meshRetryAt - performance.now()),
    );
    this.deferredMeshTimers.set(entry.key, timer);
  }

  private beginPendingMesh(e: ChunkEntry, kind: MeshTaskKind, step: LodStep, cache: CachePartsResult): number {
    const version = ++this.versionCounter;
    this.meshJobs.set(version, {
      entry: e,
      kind,
      step,
      state: { phase: 'cache' },
      cacheParts: cache.stable ? cache.parts : null,
      dirtyToken: e.dirtyToken,
      startedAt: performance.now(),
      dependencies: [],
    });
    e.pendingMeshVersion = version;
    if (kind === 'full') {
      e.pendingFull = true;
    } else {
      e.pendingLod = true;
      e.pendingLodStep = step;
    }
    return version;
  }

  private recoverMissingWorkerInput(e: ChunkEntry, step: LodStep) {
    if (e.state === 'stored') {
      e.workerReadyMask = 0;
      e.state = 'hashed';
    }
    if (!e.dirty && step > 1 && meshCoversTarget(e, step)) return;
    this.scheduler.notify({ type: 'dependencyNeeded', centerKey: e.key, key: e.key, now: performance.now() });
    if (e.state === 'checking') this.queueIo('hash', e.key);
    else if (e.state === 'hashed') this.queueIo('fetch', e.key);
    else if (e.state === 'fetching') this.flushIoQueue('fetch');
    this.deferMesh(e);
    this.reportStats();
  }

  private dispatchWorkerMesh(
    e: ChunkEntry,
    kind: MeshTaskKind,
    step: LodStep,
    version: number,
    workerIndex: number,
  ): boolean {
    const job = this.meshJobs.get(version)!;
    const cache = this.neighborhoodCacheParts(e);
    job.cacheParts = cache?.stable ? cache.parts : null;
    job.dirtyToken = e.dirtyToken;
    for (let dz = -1; dz <= 1; dz++)
      for (let dx = -1; dx <= 1; dx++) {
        const n = this.chunks.get(this.key(e.cx + dx, e.cz + dz));
        if (n?.state === 'stored') {
          n.workerPins++;
          job.dependencies.push(n);
        }
      }
    job.unknownMask = cache?.unknownMask;
    job.state = { phase: 'worker', workerIndex };
    job.startedAt = performance.now();
    this.activity.meshRequests++;
    const op = kind === 'full' ? 'fullMesh' : 'lodMesh';
    const detail = kind === 'full' ? e.key : `${e.key} LOD ${step}`;
    job.diagnosticId = this.metrics.begin(op, detail);
    try {
      if (kind === 'full') this.sendToWorker(workerIndex, { type: 'mesh', key: e.key, version });
      else this.sendToWorker(workerIndex, { type: 'lod', key: e.key, step, version });
      return true;
    } catch (error) {
      this.recoverWorkers(error instanceof Error ? error.message : String(error));
      return false;
    }
  }

  // #endregion

  // #region Chunk state and cache keys

  private removeDisplayedMesh(entry: ChunkEntry) {
    this.terrain.remove(entry.key);
    entry.displayedUnknownMask = 0;
    Object.assign(entry, EMPTY_CHUNK_DISPLAY);
  }

  private dropEntry(key: string, e: ChunkEntry) {
    if (!chunkWorkIdle(e)) throw new Error('cannot apply eviction to a chunk with active work: ' + key);
    this.removeDisplayedMesh(e);
    this.dropWorkerColumn(e);
    this.chunks.delete(key);
    e.ioRequest?.abortIfUnused(this.chunks);
    this.scheduler.notify({ type: 'chunkDropped', key });
  }

  private cacheParts(e: ChunkEntry): MeshCacheBaseParts {
    const contentHash = e.contentDigest;
    if (!contentHash) throw new Error(`missing content hash for mesh cache key: ${e.key}`);
    return {
      world: `${this.opts.sourceScope}:${this.opts.world}`,
      dimension: this.opts.dimension,
      renderKey: buildRenderKey(this.opts.renderRoot),
      cx: e.cx,
      cz: e.cz,
      contentKey: contentHash,
    };
  }

  private invalidatePendingMeshes(e: ChunkEntry) {
    e.pendingFull = false;
    e.pendingLod = false;
    e.pendingLodStep = 0;
    e.pendingMeshVersion = null;
  }

  private markDirty(e: ChunkEntry) {
    const now = performance.now();
    e.dirty = true;
    e.dirtyToken++;
    this.scheduler.notify({ type: 'meshInvalidated', entry: e, now });
  }

  private workerReadyCount(e: ChunkEntry): number {
    let count = 0;
    for (let i = 0; i < this.workers.length; i++) {
      if ((e.workerReadyMask & (1 << i)) !== 0) count++;
    }
    return count;
  }

  private clearDirtyIfUnchanged(e: ChunkEntry, dirtyToken: number) {
    if (e.dirtyToken === dirtyToken) e.dirty = false;
    // A neighbor may have arrived while this mesh was being built. Keep the
    // just-produced mesh visible, but immediately queue another pass with the
    // newer neighborhood instead of waiting for it to rank as a candidate
    // again.
    if (e.dirty && e.state === 'stored') this.rescheduleStoredIfFresh(e);
  }

  private markNeighborsDirty(e: ChunkEntry, onlyUnknown = false) {
    for (let dz = -1; dz <= 1; dz++) {
      for (let dx = -1; dx <= 1; dx++) {
        if (!dx && !dz) continue;
        const n = this.chunks.get(this.key(e.cx + dx, e.cz + dz));
        if (!n || (n.displayed === 'none' && !n.pendingFull && !n.pendingLod)) continue;
        if (onlyUnknown) {
          // The missing input lies in the opposite direction from the neighbor.
          const pending = n.pendingMeshVersion == null ? undefined : this.meshJobs.get(n.pendingMeshVersion);
          const mask = (n.displayedUnknownMask ?? 0) | (pending?.unknownMask ?? 0);
          if (!(mask & neighborBit(-dx, -dz))) continue;
        }
        this.markDirty(n);
      }
    }
  }

  private neighborhoodCacheParts(e: ChunkEntry): CachePartsResult | null {
    if (!e.contentDigest) return null;
    const parts: string[] = [];
    let unknownMask = 0;
    for (let dz = -1; dz <= 1; dz++) {
      for (let dx = -1; dx <= 1; dx++) {
        const n = this.chunks.get(this.key(e.cx + dx, e.cz + dz));
        if (n?.state === 'absent') parts.push('missing');
        else if (n?.contentDigest && n.state !== 'error') parts.push(`hash:${n.contentDigest}`);
        else {
          parts.push('unknown');
          unknownMask |= neighborBit(dx, dz);
        }
      }
    }
    return {
      parts: { ...this.cacheParts(e), contentKey: JSON.stringify(parts) },
      stable: unknownMask === 0,
      unknownMask,
    };
  }

  private keepWorkerData(e: ChunkEntry, now: number) {
    e.workerKeepUntil = Math.max(
      e.workerKeepUntil,
      now + (this.budget.workerNeighborHoldMs ?? WORKER_NEIGHBOR_HOLD_MS),
    );
  }

  private neighborNeedsWorkerData(center: ChunkEntry, candidate: ChunkEntry): boolean {
    return (
      candidate === center ||
      !!candidate.contentDigest ||
      candidate.state === 'stored' ||
      candidate.displayed !== 'none' ||
      candidate.pendingFull ||
      candidate.pendingLod
    );
  }

  private ensureNeighborhoodWorkerData(
    e: ChunkEntry,
    now: number,
    step: LodStep,
  ): 'ready' | 'waiting-input' | 'withdraw' {
    let ready = true;
    for (let dz = -1; dz <= 1; dz++) {
      for (let dx = -1; dx <= 1; dx++) {
        const n = this.chunks.get(this.key(e.cx + dx, e.cz + dz));
        if (!n || n.state === 'absent' || n.state === 'error') continue;
        if (!this.neighborNeedsWorkerData(e, n)) continue;
        // Residency can change between planning and a cache miss.
        if (n.state !== 'stored' && !e.dirty && step > 1 && meshCoversTarget(e, step)) return 'withdraw';
        this.keepWorkerData(n, now);
        if (n.state === 'stored') continue;
        ready = false;
        this.scheduler.notify({ type: 'dependencyNeeded', centerKey: e.key, key: n.key, now });
        if (n.state === 'checking') this.queueIo('hash', n.key);
        else if (n.state === 'hashed') this.queueIo('fetch', n.key);
      }
    }
    return ready ? 'ready' : 'waiting-input';
  }

  // #endregion

  // #region Mesh requests

  private requestMesh(e: ChunkEntry, kind: MeshTaskKind, step: LodStep): boolean {
    if (e.pendingFull || e.pendingLod || this.meshJobs.size >= this.workers.length * MESH_PREPARATIONS_PER_WORKER)
      return false;
    const cache = this.neighborhoodCacheParts(e);
    if (!cache) {
      this.queueIo('hash', e.key);
      return false;
    }
    const version = this.beginPendingMesh(e, kind, step, cache);
    const lookup =
      cache.stable && !e.bypassMeshCache ? getCachedMesh({ ...cache.parts, step }) : Promise.resolve(undefined);
    void lookup
      .then((hit) => {
        const job = this.meshJobs.get(version);
        if (this.disposed || !job || !this.isCurrentMeshJob(version, job)) {
          this.finishMeshJob(version);
          return;
        }
        if (!hit?.column) {
          if (kind === 'full') this.fullCacheMisses++;
          else this.lodCacheMisses++;
          job.state = { phase: 'waiting-input' };
          this.flushMeshQueue();
          return;
        }
        // A neighbor can change while IndexedDB is reading the old key.
        // Leave the current display intact and let the scheduler retry.
        if (
          e.dirtyToken === job.dirtyToken &&
          this.scheduler.shouldAcceptMeshResult({
            entry: e,
            kind: kind,
            step: step,
            version: version,
            now: performance.now(),
          })
        ) {
          e.surfaceY = hit.column.surfaceY;
          e.biome = hit.column.biome;
          e.climate = hit.column.climate;
          if (hit.mode === 'full') {
            this.fullCacheHits++;
            this.applyMesh(e, { mode: 'full', sections: hit.sections }, version, 1);
          } else {
            this.lodCacheHits++;
            this.applyMesh(e, { mode: 'lod', mesh: hit.mesh }, version, step as LodStep);
          }
          this.clearDirtyIfUnchanged(e, job.dirtyToken);
        }
        this.finishMeshJob(version);
      })
      .catch((error) => {
        const job = this.finishMeshJob(version);
        if (!this.disposed && job) this.lastMeshFailure(job.entry, error);
      });
    return true;
  }

  private lastMeshFailure(e: ChunkEntry, error: unknown) {
    e.lastError = error instanceof Error ? error.message : String(error);
    this.markUnavailable(e, 'error', false, false);
    this.reportStats();
  }

  // #endregion

  // #region IO queues

  private queueIo(kind: IoQueueKind, key: string) {
    this.scheduler.notify({ type: kind === 'hash' ? 'hashNeeded' : 'fetchNeeded', key });
    this.scheduleIoFlush(kind, Math.max(20, (this.chunks.get(key)?.retryAt ?? 0) - performance.now()));
  }

  private flushIoQueue(kind: IoQueueKind) {
    if (this.disposed || !this.workers.length || this.stagingFull()) return;
    // Mesh completions also wake both I/O queues. Avoid walking workers and
    // pruning hundreds of demands when this queue has no work or retry.
    while (this.scheduler.hasQueuedIo(kind)) {
      const now = performance.now();
      const work = this.scheduler.nextWork({
        now,
        activeHashBatches: this.checking,
        activeFetchBatches: this.fetching,
        activeMeshTasks: this.workerExecution().activeTasks,
        maxMeshTasks: this.workers.length,
        entries: this.chunks,
        includeHash: kind === 'hash',
        includeFetch: kind === 'fetch',
        includeMesh: false,
        refinementSlots: 0,
      });
      const keys = (kind === 'hash' ? work.hashBatches[0] : work.fetchBatches[0]) ?? [];
      if (!keys.length) {
        const wakeAt = kind === 'hash' ? work.hashWakeAt : work.fetchWakeAt;
        if (wakeAt !== null) this.scheduleIoFlush(kind, Math.max(0, wakeAt - now));
        return;
      }
      if (kind === 'hash') void this.fetchHashBatch(keys);
      else void this.fetchBatch(keys);
    }
  }

  private scheduleIoFlush(kind: IoQueueKind, delayMs: number) {
    if (this.disposed) return;
    const dueAt = performance.now() + delayMs;
    if (this.ioTimer(kind) && this.ioWakeAt[kind] <= dueAt) return;
    const prior = this.ioTimer(kind);
    if (prior) clearTimeout(prior);
    this.ioWakeAt[kind] = dueAt;
    this.setIoTimer(
      kind,
      setTimeout(() => {
        this.setIoTimer(kind, null);
        this.ioWakeAt[kind] = Infinity;
        this.flushIoQueue(kind);
      }, delayMs),
    );
  }

  private ioTimer(kind: IoQueueKind): ReturnType<typeof setTimeout> | null {
    return kind === 'hash' ? this.hashTimer : this.fetchTimer;
  }

  private setIoTimer(kind: IoQueueKind, timer: ReturnType<typeof setTimeout> | null) {
    if (kind === 'hash') this.hashTimer = timer;
    else this.fetchTimer = timer;
  }

  private chunkBuffer(data: Uint8Array): ArrayBuffer {
    return data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength) as ArrayBuffer;
  }

  private dropWorkerColumn(e: ChunkEntry) {
    if (e.state === 'stored' || e.state === 'decoding' || e.workerReadyMask)
      this.broadcast({ type: 'drop', key: e.key });
    e.workerReadyMask = 0;
    e.decodingStartedAt = null;
  }

  // A replacement or deletion invalidates both camera data and the halo
  // used by every worker. Ordinary worker eviction keeps the camera data.
  private discardColumn(e: ChunkEntry) {
    this.dropWorkerColumn(e);
    e.estimatedColumnBytes = 0;
    e.climate = undefined;
    e.biome = this.opts.dimensionDef.defaultBiome;
    e.surfaceY = 64;
    e.announcedContentDigest = undefined;
  }

  private markUnavailable(
    e: ChunkEntry,
    state: Extract<ChunkState, 'absent' | 'error'>,
    clearSource = false,
    removeMesh = true,
  ) {
    const wasAbsent = e.state === 'absent';
    if (state === 'absent') this.resetIoRetry(e);
    if (clearSource) {
      this.discardColumn(e);
      e.contentDigest = null;
      e.resolution = undefined;
    } else this.dropWorkerColumn(e);
    e.state = state;
    this.invalidatePendingMeshes(e);
    if (state === 'absent' && !wasAbsent) this.markNeighborsDirty(e);
    if (removeMesh) this.removeDisplayedMesh(e);
  }

  private resetIoRetry(e: ChunkEntry) {
    e.retryAt = 0;
    e.retryAttempts = 0;
    e.lastError = undefined;
  }

  private retryIo(e: ChunkEntry, error: unknown) {
    e.lastError = (error instanceof Error ? error.message : String(error)).slice(0, 256);
    const retryable =
      error instanceof ResourceError
        ? error.retryable
        : error instanceof TypeError ||
          (error instanceof DOMException && ['TimeoutError', 'AbortError'].includes(error.name));
    if (!retryable) {
      this.markUnavailable(e, 'error', false, false);
      return;
    }
    e.retryAttempts++;
    if (error instanceof ResourceError && error.code === 'RESOURCE_VIEW_EXPIRED') e.resolution = undefined;
    this.activity.retries++;
    e.retryAt = performance.now() + chunkRetryDelayMs(e.retryAttempts);
    e.state = e.contentDigest ? 'hashed' : 'checking';
    if (e.state === 'checking') this.queueIo('hash', e.key);
    else this.queueIo('fetch', e.key);
    debugLog('chunk-runtime', 'io-retry', { key: e.key, attempt: e.retryAttempts, error: e.lastError });
  }

  private resetAfterSourceChange(e: ChunkEntry, digest: string) {
    this.removeDisplayedMesh(e);
    this.discardColumn(e);
    this.invalidatePendingMeshes(e);
    this.markNeighborsDirty(e);
    e.announcedContentDigest = digest;
    e.displayedVersion = -1;
    e.dirty = false;
  }

  private releaseWorkerData(e: ChunkEntry): boolean {
    if (!workerDataReleasable(e, performance.now())) return false;
    this.dropWorkerColumn(e);
    e.state = 'hashed';
    return true;
  }

  private applyResidencyPlan(keepKeys: ReadonlySet<string>, now: number) {
    const plan = selectResidencyReleases({
      entries: [...this.chunks.values()].map((entry) => ({ ...entry, workerCopies: this.workerReadyCount(entry) })),
      keepKeys,
      workers: this.workers.length,
      now,
      budget: this.budget,
      demandFor: (key) => this.scheduler.demandFor(key),
      isSatisfied: (entry) => this.scheduler.entrySatisfied(entry),
    });
    for (const key of plan.workerKeys) this.releaseWorkerData(this.chunks.get(key)!);
    for (const key of plan.meshKeys) this.removeDisplayedMesh(this.chunks.get(key)!);
  }

  async refreshResources() {
    const seq = ++this.refreshSeq;
    // Presence from a previous publication must not suppress new demands.
    // resolveChunks waits for the new view's shared coverage before any IO.
    if (resourceClient.current(this.opts.world)?.mode === 'public') {
      this.coverageSeq++;
      this.chunkCoverage = null;
      this.coverageError = null;
    }
    const selected = new Map(
      [...this.chunks].map(([key, entry]) => [key, { entry, resolution: entry.resolution, request: entry.ioRequest }]),
    );
    const obsolete = () => this.disposed || seq !== this.refreshSeq;
    let rows: ResolvedChunk[];
    try {
      rows = await resolveChunks(
        this.opts.world,
        this.opts.dimension,
        [...selected.values()].map(({ entry }) => ({ cx: entry.cx, cz: entry.cz })),
        this.requests.signal,
      );
    } catch (error) {
      // Replacing a canvas aborts its old terrain requests. A stale failure
      // must not surface as an initialization error on the replacement.
      if (obsolete()) return;
      throw error;
    }
    if (obsolete()) return;
    for (const row of rows) {
      const key = this.key(row.cx, row.cz);
      const snapshot = selected.get(key);
      if (!snapshot) continue;
      const { entry, resolution, request } = snapshot;
      if (this.chunks.get(key) !== entry || entry.resolution !== resolution || entry.ioRequest !== request) continue;
      if (row.missing) {
        entry.ioRequest = undefined;
        this.markUnavailable(entry, 'absent', true);
        continue;
      }
      entry.resolution = row;
      if (row.contentDigest !== entry.contentDigest) {
        // The new source revision supersedes the old body request as well as
        // its geometry. Its late reply must not regain ownership of this entry.
        entry.ioRequest = undefined;
        this.resetAfterSourceChange(entry, row.contentDigest);
        this.resetIoRetry(entry);
        entry.contentDigest = row.contentDigest ?? null;
        entry.state = 'hashed';
        this.queueIo('fetch', entry.key);
      }
    }
    await this.loadChunkSourceCoverage();
  }
  private handleFetchedResolution(payload: ResolvedChunk) {
    if (payload.head.renderRoot !== this.opts.renderRoot)
      throw new ResourceError('RESOURCE_VIEW_EXPIRED', 'chunk belongs to a different render root', true);
    const key = this.key(payload.cx, payload.cz);
    const e = this.chunks.get(key);
    if (!e || (e.state !== 'resolving' && e.state !== 'hashed' && e.state !== 'fetching')) return;
    if (payload.missing) {
      this.markUnavailable(e, 'absent', true);
      return;
    }
    const oldContentHash = e.contentDigest;
    const newContentHash = payload.contentDigest ?? null;
    if (oldContentHash && newContentHash && oldContentHash !== newContentHash) {
      this.resetAfterSourceChange(e, newContentHash);
    } else if (!oldContentHash && newContentHash) {
      // A mesh cache hit can satisfy this neighbor without any chunkReady.
      // Repair only geometry built while its digest was still unknown.
      this.markNeighborsDirty(e, true);
      e.announcedContentDigest = newContentHash;
    }
    e.contentDigest = payload.contentDigest ?? null;
    e.resolution = payload;
    if (e.state === 'resolving') this.resetIoRetry(e);
    if (e.state !== 'fetching') e.state = 'hashed';
  }

  private async fetchHashBatch(keys: string[]) {
    if (this.disposed) return;
    const entries = keys
      .map((key) => this.chunks.get(key))
      .filter((e): e is ChunkEntry => !!e && e.state === 'checking');
    if (!entries.length) return;
    const batch = new ChunkIoBatch(entries, 'resolving', this.requests.signal);
    this.checking++;
    const started = performance.now();
    const opId = this.metrics.begin('hashFetch', `${entries.length} hashes`);
    let resolved = false;
    try {
      const seen = new Set<string>();
      const payloads = await resolveChunks(
        this.opts.world,
        this.opts.dimension,
        entries.map((e) => ({ cx: e.cx, cz: e.cz })),
        batch.signal,
      );
      if (batch.signal.aborted) return;
      let missing = 0;
      for (const payload of payloads) {
        const key = this.key(payload.cx, payload.cz);
        seen.add(key);
        if (payload.missing) missing++;
        if (!batch.current(key, this.chunks)) continue;
        this.handleFetchedResolution(payload);
        if (!payload.missing) resolved = true;
      }
      for (const e of entries) {
        if (!seen.has(e.key) && batch.current(e.key, this.chunks)) this.markUnavailable(e, 'absent', true);
      }
      debugLog('chunk-runtime', 'hash-batch', { requested: entries.length, returned: payloads.length, missing });
    } catch (error) {
      if (batch.signal.aborted) return;
      debugLog('chunk-runtime', 'hash-batch-error', {
        requested: entries.length,
        error: error instanceof Error ? error.message : String(error),
      });
      for (const e of entries) {
        if (batch.current(e.key, this.chunks)) this.retryIo(e, error);
      }
      this.reportStats();
    } finally {
      this.metrics.finish(opId, performance.now() - started);
      batch.release();
      this.checking--;
      this.flushIoQueue('hash');
      // The first batch has no pending mesh callback to wake the queue.
      // Start cache lookups now instead of waiting for the next view tick.
      if (resolved && !this.meshJobs.size) this.flushMeshQueue();
    }
  }

  private handleFetchedChunk(payload: ChunkPayload) {
    const key = this.key(payload.cx, payload.cz);
    const e = this.chunks.get(key);
    if (!e || e.state !== 'fetching') return;
    if (!payload.data || payload.missing) {
      this.markUnavailable(e, 'absent', true);
      return;
    }
    const contentHash = payload.contentDigest ?? null;
    if (!contentHash) {
      this.markUnavailable(e, 'error', false, false);
      return;
    }
    const oldContentHash = e.contentDigest;
    if (oldContentHash && oldContentHash !== contentHash) {
      this.resetAfterSourceChange(e, contentHash);
    }
    e.contentDigest = payload.contentDigest ?? null;
    // IO may finish while a failed pool is backing off. No Worker can
    // acknowledge this payload yet; keep it eligible for a real dispatch.
    if (!this.workers.length) {
      e.state = 'hashed';
      this.queueIo('fetch', e.key);
      return;
    }
    e.state = 'decoding';
    e.decodingStartedAt = performance.now();
    this.resetIoRetry(e);
    e.workerReadyMask = 0;
    this.chunkBytesDecoded += payload.data.byteLength;
    this.activity.chunkDispatches++;
    this.activity.lastProgressAt = performance.now();
    const chunk = this.chunkBuffer(payload.data);
    const entities = payload.entities ? this.chunkBuffer(payload.entities) : undefined;
    if (payload.entities) this.chunkBytesDecoded += payload.entities.byteLength;
    try {
      this.sendChunkToWorkers(
        {
          type: 'chunk',
          key,
          contentDigest: contentHash,
          cx: e.cx,
          cz: e.cz,
          dimension: {
            hasSkyLight: this.opts.dimensionDef.hasSkyLight,
            cardinalLight: this.opts.dimensionDef.cardinalLight,
          },
        },
        chunk,
        entities,
      );
    } catch (error) {
      this.recoverWorkers(error instanceof Error ? error.message : String(error));
      this.queueIo('fetch', e.key);
    }
  }

  private async fetchBatch(keys: string[]) {
    if (this.disposed) return;
    const entries = keys.map((key) => this.chunks.get(key)).filter((e): e is ChunkEntry => !!e && e.state === 'hashed');
    if (!entries.length) return;
    const batch = new ChunkIoBatch(entries, 'fetching', this.requests.signal);
    this.fetching++;
    const started = performance.now();
    const opId = this.metrics.begin('chunkFetch', `${entries.length} chunks`);
    try {
      const seen = new Set<string>();
      const unresolved = entries.filter((e) => !e.resolution);
      if (unresolved.length) {
        const refreshed = await resolveChunks(
          this.opts.world,
          this.opts.dimension,
          unresolved.map((e) => ({ cx: e.cx, cz: e.cz })),
          batch.signal,
        );
        if (batch.signal.aborted) return;
        for (const row of refreshed)
          if (batch.current(this.key(row.cx, row.cz), this.chunks)) this.handleFetchedResolution(row);
      }
      const payloads = await readChunks(
        entries.filter((e) => batch.current(e.key, this.chunks)).map((e) => e.resolution!),
        this.budget.chunkDownloadConcurrency,
        batch.signal,
      );
      if (batch.signal.aborted) return;
      let missing = 0;
      let bytes = 0;
      for (const outcome of payloads) {
        const key = this.key(outcome.cx, outcome.cz);
        if (!batch.current(key, this.chunks)) continue;
        seen.add(key);
        if ('error' in outcome) {
          const entry = this.chunks.get(key);
          if (entry?.state === 'fetching') this.retryIo(entry, outcome.error);
          continue;
        }
        const { payload, resolution } = outcome;
        this.handleFetchedResolution(resolution);
        if (!payload.data || payload.missing) missing++;
        else bytes += payload.data.byteLength;
        this.handleFetchedChunk(payload);
      }
      for (const e of entries) {
        if (!seen.has(e.key) && batch.current(e.key, this.chunks)) this.markUnavailable(e, 'absent', true);
      }
      debugLog('chunk-runtime', 'chunk-batch', {
        requested: entries.length,
        returned: payloads.length,
        missing,
        bytes,
      });
    } catch (error) {
      if (batch.signal.aborted) return;
      debugLog('chunk-runtime', 'chunk-batch-error', {
        requested: entries.length,
        error: error instanceof Error ? error.message : String(error),
      });
      for (const e of entries) {
        if (batch.current(e.key, this.chunks)) this.retryIo(e, error);
      }
      this.reportStats();
    } finally {
      this.metrics.finish(opId, performance.now() - started);
      batch.release();
      this.fetching--;
      this.flushIoQueue('fetch');
    }
  }

  // #endregion

  // #region Worker messages

  private matchWorkerMeshReply(
    key: string,
    version: number,
    kind: MeshTaskKind,
    workerIndex: number,
  ): MeshJob | undefined {
    const job = this.meshJobs.get(version);
    if (!job) return undefined;
    if (
      job.state.phase !== 'worker' ||
      job.state.workerIndex !== workerIndex ||
      job.entry.key !== key ||
      job.kind !== kind
    ) {
      this.recoverWorkers('mesh worker returned a reply for a different task');
      return undefined;
    }
    return job;
  }

  private handleMessage(msg: WorkerResponse, workerIndex: number) {
    switch (msg.type) {
      case 'chunkReady': {
        this.metrics.record('parse', msg.profile?.parseMs, msg.key);
        const e = this.chunks.get(msg.key);
        if (!e) {
          this.broadcast({ type: 'drop', key: msg.key });
          return;
        }
        if ((e.state !== 'decoding' && e.state !== 'stored') || e.contentDigest !== msg.contentDigest) break;
        e.workerReadyMask |= 1 << workerIndex;
        e.estimatedColumnBytes = Math.max(e.estimatedColumnBytes, msg.profile?.estimatedColumnBytes ?? 0);
        e.biome = msg.biome;
        if (msg.climate) e.climate = msg.climate;
        e.surfaceY = msg.surfaceY;
        this.terrain.updateSurface(e.key, e.surfaceY);
        if (e.workerReadyMask !== this.allWorkersMask()) break;
        e.state = 'stored';
        e.decodingStartedAt = null;
        if (e.announcedContentDigest !== msg.contentDigest) {
          e.announcedContentDigest = msg.contentDigest;
          this.markNeighborsDirty(e);
        }
        this.scheduler.notify({ type: 'chunkStored', entry: e, now: performance.now() });
        this.flushMeshQueue();
        this.reportStats();
        break;
      }
      case 'chunkError': {
        const e = this.chunks.get(msg.key);
        if (e && e.contentDigest === msg.contentDigest) this.lastMeshFailure(e, new Error(msg.error));
        console.warn('chunk parse error', msg.key, msg.error);
        break;
      }
      case 'meshError': {
        if (!this.matchWorkerMeshReply(msg.key, msg.version, msg.kind, workerIndex)) return;
        const job = this.finishMeshJob(msg.version);
        if (job) {
          this.lastMeshFailure(job.entry, new Error(msg.error));
          this.reportStats();
        }
        console.warn('chunk mesh error', msg.key, msg.kind, msg.error);
        break;
      }
      case 'meshResult': {
        if (!this.matchWorkerMeshReply(msg.key, msg.version, 'full', workerIndex)) return;
        const job = this.finishMeshJob(msg.version, msg.profile?.meshMs);
        if (!job) return;
        const { entry: e, cacheParts, dirtyToken } = job;
        if (msg.profile?.missingInput) {
          this.recoverMissingWorkerInput(e, 1);
          return;
        }
        if (e.state !== 'stored') {
          this.reportStats();
          return;
        }
        const shouldDisplay = this.scheduler.shouldAcceptMeshResult({
          entry: e,
          kind: 'full',
          step: 1,
          version: msg.version,
          now: performance.now(),
        });
        if (cacheParts && e.climate)
          void putCachedMesh(
            { ...cacheParts, step: 1 },
            {
              mode: 'full',
              sections: msg.sections,
              column: { surfaceY: e.surfaceY, biome: e.biome, climate: e.climate },
            },
          ).catch(() => {});
        if (!shouldDisplay) {
          this.activity.discardedMeshes++;
          this.rescheduleStoredIfFresh(e);
          this.reportStats();
          return;
        }
        this.applyMesh(e, { mode: 'full', sections: msg.sections }, msg.version, 1, job.unknownMask);
        this.clearDirtyIfUnchanged(e, dirtyToken);
        this.reportStats();
        break;
      }
      case 'lodResult': {
        const job = this.matchWorkerMeshReply(msg.key, msg.version, 'lod', workerIndex);
        if (!job) return;
        if (!LOD_STEPS.includes(msg.step as LodStep) || msg.step <= 1 || msg.step !== job.step) {
          this.recoverWorkers('mesh worker returned an invalid or mismatched LOD step');
          return;
        }
        if (!this.finishMeshJob(msg.version, msg.profile?.meshMs)) return;
        const { entry: e, cacheParts, dirtyToken } = job;
        const step = msg.step as LodStep;
        if (msg.version < e.displayedVersion) return;
        if (msg.profile?.missingInput) {
          this.recoverMissingWorkerInput(e, step);
          return;
        }
        if (e.state !== 'stored') {
          this.reportStats();
          return;
        }
        const shouldDisplay = this.scheduler.shouldAcceptMeshResult({
          entry: e,
          kind: 'lod',
          step: step,
          version: msg.version,
          now: performance.now(),
        });
        if (cacheParts && e.climate)
          void putCachedMesh(
            { ...cacheParts, step },
            { mode: 'lod', mesh: msg.mesh, column: { surfaceY: e.surfaceY, biome: e.biome, climate: e.climate } },
          ).catch(() => {});
        if (!shouldDisplay) {
          this.activity.discardedMeshes++;
          this.rescheduleStoredIfFresh(e);
          this.reportStats();
          return;
        }
        this.applyMesh(e, { mode: 'lod', mesh: msg.mesh }, msg.version, step as LodStep, job.unknownMask);
        this.clearDirtyIfUnchanged(e, dirtyToken);
        this.reportStats();
        break;
      }
    }
  }

  private applyMesh(e: ChunkEntry, mesh: TerrainMesh, version: number, step: LodStep, unknownMask = 0) {
    this.activity.meshApplications++;
    this.activity.lastProgressAt = performance.now();
    const oldStep = e.displayed === 'full' ? 1 : e.displayedLodStep;
    Object.assign(e, this.terrain.replace(e, mesh, version, step));
    this.activity.installMs += performance.now() - this.activity.lastProgressAt;
    if (oldStep && step < oldStep) e.upgrades = (e.upgrades ?? 0) + 1;
    if (oldStep && step > oldStep) e.downgrades = (e.downgrades ?? 0) + 1;
    if (this.budget.meshFrameBytes && this.preloadTimer === undefined) {
      this.frameMeshBytes += e.meshBytes;
      this.frameMeshCount++;
    }
    e.displayedUnknownMask = unknownMask;
    this.scheduler.notify({ type: 'meshDisplayed', entry: e, kind: mesh.mode, step, version, now: performance.now() });
    if (mesh.mode === 'lod' && this.scheduler.demandFor(e.key)?.targetStep === 1) this.flushMeshQueue();
    debugLog('chunk-runtime', 'display-mesh', { key: e.key, mode: mesh.mode, step, meshBytes: e.meshBytes });
    this.reportStats();
  }

  private collectRenderStats(): ChunkRenderStats {
    let nbt = 0,
      lodReady = 0,
      lodRendered = 0,
      fullReady = 0,
      fullRendered = 0;
    for (const e of this.chunks.values()) {
      if (e.state === 'decoding' || e.state === 'stored') nbt++;
      if (e.meshBytes <= 0 || e.displayed === 'none') continue;
      if (e.displayed === 'lod') {
        lodReady++;
        if (this.terrain.hasVisibleMesh(e.key)) lodRendered++;
      } else {
        fullReady++;
        if (this.terrain.hasVisibleMesh(e.key)) fullRendered++;
      }
    }
    return { trackedChunks: this.chunks.size, nbt, lodReady, lodRendered, fullReady, fullRendered };
  }

  private collectProfileStats(): ChunkProfileStats {
    return {
      workerCount: this.workers.length,
      activeMeshTasks: this.workerExecution().activeTasks,
      workerChunkCopies: [...this.chunks.values()].reduce((sum, e) => sum + this.workerReadyCount(e), 0),
      estimatedWorkerBytes: [...this.chunks.values()].reduce(
        (sum, e) => sum + this.workerReadyCount(e) * e.estimatedColumnBytes,
        0,
      ),
      cacheLookups: [...this.meshJobs.values()].filter((job) => job.state.phase === 'cache').length,
      errorChunks: [...this.chunks.values()].filter((e) => e.state === 'error').length,
      retryingChunks: [...this.chunks.values()].filter((e) => e.retryAttempts > 0 && e.state !== 'error').length,
      displayedMeshBytes: this.terrain.meshBytes,
      chunkBytesDecoded: this.chunkBytesDecoded,
      ...this.metrics.snapshot(),
      fullCacheHits: this.fullCacheHits,
      fullCacheMisses: this.fullCacheMisses,
      lodCacheHits: this.lodCacheHits,
      lodCacheMisses: this.lodCacheMisses,
    };
  }

  private syncSchedulerStats(): ChunkSchedulerStats {
    const renderStats = this.collectRenderStats();
    this.schedulerStats = {
      ...renderStats,
      ...this.collectProfileStats(),
      ...this.scheduler.queueStats(this.chunks, performance.now()),
    };
    return this.schedulerStats;
  }

  private reportStats(force = false) {
    if (!this.onStats) return;
    const now = performance.now();
    if (!force && now - this.lastStatsReport < STATS_REPORT_INTERVAL_MS) return;
    this.lastStatsReport = now;
    this.onStats(this.syncSchedulerStats());
  }

  // #endregion

  // #region Cleanup

  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.endPreload();
    this.requests.abort();
    if (this.healthTimer) clearInterval(this.healthTimer);
    if (this.workerRestartTimer) clearTimeout(this.workerRestartTimer);
    this.coverageSeq++;
    this.terrain.dispose();
    this.chunks.clear();
    this.scheduler.clear();
    if (this.hashTimer) {
      clearTimeout(this.hashTimer);
      this.hashTimer = null;
    }
    if (this.fetchTimer) {
      clearTimeout(this.fetchTimer);
      this.fetchTimer = null;
    }
    for (const timer of this.deferredMeshTimers.values()) clearTimeout(timer);
    this.deferredMeshTimers.clear();
    this.meshJobs.clear();
    this.metrics.clear();
    for (const worker of this.workers) worker.terminate();
    this.workers = [];
  }

  // #endregion
}
