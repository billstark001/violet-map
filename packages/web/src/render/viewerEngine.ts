import { mobileViewer, readViewerCapabilities } from '../runtime/capabilities';
import { FramePacer, scenePixelRatio, type FrameSettings } from './framePacing';
import { guardNavigationClose } from '../runtime/keyboardLock';
import { resolveViewerResourceBudget, type ViewerResourceBudget } from '../scheduling/resourceBudget';
import { ChunkScene } from './chunkScene';
import type { TopClipRange } from '../view/worldGeometry';
import { captureView } from './viewSnapshot';
import { TOP_MAP_MANIFEST_RETRY_MS, TOP_MAP_MAX_RADIUS_BLOCKS } from '../scheduling/topMapPolicy';
import { RESOURCE_LOAD_TIMEOUT_MS } from '../scheduling/resourcePolicy';
import { schedulerTuningForPreset, type SchedulerPreset } from '../scheduling/profiles';
import { type WorldCapabilities } from '@violet-map/core/contracts';
import { environmentAt } from './environment';
import { resolveTerrainView, type ResolvedTerrainView, type TerrainViewSettings } from '../view/terrainView';
import type { BiomeMap, DimensionMap } from '@violet-map/core/domain';
import { ResourceError } from '@violet-map/core/resources';

import { PerspectiveCamera, OrthographicCamera, type ActiveCamera } from './camera';
import { fetchWorldCapabilities } from '../api';
import { Display, TerrainBuffers, type TransparencyDiagnosticSnapshot } from './display';
import { loadViewerResources, type ViewerResources } from '../runtime/viewerResources';
import { browserStorage, readStored } from '../browserStorage';
import { resourceClient } from '../resources/client';
import { serviceCapabilities } from '../runtime';
import {
  buildViewUrl,
  lookAtTargetFromParams,
  readInitialView,
  VIEW_STORAGE_KEY,
  type InitialView,
} from './cameraState';
import { ChunkRuntime, type ChunkRuntimeDiagnosticSnapshot } from '../runtime/chunkRuntime';
import { EMPTY_CHUNK_SCHEDULER_STATS, type ChunkSchedulerStats } from '../diagnostics/contracts';
import { clampFlyPitch, FlyControls, normalizeFlyYaw, TopDownControls, type FlyView } from './controls';

import { OverlayScene } from './overlayScene';
import { OverlayRuntime, overlayTransport } from '../runtime/overlayRuntime';
import { createOverlayMediaLoader } from '../runtime/overlayMediaLoader';
import { decodeOverlayMedia } from './overlayMedia';
import type { OverlayDiagnosticSnapshot } from '../diagnostics/overlay';
import { TopMapScene } from './topMapScene';
import { TopMapRuntime, type TopMapDiagnosticSnapshot } from '../runtime/topMapRuntime';

const TOP_CAMERA_HEIGHT = 1024;
const TOP_ORTHO_HEIGHT = 512;
const TOP_PERSPECTIVE_FOV = 50;
const LONG_RANGE_CAMERA_FAR = TOP_MAP_MAX_RADIUS_BLOCKS + 2 * 512;

export type ViewMode = 'perspective' | 'topPerspective' | 'topOrthographic';

export interface CameraPositionRequest {
  x: number;
  y: number;
  z: number;
  yaw?: number;
  pitch?: number;
  seq: number;
}

export interface ViewerOptions extends FrameSettings {
  world: string;
  overlayMapId?: string;
  overlaysEnabled?: boolean;
  onOverlayStatus?: (status: OverlayDiagnosticSnapshot) => void;
  dimension: string;
  viewDistance: number;
  lodDistance: number;
  terrainView: TerrainViewSettings;
  onTerrainView?: (value: ResolvedTerrainView) => void;
  schedulerPreset: SchedulerPreset;
  fastMoveMultiplier: number;
  alwaysFast: boolean;
  inertiaEnabled: boolean;
  viewMode: ViewMode;
  topClipRange: TopClipRange;
  timeOfDay: number; // 0=正午, 0.5=午夜
  cameraTarget?: CameraPositionRequest;
  onStats?: (s: ViewerStatsPayload) => void;
  onFrameStats?: (stats: ReturnType<FramePacer['snapshot']>) => void;
  onDiagnosticSnapshotProvider?: (provider: (() => ViewerDiagnosticSnapshot | null) | null) => void;
}

export type ViewerStatsPayload = ChunkSchedulerStats & {
  pos: [number, number, number];
  yaw: number;
  pitch: number;
  viewMode: ViewMode;
};

export interface ViewerDiagnosticSnapshot {
  schema: 2;
  capturedAt: string;
  browser: {
    userAgent: string;
    language: string;
    devicePixelRatio: number;
  };
  camera: ViewerStatsPayload;
  frames: ReturnType<FramePacer['snapshot']> & {
    canvas: [number, number];
    mobile: boolean;
    budget: ViewerResourceBudget;
    settings: FrameSettings;
  };
  flightInput: ReturnType<FlyControls['inputDiagnostics']>;
  schedulerPreset: SchedulerPreset;
  chunkRuntime: ChunkRuntimeDiagnosticSnapshot | null;
  topMap: TopMapDiagnosticSnapshot;
  overlays: OverlayDiagnosticSnapshot;
  transparency: TransparencyDiagnosticSnapshot;
  sky: SkyDiagnosticSnapshot;
  terrainView?: ResolvedTerrainView;
  biomeSamples?: ReturnType<typeof environmentAt>['biomeSamples'];
  gpuTiming: ReturnType<Display['timingSnapshot']>;
}

