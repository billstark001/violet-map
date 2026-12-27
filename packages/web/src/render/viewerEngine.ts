import { readViewerCapabilities } from '../runtime/capabilities';
import { guardNavigationClose } from '../runtime/keyboardLock';
import { resolveViewerResourceBudget, type ViewerResourceBudget } from '../scheduling/resourceBudget';
import { ChunkScene } from './chunkScene';
import type { TopClipRange } from '../view/worldGeometry';
import { captureView } from './viewSnapshot';
import { TOP_MAP_MANIFEST_RETRY_MS, TOP_MAP_MAX_RADIUS_BLOCKS } from '../scheduling/topMapPolicy';
import { RESOURCE_LOAD_TIMEOUT_MS } from '../scheduling/resourcePolicy';
import { schedulerTuningForPreset, type SchedulerPreset } from '../scheduling/profiles';
import { type WorldCapabilities } from '@violet-map/core/contracts';
import type { BiomeMap, DimensionMap } from '@violet-map/core/domain';
import { ResourceError } from '@violet-map/core/resources';

import { PerspectiveCamera, OrthographicCamera, type ActiveCamera } from './camera';
import { fetchWorldCapabilities } from '../api';
import { Display, TerrainBuffers, type Rgb, type TransparencyDiagnosticSnapshot } from './display';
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
const DEFAULT_DIMENSION_DEF = {
  hasSkyLight: true,
  ambientLight: 0.18,
  sky: 'normal' as const,
  defaultBiome: 'minecraft:plains',
};

export type ViewMode = 'perspective' | 'topPerspective' | 'topOrthographic';

export interface CameraPositionRequest {
  x: number;
  y: number;
  z: number;
  yaw?: number;
  pitch?: number;
  seq: number;
}

export interface ViewerOptions {
  world: string;
  overlayMapId?: string;
  overlaysEnabled?: boolean;
  onOverlayStatus?: (status: OverlayDiagnosticSnapshot) => void;
  dimension: string;
  viewDistance: number;
  lodDistance: number;
  schedulerPreset: SchedulerPreset;
  fastMoveMultiplier: number;
  alwaysFast: boolean;
  inertiaEnabled: boolean;
  viewMode: ViewMode;
  topClipRange: TopClipRange;
  timeOfDay: number; // 0=正午, 0.5=午夜
  cameraTarget?: CameraPositionRequest;
  onStats?: (s: ViewerStatsPayload) => void;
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
  flightInput: ReturnType<FlyControls['inputDiagnostics']>;
  schedulerPreset: SchedulerPreset;
  chunkRuntime: ChunkRuntimeDiagnosticSnapshot | null;
  topMap: TopMapDiagnosticSnapshot;
  overlays: OverlayDiagnosticSnapshot;
  transparency: TransparencyDiagnosticSnapshot;
  sky: SkyDiagnosticSnapshot;
}

type ViewerDimensionDef = DimensionMap[string] | typeof DEFAULT_DIMENSION_DEF;

type SkyDiagnosticSnapshot = ReturnType<Display['setSky']>;

interface TerrainContext extends Pick<ViewerResources, 'renderRoot' | 'initPayload' | 'dimensions'> {
  budget: ViewerResourceBudget;
  buffers: TerrainBuffers;
}