type ViewerDimensionDef = DimensionMap[string];

type SkyDiagnosticSnapshot = ReturnType<Display['setSky']>;

interface TerrainContext extends Pick<ViewerResources, 'renderRoot' | 'initPayload' | 'dimensions'> {
  budget: ViewerResourceBudget;
  buffers: TerrainBuffers;
}

interface Engine extends TerrainContext, ViewerCameras {
  releaseCloseGuard: () => void;
  display: Display;
  pacing: FramePacer;
  frameEvents: AbortController;
  activeCamera: ActiveCamera;
  flyControls: FlyControls;
  topPerspectiveControls: TopDownControls;
  topOrthographicControls: TopDownControls;
  topMap: TopMapRuntime;
  overlays: OverlayRuntime;
  overlayScene: OverlayScene;
  sky: SkyDiagnosticSnapshot;
  biomes: BiomeMap;
  terrainView?: ResolvedTerrainView;
  biomeSamples?: ReturnType<typeof environmentAt>['biomeSamples'];
  lodPolicy: 'budget' | 'project' | 'surface';
}

interface ViewerCameras {
  perspectiveCamera: PerspectiveCamera;
  topPerspectiveCamera: PerspectiveCamera;
  topOrthographicCamera: OrthographicCamera;
}

interface ViewerControls {
  flyControls: FlyControls;
  topPerspectiveControls: TopDownControls;
  topOrthographicControls: TopDownControls;
}

interface FrameState {
  previousTime: number;
  lastStatsReport: number;
  lastPersist: number;
  lastUrlPersist: number;
}

interface FrameContext {
  engine: Engine;
  chunks: ChunkRuntime | null;
  latestStats: ChunkSchedulerStats;
  props: ViewerOptions;
  capabilities: WorldCapabilities | null;
  state: FrameState;
}

function persistView(view: FlyView, updateUrl: boolean) {
  try {
    browserStorage('localStorage')?.setItem(VIEW_STORAGE_KEY, JSON.stringify(view));
  } catch {
    // Storage can be unavailable in private or restricted contexts.
  }
  if (updateUrl) {
    try {
      history.replaceState(null, '', buildViewUrl(location.pathname, location.search, location.hash, view));
    } catch {
      // Sandboxed frames and browser history rate limits must not interrupt a frame.
    }
  }
}

function cameraView(camera: ActiveCamera, yaw: number, pitch: number): FlyView {
  return {
    x: camera.position.x,
    y: camera.position.y,
    z: camera.position.z,
    yaw: normalizeFlyYaw(yaw),
    pitch: clampFlyPitch(pitch),
  };
}

function resizeTopCamera(camera: OrthographicCamera, width: number, height: number) {
  const aspect = Math.max(1, width) / Math.max(1, height);
  camera.left = (-TOP_ORTHO_HEIGHT * aspect) / 2;
  camera.right = (TOP_ORTHO_HEIGHT * aspect) / 2;
  camera.top = TOP_ORTHO_HEIGHT / 2;
  camera.bottom = -TOP_ORTHO_HEIGHT / 2;
}

function isTopViewMode(mode: ViewMode): boolean {
  return mode === 'topPerspective' || mode === 'topOrthographic';
}

function cameraForMode(engine: ViewerCameras, mode: ViewMode): ActiveCamera {
  if (mode === 'topPerspective') return engine.topPerspectiveCamera;
  if (mode === 'topOrthographic') return engine.topOrthographicCamera;
  return engine.perspectiveCamera;
}

function setControlsEnabled(engine: Engine, mode: ViewMode) {
  engine.flyControls.setEnabled(mode === 'perspective');
  engine.topPerspectiveControls.setEnabled(mode === 'topPerspective');
  engine.topOrthographicControls.setEnabled(mode === 'topOrthographic');
}

function cameraOrientation(camera: ActiveCamera): { yaw: number; pitch: number } {
  return { yaw: normalizeFlyYaw(camera.rotation.y), pitch: clampFlyPitch(camera.rotation.x) };
}

function orientationForMode(camera: ActiveCamera, viewMode: ViewMode): { yaw: number; pitch: number } {
  if (isTopViewMode(viewMode)) return { yaw: 0, pitch: -Math.PI / 2 };
  return cameraOrientation(camera);
}

function statsForCamera(s: ChunkSchedulerStats, camera: ActiveCamera, viewMode: ViewMode): ViewerStatsPayload {
  const orientation = orientationForMode(camera, viewMode);
  return {
    ...s,
    pos: [camera.position.x, camera.position.y, camera.position.z],
    yaw: orientation.yaw,
    pitch: orientation.pitch,
    viewMode,
  };
}

function diagnosticSnapshotForViewer(
  engine: Engine,
  chunks: ChunkRuntime | null,
  stats: ChunkSchedulerStats,
  viewMode: ViewMode,
  props: ViewerOptions,
): ViewerDiagnosticSnapshot {
  return {
    schema: 2,
    capturedAt: new Date().toISOString(),
    browser: {
      userAgent: navigator.userAgent,
      language: navigator.language,
      devicePixelRatio: window.devicePixelRatio,
    },
    camera: statsForCamera(stats, engine.activeCamera, viewMode),
    frames: {
      ...engine.pacing.snapshot(),
      canvas: [engine.display.canvas.width, engine.display.canvas.height],
      mobile: mobileViewer,
      budget: engine.budget,
      settings: { renderScale: props.renderScale, frameRate: props.frameRate, idleThrottle: props.idleThrottle },
    },
    terrainView: engine.terrainView,
    biomeSamples: engine.biomeSamples,
    gpuTiming: engine.display.timingSnapshot(),
    flightInput: engine.flyControls.inputDiagnostics(),
    schedulerPreset: props.schedulerPreset,
    chunkRuntime: chunks?.diagnosticSnapshot() ?? null,
    topMap: engine.topMap.diagnosticSnapshot(),
    overlays: engine.overlays.diagnosticSnapshot(),
    transparency: engine.display.diagnosticSnapshot(),
    sky: engine.sky,
  };
}

function topMapAvailable(capabilities: WorldCapabilities | null, dimension: string): boolean {
  return capabilities?.dimensions[dimension]?.hasTopMap === true;
}

function dimensionDefinition(dimensions: DimensionMap, dimension: string): ViewerDimensionDef {
  const def = dimensions[dimension];
  if (!def?.visual || !def.tracks)
    throw new Error(`Missing visual attributes for ${dimension}. Re-import the client and republish resources.`);
  return def;
}

function pixelRatio(scale: FrameSettings['renderScale']) {
  const memory = (navigator as Navigator & { deviceMemory?: number }).deviceMemory;
  return scenePixelRatio(scale, window.devicePixelRatio, mobileViewer, memory);
}

function createPerspectiveCamera(
  container: HTMLElement,
  initialView: InitialView,
  params: URLSearchParams,
): PerspectiveCamera {
  const camera = new PerspectiveCamera(
    75,
    Math.max(1, container.clientWidth) / Math.max(1, container.clientHeight),
    0.1,
    LONG_RANGE_CAMERA_FAR,
  );
  camera.position.set(initialView.x, initialView.y, initialView.z);
  const lookAtTarget = initialView.hasAngles ? null : lookAtTargetFromParams(params, camera.position);
  if (initialView.hasAngles) camera.rotation.set(initialView.pitch, initialView.yaw, 0);
  if (lookAtTarget) camera.lookAt(...lookAtTarget);
  return camera;
}

function createTopPerspectiveCamera(container: HTMLElement, initialView: InitialView): PerspectiveCamera {
  const camera = new PerspectiveCamera(
    TOP_PERSPECTIVE_FOV,
    Math.max(1, container.clientWidth) / Math.max(1, container.clientHeight),
    1,
    LONG_RANGE_CAMERA_FAR,
  );
  camera.position.set(initialView.x, Math.max(TOP_CAMERA_HEIGHT, initialView.y), initialView.z);
  camera.rotation.set(-Math.PI / 2, 0, 0);
  return camera;
}

function createTopOrthographicCamera(container: HTMLElement, initialView: InitialView): OrthographicCamera {
  const camera = new OrthographicCamera();
  resizeTopCamera(camera, container.clientWidth, container.clientHeight);
  camera.near = -2000;
  camera.far = 3000;
  camera.position.set(initialView.x, Math.max(TOP_CAMERA_HEIGHT, initialView.y), initialView.z);
  camera.rotation.set(-Math.PI / 2, 0, 0);
  return camera;
}

function createCameras(container: HTMLElement, initialView: InitialView): ViewerCameras {
  const params = new URLSearchParams(location.search);
  return {
    perspectiveCamera: createPerspectiveCamera(container, initialView, params),
    topPerspectiveCamera: createTopPerspectiveCamera(container, initialView),
    topOrthographicCamera: createTopOrthographicCamera(container, initialView),
  };
}

function createControls(domElement: HTMLElement, cameras: ViewerCameras, initialView: InitialView): ViewerControls {
  const flyControls = new FlyControls(
    domElement,
    cameras.perspectiveCamera,
    initialView.hasAngles ? { yaw: initialView.yaw, pitch: initialView.pitch } : undefined,
  );
  const topPerspectiveControls = new TopDownControls(domElement, cameras.topPerspectiveCamera);
  const topOrthographicControls = new TopDownControls(domElement, cameras.topOrthographicCamera);

  return { flyControls, topPerspectiveControls, topOrthographicControls };
}

async function openCanvas(container: HTMLElement, terrain: TerrainBuffers, scale: FrameSettings['renderScale']) {
  const canvas = document.createElement('canvas');
  const ratio = pixelRatio(scale);
  canvas.width = Math.max(1, Math.floor(container.clientWidth * ratio));
  canvas.height = Math.max(1, Math.floor(container.clientHeight * ratio));
  canvas.style.width = canvas.style.height = '100%';
  return Display.open(canvas, undefined, { mipmaps: true, terrain });
}