interface Engine extends TerrainContext, ViewerCameras {
  releaseCloseGuard: () => void;
  display: Display;
  animation: number;
  activeCamera: ActiveCamera;
  flyControls: FlyControls;
  topPerspectiveControls: TopDownControls;
  topOrthographicControls: TopDownControls;
  topMap: TopMapRuntime;
  overlays: OverlayRuntime;
  overlayScene: OverlayScene;
  sky: SkyDiagnosticSnapshot;
  biomes: BiomeMap;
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
  activeViewMode: ViewMode;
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

function clamp01(value: number): number {
  return Math.min(Math.max(value, 0), 1);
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
  schedulerPreset: SchedulerPreset,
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
    flightInput: engine.flyControls.inputDiagnostics(),
    schedulerPreset,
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
  return dimensions[dimension] ?? DEFAULT_DIMENSION_DEF;
}

function pixelRatio() {
  const memory = (navigator as Navigator & { deviceMemory?: number }).deviceMemory;
  return Math.min(window.devicePixelRatio, memory !== undefined && memory <= 4 ? 1 : 1.5);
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

async function openCanvas(container: HTMLElement, terrain: TerrainBuffers) {
  const canvas = document.createElement('canvas');
  const ratio = pixelRatio();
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
  display.frame.clear = hexToRgb(0x78a7ff);
  const controls = createControls(canvas, cameras, initialView);
  const overlayScene = new OverlayScene(display, createOverlayMediaLoader(decodeOverlayMedia));
  const topMap = new TopMapRuntime(new TopMapScene(display.terrain), terrain.budget.topMapResidentTiles);

  const engine: Engine = {
    releaseCloseGuard: guardNavigationClose(canvas),
    ...terrain,
    ...cameras,
    display,
    animation: 0,
    activeCamera: cameras.perspectiveCamera,
    flyControls: controls.flyControls,
    topPerspectiveControls: controls.topPerspectiveControls,
    topOrthographicControls: controls.topOrthographicControls,
    topMap,
    overlays: new OverlayRuntime(overlayScene, overlayTransport),
    overlayScene,
    sky,
    biomes: resources.biomes,
  };
  engine.activeCamera = cameraForMode(engine, initialViewMode);
  setControlsEnabled(engine, initialViewMode);
  return engine;
}

function createResizeHandler(engine: Engine, container: HTMLElement): () => void {
  return () => {
    const width = Math.max(1, container.clientWidth);
    const height = Math.max(1, container.clientHeight);
    engine.perspectiveCamera.aspect = width / Math.max(1, height);
    engine.topPerspectiveControls.resize(width / Math.max(1, height), TOP_ORTHO_HEIGHT);
    resizeTopCamera(engine.topOrthographicCamera, width, height);
    engine.topOrthographicControls.resize(width / Math.max(1, height), TOP_ORTHO_HEIGHT);
    const ratio = pixelRatio();
    engine.display.resize(width * ratio, height * ratio);
  };
}

function disposeEngine(engine: Engine) {
  cancelAnimationFrame(engine.animation);
  engine.releaseCloseGuard();
  engine.flyControls.dispose();
  engine.topPerspectiveControls.dispose();
  engine.topOrthographicControls.dispose();
  engine.topMap.dispose();
  engine.overlays.dispose();
  engine.display.dispose();
  engine.display.canvas.remove();
}

function createFrameState(initialViewMode: ViewMode): FrameState {
  return {
    previousTime: performance.now(),
    activeViewMode: initialViewMode,
    lastStatsReport: 0,
    lastPersist: 0,
    lastUrlPersist: 0,
  };
}

function syncViewMode(engine: Engine, currentMode: ViewMode, nextMode: ViewMode): ViewMode {
  if (currentMode === nextMode) return currentMode;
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
  return nextMode;
}

function updateActiveControls(engine: Engine, viewMode: ViewMode, dt: number) {
  if (viewMode === 'topPerspective') engine.topPerspectiveControls.update(dt);
  else if (viewMode === 'topOrthographic') engine.topOrthographicControls.update(dt);
  else engine.flyControls.update(dt);
}

function updateChunksAndTopMap(
  engine: Engine,
  chunks: ChunkRuntime | null,
  props: ViewerOptions,
  capabilities: WorldCapabilities | null,
  now: number,
): ViewerDimensionDef {
  const topView = isTopViewMode(props.viewMode);
  const dimDef = dimensionDefinition(engine.dimensions, props.dimension);
  const offlineTopMap = topMapAvailable(capabilities, props.dimension);

  engine.topMap.configure(props.world, props.dimension, offlineTopMap);
  const view = captureView(engine.activeCamera, topView, props.topClipRange);
  chunks?.update(view, now);
  engine.topMap.update(view, now, chunks ? chunks.displayedChunkKeys() : new Set());

  return dimDef;
}

function dayFactorForDimension(dimDef: ViewerDimensionDef, timeOfDay: number): number {
  if (!dimDef?.hasSkyLight) return 0;
  return clamp01(Math.cos(timeOfDay * Math.PI * 2) * 2 + 0.5);
}

function resolveBiomeName(chunks: ChunkRuntime | null, dimDef: ViewerDimensionDef, camera: ActiveCamera): string {
  const ccx = Math.floor(camera.position.x / 16);
  const ccz = Math.floor(camera.position.z / 16);
  return chunks?.biomeAt(ccx, ccz) ?? dimDef?.defaultBiome ?? 'minecraft:plains';
}

function dimensionSkyMode(dimDef: ViewerDimensionDef): 'normal' | 'nether' | 'end' {
  if (dimDef?.sky === 'nether' || dimDef?.sky === 'end') return dimDef.sky;
  return 'normal';
}

function skyHexForBiome(dimensionSky: 'normal' | 'nether' | 'end', biome: BiomeMap[string]): number {
  if (dimensionSky === 'normal') return biome.effects.sky_color;
  if (dimensionSky === 'end') return 0x05010a;
  return biome.effects.fog_color;
}

function skyDimFactor(dimensionSky: 'normal' | 'nether' | 'end'): number {
  if (dimensionSky === 'nether') return 0.45;
  if (dimensionSky === 'end') return 0.8;
  return 1;
}

function fogDensity(dimensionSky: 'normal' | 'nether' | 'end'): number {
  if (dimensionSky === 'normal') return 0.0016;
  if (dimensionSky === 'nether') return 0.009;
  // End terrain should recede into the vanilla lavender void, not an opaque
  // overworld-grey volume. The linear render-distance fog still handles the
  // far edge, so only a light environmental component is needed here.
  return 0.0006;
}

function applyFogRange(engine: Engine, topView: boolean, dense: boolean, viewDistance: number, lodDistance: number) {
  const viewBlocks = viewDistance * 16;
  if (topView) {
    engine.display.frame.fogNear = 1e7;
    engine.display.frame.fogFar = 2e7;
    engine.display.frame.envFogDensity = 0;
    return;
  }
  engine.display.frame.fogNear = dense ? viewBlocks * 0.1 : viewBlocks * 0.6;
  engine.display.frame.fogFar = (viewDistance + lodDistance) * 16 * (dense ? 0.6 : 0.95);
}

function applyLightingAndFog(
  engine: Engine,
  chunks: ChunkRuntime | null,
  props: ViewerOptions,
  dimDef: ViewerDimensionDef,
  topView: boolean,
) {
  const camera = engine.activeCamera;
  const dayFactor = dayFactorForDimension(dimDef, props.timeOfDay);
  const dense = dimDef?.sky === 'nether';

  engine.display.frame.skyDarken = dimDef?.hasSkyLight ? 0.05 + 0.95 * dayFactor : 0;
  engine.display.frame.ambient = dimDef?.ambientLight ?? 0.18;
  applyFogRange(engine, topView, dense, props.viewDistance, props.lodDistance);

  const biomeName = resolveBiomeName(chunks, dimDef, camera);
  const biome = engine.biomes[biomeName] ?? engine.biomes['default'];
  if (!biome) return;

  const dimensionSky = dimensionSkyMode(dimDef);
  // The End's biome JSON historically carries a generic fog colour. Vanilla
  // supplies its own lavender End fog instead.
  const fog = dimensionSky === 'end' ? hexToRgb(0xa080a0) : hexToRgb(biome.effects.fog_color);
  const sky = hexToRgb(skyHexForBiome(dimensionSky, biome));
  const bright = 0.15 + 0.85 * (dimDef?.hasSkyLight ? dayFactor : 1);
  const skyDim = skyDimFactor(dimensionSky);

  const frame = engine.display.frame;
  const fogBright = dimensionSky === 'normal' ? bright : 1;
  for (let i = 0; i < 3; i++) {
    const skyColor = sky[i] * bright * skyDim;
    frame.sky[i] = skyColor;
    frame.clear[i] += (skyColor - frame.clear[i]) * 0.05;
    const horizon = (frame.horizon[i] = mix(fog[i] * fogBright, skyColor, dimensionSky === 'normal' ? 0.3 : 0.1));
    const fogColor = (frame.fogColor[i] = mix(horizon, frame.clear[i], dense ? 0.15 : 0.45));
    frame.envFogColor[i] = mix(
      fogColor,
      frame.clear[i],
      dimensionSky === 'normal' ? 0.35 : dimensionSky === 'end' ? 0.3 : 0.1,
    );
  }
  if (!topView) frame.envFogDensity = fogDensity(dimensionSky);
  frame.timeOfDay = props.timeOfDay;
  frame.dayFactor = dayFactor;
  frame.skyVisible = !topView && dimensionSky === 'normal';
}

function mix(a: number, b: number, t: number) {
  return a + (b - a) * t;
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
  const dt = Math.min((now - state.previousTime) / 1000, 0.1);
  state.previousTime = now;
  engine.display.frame.ticks = Math.floor(now / 50);
  state.activeViewMode = syncViewMode(engine, state.activeViewMode, props.viewMode);
  updateActiveControls(engine, props.viewMode, dt);

  const topView = isTopViewMode(props.viewMode);
  const dimDef = updateChunksAndTopMap(engine, chunks, props, capabilities, now);
  applyLightingAndFog(engine, chunks, props, dimDef, topView);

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
    dayFactor: dayFactorForDimension(dimDef, props.timeOfDay),
    sky: dimensionSkyMode(dimDef),
    ambient: dimDef.ambientLight,
    surfaceMaxY: props.topClipRange.maxY,
  });
  if (now - state.lastStatsReport > 250) props.onOverlayStatus?.(engine.overlays.diagnosticSnapshot());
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
    new ChunkScene(engine.buffers),
    engine.initPayload,
    {
      renderRoot: engine.renderRoot,
      world: props.world,
      sourceScope: resourceClient.current(props.world)!.sourceScope,
      dimension: props.dimension,
      dimensionDef: dimDef,
      topMapSurfaceYAt: (cx, cz) => topMap()?.surfaceYAtChunk(cx, cz) ?? null,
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
    const pending = openCanvas(this.container, buffers);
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
      const resize = createResizeHandler(engine, this.container);
      this.resizeObserver = new ResizeObserver(resize);
      this.resizeObserver.observe(this.container);
      const state = createFrameState(props.viewMode);
      resize();
      this.syncEngine(null, !!previous);
      const recover = () => {
        // A newer render root already has its own initialization in flight.
        if (generation === this.resourceGeneration) void this.initialize(resources);
      };
      const tick = () => {
        if (this.disposed || engine !== this.engine) return;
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
          engine.animation = requestAnimationFrame(tick);
        } catch (error) {
          if (engine.display.gpu.lost()) {
            recover();
            return;
          }
          if (!this.disposed) this.onError(error instanceof Error ? error.message : String(error));
        }
      };
      engine.animation = requestAnimationFrame(tick);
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
        ? diagnosticSnapshotForViewer(
            this.engine,
            this.chunks,
            this.latestStats,
            this.props.viewMode,
            this.props.schedulerPreset,
          )
        : null,
    );
  }

  /** Update live options without recreating the renderer or animation loop. */
  update(props: ViewerOptions): void {
    if (this.disposed) return;
    const previous = this.props;
    this.props = props;
    if (previous.world !== props.world || previous.dimension !== props.dimension) this.discardPreparation();
    if (previous.world !== props.world) this.loadWorldMetadata(props.world);
    if (previous.onDiagnosticSnapshotProvider !== props.onDiagnosticSnapshotProvider) {
      previous.onDiagnosticSnapshotProvider?.(null);
      this.registerDiagnostics(props.onDiagnosticSnapshotProvider);
    }
    this.syncEngine(previous);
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

function hexToRgb(hex: number): Rgb {
  return [((hex >> 16) & 255) / 255, ((hex >> 8) & 255) / 255, (hex & 255) / 255];
}