function createEngine(
  display: Display,
  terrain: TerrainContext,
  cameras: ViewerCameras,
  resources: ViewerResources,
  initialView: InitialView,
  initialViewMode: ViewMode,
): Engine {
  const { canvas } = display;
  display.setAtlas(resources.atlas);
  const sky = display.setSky(resources.sky);
  const controls = createControls(canvas, cameras, initialView);
  const overlayScene = new OverlayScene(display, createOverlayMediaLoader(decodeOverlayMedia));
  const params = new URLSearchParams(window.location.search);
  const policy = params.get('lodPolicy');
  display.frame.debugSources = params.get('terrainDebug') === 'source';
  display.measureQueue = params.get('terrainDebug') === 'timings';
  const topMap = new TopMapRuntime(
    new TopMapScene(display.terrain, {
      cardinalLighting: params.get('wallLight') === 'cardinal',
      useWallColors: params.get('wallColor') !== 'a',
    }),
    terrain.budget.topMapResidentTiles,
  );
  const pacing = new FramePacer();
  const frameEvents = new AbortController();
  const listen = { signal: frameEvents.signal, passive: true };
  document.addEventListener('visibilitychange', () => pacing.reset(performance.now()), listen);
  const wake = () => pacing.wake(performance.now());
  document.addEventListener('keydown', wake, listen);
  canvas.addEventListener('pointerdown', wake, listen);
  canvas.addEventListener('wheel', wake, listen);

  const engine: Engine = {
    releaseCloseGuard: guardNavigationClose(canvas),
    ...terrain,
    ...cameras,
    display,
    pacing,
    frameEvents,
    activeCamera: cameras.perspectiveCamera,
    flyControls: controls.flyControls,
    topPerspectiveControls: controls.topPerspectiveControls,
    topOrthographicControls: controls.topOrthographicControls,
    topMap,
    lodPolicy: policy === 'budget' || policy === 'project' ? policy : 'surface',
    overlays: new OverlayRuntime(overlayScene, overlayTransport),
    overlayScene,
    sky,
    biomes: resources.biomes,
  };
  engine.activeCamera = cameraForMode(engine, initialViewMode);
  setControlsEnabled(engine, initialViewMode);
  return engine;
}

function createResizeHandler(
  engine: Engine,
  container: HTMLElement,
  scale: () => FrameSettings['renderScale'],
): () => void {
  return () => {
    const width = Math.max(1, container.clientWidth);
    const height = Math.max(1, container.clientHeight);
    engine.perspectiveCamera.aspect = width / Math.max(1, height);
    engine.topPerspectiveControls.resize(width / Math.max(1, height), TOP_ORTHO_HEIGHT);
    resizeTopCamera(engine.topOrthographicCamera, width, height);
    engine.topOrthographicControls.resize(width / Math.max(1, height), TOP_ORTHO_HEIGHT);
    const ratio = pixelRatio(scale());
    engine.pacing.wake(performance.now());
    engine.display.resize(width * ratio, height * ratio);
  };
}

function disposeEngine(engine: Engine) {
  engine.pacing.cancel();
  engine.frameEvents.abort();
  engine.releaseCloseGuard();
  engine.flyControls.dispose();
  engine.topPerspectiveControls.dispose();
  engine.topOrthographicControls.dispose();
  engine.topMap.dispose();
  engine.overlays.dispose();
  engine.display.dispose();
  engine.display.canvas.remove();
}

function createFrameState(): FrameState {
  return {
    previousTime: performance.now(),
    lastStatsReport: 0,
    lastPersist: 0,
    lastUrlPersist: 0,
  };
}

function syncViewMode(engine: Engine, nextMode: ViewMode) {
  const source = engine.activeCamera;
  if (isTopViewMode(nextMode)) {
    const targetControls =
      nextMode === 'topPerspective' ? engine.topPerspectiveControls : engine.topOrthographicControls;
    targetControls.setPosition(source.position.x, Math.max(TOP_CAMERA_HEIGHT, source.position.y), source.position.z);
    engine.activeCamera = cameraForMode(engine, nextMode);
  } else {
    engine.flyControls.setPosition(source.position.x, engine.perspectiveCamera.position.y, source.position.z);
    engine.activeCamera = engine.perspectiveCamera;
  }
  setControlsEnabled(engine, nextMode);
}

function updateActiveControls(engine: Engine, viewMode: ViewMode, dt: number) {
  if (viewMode === 'topPerspective') engine.topPerspectiveControls.update(dt);
  else if (viewMode === 'topOrthographic') engine.topOrthographicControls.update(dt);
  else engine.flyControls.update(dt);
}

function updateTerrain(
  engine: Engine,
  chunks: ChunkRuntime | null,
  props: ViewerOptions,
  capabilities: WorldCapabilities | null,
  now: number,
) {
  const topView = isTopViewMode(props.viewMode);
  const dimDef = dimensionDefinition(engine.dimensions, props.dimension);
  const offlineTopMap = topMapAvailable(capabilities, props.dimension);

  engine.topMap.configure(props.world, props.dimension, offlineTopMap);
  const view = captureView(engine.activeCamera, topView, props.topClipRange);
  const environment = environmentAt(
    dimDef,
    engine.biomes,
    topView ? null : chunks,
    engine.activeCamera.position,
    props.timeOfDay,
  );
  const limit = engine.budget.topMapResidentTiles;
  const terrain = resolveTerrainView(props.terrainView, {
    activeRadiusChunks: chunks?.activeRadiusChunks ?? props.terrainView.onlineRadius,
    horizonCapChunks: limit <= 48 ? 80 : limit <= 72 ? 96 : 128,
    hasTopMap: offlineTopMap && engine.topMap.available,
    topView,
    wet: environment.wet,
    envFogNear: environment.envFogNear,
    envFogFar: environment.envFogFar,
  });
  engine.terrainView = terrain;
  engine.biomeSamples = environment.biomeSamples;
  const frame = engine.display.frame;
  Object.assign(frame, environment);
  frame.envFogNear = terrain.envFog.enabled ? terrain.envFog.near : 0;
  frame.envFogFar = terrain.envFog.enabled ? terrain.envFog.far : 0;
  frame.fogNear = terrain.edgeFog.enabled ? terrain.edgeFog.near : 0;
  frame.fogFar = terrain.edgeFog.enabled ? terrain.edgeFog.far : 0;
  frame.terrainRadius = topView ? 0 : terrain.coverageBlocks;
  if (topView || frame.debugSources) frame.skyVisible = false;
  if (frame.debugSources) frame.clear = [0, 0, 1];
  chunks?.update(view, now, false, {
    pixelHeight: engine.display.canvas.height,
    fogFar: terrain.coverageBlocks,
    terrain,
    lodPolicy: engine.lodPolicy,
    mobile: mobileViewer,
    outerMeshBytes: engine.budget.workerBytes / 4,
  });
  engine.topMap.update(
    view,
    now,
    chunks ? chunks.displayedChunkKeys() : new Set(),
    topView ? undefined : terrain.visibleBlocks,
  );
  return dimDef;
}

function getPersistableView(engine: Engine, camera: ActiveCamera, viewMode: ViewMode): FlyView {
  const flyView = engine.flyControls.getView();
  return isTopViewMode(viewMode) ? cameraView(camera, flyView.yaw, flyView.pitch) : flyView;
}

function maybeReportStats(
  state: FrameState,
  now: number,
  latestStats: ChunkSchedulerStats,
  camera: ActiveCamera,
  viewMode: ViewMode,
  onStats?: ViewerOptions['onStats'],
) {
  if (now - state.lastStatsReport <= 250) return;
  onStats?.(statsForCamera(latestStats, camera, viewMode));
  state.lastStatsReport = now;
}

function maybePersistActiveView(
  state: FrameState,
  now: number,
  engine: Engine,
  camera: ActiveCamera,
  viewMode: ViewMode,
) {
  if (now - state.lastPersist <= 500) return;
  const updateUrl = now - state.lastUrlPersist > 1500;
  persistView(getPersistableView(engine, camera, viewMode), updateUrl);
  state.lastPersist = now;
  if (updateUrl) state.lastUrlPersist = now;
}

function renderFrame({ engine, chunks, latestStats, props, capabilities, state }: FrameContext) {
  const now = performance.now();
  const dt = engine.pacing.motionSeconds(now, state.previousTime);
  state.previousTime = now;
  engine.display.frame.ticks = Math.floor(now / 50);
  updateActiveControls(engine, props.viewMode, dt);

  const topView = isTopViewMode(props.viewMode);
  const dimDef = updateTerrain(engine, chunks, props, capabilities, now);

  const camera = engine.activeCamera;
  engine.overlays.configure(
    props.overlayMapId ?? null,
    props.dimension,
    !!props.overlaysEnabled && !!serviceCapabilities().delivery.families.includes('overlay-media'),
  );
  engine.overlays.tick(now);
  engine.overlayScene.render({
    camera,
    topView,
    width: engine.display.canvas.clientWidth,
    height: engine.display.canvas.clientHeight,
    now,
    dayFactor: engine.display.frame.dayFactor,
    sky: dimDef.sky,
    ambient: Math.max(...engine.display.frame.ambient),
    surfaceMaxY: props.topClipRange.maxY,
  });
  if (now - state.lastStatsReport > 250) {
    if (engine.terrainView)
      props.onTerrainView?.({
        ...engine.terrainView,
        tiles: engine.terrainView.hasTopMap && !topView ? engine.topMap.visibleCoverage() : undefined,
      });
    props.onOverlayStatus?.(engine.overlays.diagnosticSnapshot());
    props.onFrameStats?.(engine.pacing.snapshot());
  }
  maybeReportStats(state, now, latestStats, camera, props.viewMode, props.onStats);
  maybePersistActiveView(state, now, engine, camera, props.viewMode);
  engine.display.draw(camera);
}

function createChunkRuntime(
  engine: TerrainContext,
  props: ViewerOptions,
  topMap: () => TopMapRuntime | undefined,
): ChunkRuntime {
  const dimDef = dimensionDefinition(engine.dimensions, props.dimension);
  return new ChunkRuntime(
    new ChunkScene(engine.buffers, (cx, cz) => topMap()?.surfaceYAtChunk(cx, cz, true) != null),
    engine.initPayload,
    {
      renderRoot: engine.renderRoot,
      world: props.world,
      sourceScope: resourceClient.current(props.world)!.sourceScope,
      dimension: props.dimension,
      dimensionDef: dimDef,
      topMapSurfaceYAt: (cx, cz) => topMap()?.surfaceYAtChunk(cx, cz) ?? null,
      hasSurface: (cx, cz) => topMap()?.canReplaceLod(cx, cz) ?? false,
      surfaceDetailAt: (cx, cz) => topMap()?.surfaceDetailAtChunk(cx, cz) ?? null,
      disableLod: false,
      scheduling: schedulerTuningForPreset(props.schedulerPreset, props.viewDistance, props.lodDistance),
    },
    engine.budget,
  );
}

function updateFastMovement(engine: Engine, props: ViewerOptions) {
  for (const controls of [engine.flyControls, engine.topPerspectiveControls, engine.topOrthographicControls])
    controls.setFastMultiplier(props.fastMoveMultiplier, props.alwaysFast);
}

function moveCameraToTarget(engine: Engine, target: CameraPositionRequest, viewMode: ViewMode) {
  if (viewMode === 'topPerspective') {
    engine.topPerspectiveControls.setPosition(target.x, Math.max(TOP_CAMERA_HEIGHT, target.y), target.z);
    engine.activeCamera = engine.topPerspectiveCamera;
  } else if (viewMode === 'topOrthographic') {
    engine.topOrthographicControls.setPosition(target.x, Math.max(TOP_CAMERA_HEIGHT, target.y), target.z);
    engine.activeCamera = engine.topOrthographicCamera;
  } else {
    engine.flyControls.setPosition(target.x, target.y, target.z);
    if (Number.isFinite(target.yaw) || Number.isFinite(target.pitch)) {
      const current = engine.flyControls.getView();
      engine.flyControls.setAngles(
        Number.isFinite(target.yaw) ? target.yaw! : current.yaw,
        Number.isFinite(target.pitch) ? target.pitch! : current.pitch,
      );
    }
    engine.activeCamera = engine.perspectiveCamera;
  }
  setControlsEnabled(engine, viewMode);
}

function updateRuntimeAfterCameraTarget(engine: Engine, chunks: ChunkRuntime | null, props: ViewerOptions) {
  const topView = isTopViewMode(props.viewMode);
  chunks?.update(captureView(engine.activeCamera, topView, props.topClipRange), performance.now(), true);
}

/**
 * Owns the canvas, WebGPU resources and world lifecycle independently of UI
 * rendering. Call update with current options and dispose when the host is
 * removed. Updates during resource loading apply to the eventual engine;
 * disposed controllers ignore all late resources and capability responses.
 */
export class ViewerController {
  private engine: Engine | null = null;
  private chunks: ChunkRuntime | null = null;
  private preparing: ChunkRuntime | null = null;
  private latestStats: ChunkSchedulerStats = { ...EMPTY_CHUNK_SCHEDULER_STATS };
  private capabilities: WorldCapabilities | null = null;
  private worldRequest: AbortController | null = null;
  private capabilityRequest?: AbortController;
  private capabilityRetry?: ReturnType<typeof setTimeout>;
  private releaseWorld?: () => void;
  private disposed = false;
  private resourceRequest = new AbortController();
  private resourceGeneration = 0;
  private readonly unsubscribe: () => void;
  private resizeObserver: ResizeObserver | null = null;

  constructor(
    private readonly container: HTMLElement,
    private props: ViewerOptions,
    private readonly onError: (message: string) => void,
    private readonly onReady?: () => void,
  ) {
    this.unsubscribe = resourceClient.subscribe((previous, current) => {
      this.discardPreparation();
      // A publication can add or remove Top Maps without changing the world,
      // render root or source scope. Only the selected world owns this request.
      if (this.props.world && resourceClient.current(this.props.world) === current) this.refreshCapabilities();
      if (current.renderRoot !== previous.renderRoot) {
        this.resourceRequest.abort();
        this.resourceRequest = new AbortController();
        void this.initialize();
      } else if (current.sourceScope !== previous.sourceScope && resourceClient.current(this.props.world) === current) {
        this.syncEngine(null);
      } else {
        void this.chunks?.refreshResources().catch((error) => this.onError(String(error)));
        void this.engine?.overlays.refresh();
      }
    });
    this.loadWorldMetadata(props.world);
    this.registerDiagnostics(props.onDiagnosticSnapshotProvider);
    void this.initialize();
  }

  private discardPreparation() {
    this.preparing?.dispose();
    this.preparing = null;
  }

  private prepareTerrain(resources: ViewerResources, buffers: TerrainBuffers) {
    const terrain: TerrainContext = {
      buffers,
      budget: resolveViewerResourceBudget(readViewerCapabilities()),
      renderRoot: resources.renderRoot,
      initPayload: resources.initPayload,
      dimensions: resources.dimensions,
    };
    const initialView = readInitialView(location.search, readStored(browserStorage('localStorage'), VIEW_STORAGE_KEY));
    const cameras = createCameras(this.container, initialView);
    const props = this.props;
    const head = props.world && resourceClient.current(props.world);
    // Only the initial load has no live terrain. Never run two worker pools
    // during device recovery or a resource-root replacement.
    if (!this.engine && head && head.renderRoot === resources.renderRoot) {
      const chunks = createChunkRuntime(terrain, props, () => this.engine?.topMap);
      this.preparing = chunks;
      buffers.onRejectedColumn = (cx, cz, error) => chunks.rejectPreloadedColumn(cx, cz, error);
      const camera = cameraForMode(cameras, props.viewMode);
      chunks.preload(captureView(camera, isTopViewMode(props.viewMode), props.topClipRange), (error) => {
        this.discardPreparation();
        this.onError(error instanceof Error ? error.message : String(error));
      });
    }
    return { resources, terrain, cameras, initialView };
  }

  private async initialize(restoring?: ViewerResources): Promise<void> {
    const generation = ++this.resourceGeneration;
    const controller = this.resourceRequest;
    // Device selection and shader compilation overlap resource fetches. The
    // canvas stays detached until its verified atlas and sky are installed.
    const buffers = new TerrainBuffers();
    const pending = openCanvas(this.container, buffers, this.props.renderScale);
    let attached = false;
    try {
      const preparation = Promise.resolve(restoring ?? loadViewerResources(controller.signal)).then((resources) => {
        controller.signal.throwIfAborted();
        return this.prepareTerrain(resources, buffers);
      });
      const [{ resources, terrain, cameras, initialView }, display] = await Promise.all([preparation, pending]);
      for (;;) {
        const world = this.props.world;
        if (!world) break;
        const lifetime = this.worldRequest;
        if (!lifetime) throw new Error('selected world has no metadata lifetime');
        try {
          const head = await resourceClient.head(world, false, AbortSignal.any([controller.signal, lifetime.signal]));
          if (lifetime !== this.worldRequest) continue;
          if (head.renderRoot !== resources.renderRoot)
            throw new ResourceError(
              'RESOURCE_VIEW_EXPIRED',
              'world and render resources belong to different roots',
              true,
            );
          resourceClient.assertCurrent(head, world);
          break;
        } catch (error) {
          if (!controller.signal.aborted && lifetime !== this.worldRequest) continue;
          throw error;
        }
      }
      if (this.disposed || generation !== this.resourceGeneration) return;
      const props = this.props;
      const previous = restoring ? this.engine : null;
      // Controls on the previous canvas can move during asynchronous recovery.
      const restoredView = previous && { ...previous.flyControls.getView(), hasAngles: true };
      const engine = createEngine(
        display,
        terrain,
        restoredView ? createCameras(this.container, restoredView) : cameras,
        resources,
        restoredView ?? initialView,
        props.viewMode,
      );
      if (previous) {
        for (const key of ['topPerspectiveCamera', 'topOrthographicCamera'] as const) {
          const {
            position: { x, y, z },
            zoom,
          } = previous[key];
          engine[key].position.set(x, y, z);
          engine[key].zoom = zoom;
        }
      }
      if (this.engine) {
        this.chunks?.dispose();
        this.chunks = null;
        this.resizeObserver?.disconnect();
        disposeEngine(this.engine);
      }
      this.container.appendChild(engine.display.canvas);
      this.engine = engine;
      attached = true;
      const resize = createResizeHandler(engine, this.container, () => this.props.renderScale);
      this.resizeObserver = new ResizeObserver(resize);
      this.resizeObserver.observe(this.container);
      const state = createFrameState();
      resize();
      this.syncEngine(null, !!previous);
      const recover = () => {
        // A newer render root already has its own initialization in flight.
        if (generation === this.resourceGeneration) void this.initialize(resources);
      };
      const tick = (timestamp: number) => {
        if (this.disposed || engine !== this.engine) return;
        if (document.hidden) {
          engine.pacing.schedule(tick);
          return;
        }
        const options = this.props;
        if (options.idleThrottle || options.frameRate !== 'native') {
          const busy =
            options.idleThrottle &&
            (engine.flyControls.isInteracting() ||
              engine.topPerspectiveControls.isInteracting() ||
              engine.topOrthographicControls.isInteracting() ||
              engine.topMap.loading ||
              !!this.chunks?.loading ||
              document.pointerLockElement === engine.display.canvas);
          if (!engine.pacing.shouldDraw(timestamp, options, busy)) {
            engine.pacing.schedule(tick);
            return;
          }
        }
        // Recreate all GPU handles and reload resident terrain after device loss.
        if (engine.display.gpu.lost()) {
          recover();
          return;
        }
        try {
          renderFrame({
            engine,
            chunks: this.chunks,
            latestStats: this.latestStats,
            props: this.props,
            capabilities: this.capabilities,
            state,
          });
          engine.pacing.record(state.previousTime, performance.now());
          engine.pacing.schedule(tick);
        } catch (error) {
          if (engine.display.gpu.lost()) {
            recover();
            return;
          }
          if (!this.disposed) this.onError(error instanceof Error ? error.message : String(error));
        }
      };
      engine.pacing.schedule(tick);
      this.onReady?.();
    } catch (error) {
      if (this.disposed || generation !== this.resourceGeneration) return;
      controller.abort();
      if (!this.disposed) this.onError(error instanceof Error ? error.message : String(error));
    } finally {
      if (generation === this.resourceGeneration) this.discardPreparation();
      if (!attached)
        void pending.then(
          (d) => d.dispose(),
          () => {},
        );
    }
  }

  private loadWorldMetadata(world: string): void {
    this.worldRequest?.abort();
    this.releaseWorld?.();
    this.releaseWorld = world ? resourceClient.retainWorld(world) : undefined;
    this.worldRequest = world ? new AbortController() : null;
    this.capabilities = null;
    this.refreshCapabilities();
  }

  private cancelCapabilities(): void {
    this.capabilityRequest?.abort();
    clearTimeout(this.capabilityRetry);
  }

  private refreshCapabilities(): void {
    this.cancelCapabilities();
    if (this.disposed || !this.worldRequest) return;
    const request = new AbortController();
    this.capabilityRequest = request;
    const signal = AbortSignal.any([request.signal, AbortSignal.timeout(RESOURCE_LOAD_TIMEOUT_MS)]);
    void fetchWorldCapabilities(this.props.world, signal)
      .then((value) => {
        if (!request.signal.aborted) this.capabilities = value;
      })
      .catch(() => {
        if (!request.signal.aborted)
          this.capabilityRetry = setTimeout(() => this.refreshCapabilities(), TOP_MAP_MANIFEST_RETRY_MS);
      });
  }

  private registerDiagnostics(register: ViewerOptions['onDiagnosticSnapshotProvider']): void {
    register?.(() =>
      this.engine
        ? diagnosticSnapshotForViewer(this.engine, this.chunks, this.latestStats, this.props.viewMode, this.props)
        : null,
    );
  }

  /** Update live options without recreating the renderer or animation loop. */
  update(props: ViewerOptions): void {
    if (this.disposed) return;
    const previous = this.props;
    this.props = props;
    if (this.engine) {
      // The new controls can receive input before the next capped frame.
      if (previous.viewMode !== props.viewMode) syncViewMode(this.engine, props.viewMode);
      if (previous.idleThrottle !== props.idleThrottle || previous.frameRate !== props.frameRate)
        this.engine.pacing.reset(performance.now());
      else this.engine.pacing.wake(performance.now());
      if (previous.renderScale !== props.renderScale)
        createResizeHandler(this.engine, this.container, () => props.renderScale)();
    }
    if (previous.world !== props.world || previous.dimension !== props.dimension) this.discardPreparation();
    if (previous.world !== props.world) this.loadWorldMetadata(props.world);
    if (previous.onDiagnosticSnapshotProvider !== props.onDiagnosticSnapshotProvider) {
      previous.onDiagnosticSnapshotProvider?.(null);
      this.registerDiagnostics(props.onDiagnosticSnapshotProvider);
    }
    this.syncEngine(previous);
  }

  setTouchKey(code: string, down: boolean) {
    if (down) this.engine?.pacing.wake(performance.now());
    this.engine?.flyControls.setTouchKey(code, down);
  }

  private syncEngine(previous: ViewerOptions | null, restoring = false): void {
    const engine = this.engine;
    if (!engine) return;
    const props = this.props;
    if (
      !previous ||
      previous.fastMoveMultiplier !== props.fastMoveMultiplier ||
      previous.alwaysFast !== props.alwaysFast
    )
      updateFastMovement(engine, props);
    if (!previous || previous.inertiaEnabled !== props.inertiaEnabled)
      engine.flyControls.setInertiaEnabled(props.inertiaEnabled);
    const contextChanged = !previous || previous.world !== props.world || previous.dimension !== props.dimension;
    if (contextChanged) {
      this.chunks?.dispose();
      this.chunks = null;
      this.latestStats = { ...EMPTY_CHUNK_SCHEDULER_STATS };
    }
    if (props.world && !resourceClient.current(props.world)) {
      const lifetime = this.worldRequest;
      void resourceClient.head(props.world, false, lifetime?.signal).then(
        () => {
          if (!this.disposed && lifetime === this.worldRequest && this.props.world === props.world)
            this.syncEngine(null);
        },
        (error) => {
          if (!this.disposed && lifetime === this.worldRequest && this.props.world === props.world)
            this.onError(String(error));
        },
      );
      return;
    }
    if (contextChanged) {
      if (props.world) {
        const chunks = this.preparing ?? createChunkRuntime(engine, props, () => engine.topMap);
        this.preparing = null;
        chunks.onStats = (stats) => {
          this.latestStats = stats;
          this.props.onStats?.(statsForCamera(stats, engine.activeCamera, this.props.viewMode));
        };
        this.chunks = chunks;
      }
    }
    if (
      contextChanged ||
      previous?.schedulerPreset !== props.schedulerPreset ||
      previous?.viewDistance !== props.viewDistance ||
      previous?.lodDistance !== props.lodDistance
    ) {
      this.chunks?.setScheduling(
        schedulerTuningForPreset(props.schedulerPreset, props.viewDistance, props.lodDistance),
      );
      this.chunks?.update(
        captureView(engine.activeCamera, isTopViewMode(props.viewMode), props.topClipRange),
        performance.now(),
        true,
      );
    }
    const target = props.cameraTarget;
    if (!restoring && target && (!previous || target.seq !== previous.cameraTarget?.seq)) {
      moveCameraToTarget(engine, target, props.viewMode);
      persistView(getPersistableView(engine, engine.activeCamera, props.viewMode), true);
      props.onStats?.(statsForCamera(this.latestStats, engine.activeCamera, props.viewMode));
      updateRuntimeAfterCameraTarget(engine, this.chunks, props);
    }
  }

  /** Idempotently stop work and release CPU/GPU ownership before removing the host. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.unsubscribe();
    this.resourceGeneration++;
    this.resourceRequest.abort();
    this.discardPreparation();
    this.releaseWorld?.();
    this.worldRequest?.abort();
    this.cancelCapabilities();
    this.worldRequest = null;
    this.props.onDiagnosticSnapshotProvider?.(null);
    this.resizeObserver?.disconnect();
    this.chunks?.dispose();
    this.chunks = null;
    if (this.engine) disposeEngine(this.engine);
    this.engine = null;
  }
}
