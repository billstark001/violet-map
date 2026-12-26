import {
  type CurveFeature,
  type OverlayFeature,
  type OverlayManifest,
  type OverlayMediaReference,
} from '@violet-map/core/overlays';
import {
  boundsOf,
  buildAreaFill,
  buildAreaWall,
  curveBounds,
  mediaBounds,
  sampleCurve,
  type OverlayBounds,
} from './overlays';
import { PerspectiveCamera, type ActiveCamera } from './camera';
import type { Display } from './display';
import { log } from '../logger';

import {
  planOverlayAdmission,
  planOverlayFeatures,
  curveSamplingBudget,
  type OverlayCandidate,
} from '../scheduling/overlayPlanner';
import { OVERLAY_ADMISSION_LIMITS, OVERLAY_RETRY_MS } from '../scheduling/overlayPolicy';
import { OverlayMask } from './overlayMask';
import type { OverlayMediaResource, MediaDevice } from './overlayMedia';
import type { OverlayMediaLoader } from '../runtime/overlayMediaLoader';
import type { OverlayDisplay, OverlayDisplaySnapshot } from '../runtime/overlayDisplay';
import { OverlayResourcePool, type ResourceLease } from '../resources/overlayPool';

interface RecordBase {
  key: string;
  feature: OverlayFeature;
  order: number;
  bounds: OverlayBounds;
  object?: number;
  lease?: ResourceLease<OverlayMediaResource>;
  retryAt?: number;
  curve?: { positions: number[]; capped: boolean };
}

export interface OverlayFrame {
  camera: ActiveCamera;
  topView: boolean;
  width: number;
  height: number;
  now: number;
  dayFactor: number;
  sky: 'normal' | 'nether' | 'end';
  ambient: number;
  surfaceMaxY: number;
}

export class OverlayScene implements OverlayDisplay {
  private readonly mask: OverlayMask;
  private readonly records = new Map<string, RecordBase>();
  private pool = new OverlayResourcePool<OverlayMediaResource>();
  private media = new Map<string, OverlayMediaReference>();
  private readonly issues = new Map<string, string>();
  private enabled = false;
  private disposed = false;
  private suppressed = 0;
  private samplingLimited = 0;
  private curvePoints = 0;
  private matrix: number[] = [];
  private lastViewport = '';
  constructor(
    private readonly display: Pick<Display, 'gpu'>,
    private readonly loadMedia: OverlayMediaLoader<OverlayMediaResource, MediaDevice>,
  ) {
    this.mask = new OverlayMask(display.gpu);
  }

  setEnabled(enabled: boolean) {
    this.enabled = enabled;
    this.display.gpu.overlay_visible(enabled);
    if (!enabled) this.mask.dispose();
  }

  reset() {
    this.clear();
    this.pool.dispose();
    this.pool = new OverlayResourcePool<OverlayMediaResource>();
  }

  apply(manifest: OverlayManifest) {
    const nextMedia = new Map(
      manifest.media.map((item) => [`${item.version.assetId}/${item.version.versionId}`, item]),
    );
    this.media = nextMedia;
    const wanted = new Set<string>();
    for (const { key, feature, order } of planOverlayFeatures(manifest)) {
      wanted.add(key);
      const existing = this.records.get(key);
      if (existing && JSON.stringify(existing.feature) === JSON.stringify(feature)) {
        existing.order = order;
        if (existing.object !== undefined) this.display.gpu.overlay_order(existing.object, order);
        continue;
      }
      if (existing) {
        this.release(existing);
        this.records.delete(key);
      }
      try {
        const bounds = this.featureBounds(feature);
        this.records.set(key, { key, feature, order, bounds });
      } catch (error) {
        this.issue(key, error);
      }
    }
    for (const [key, record] of this.records)
      if (!wanted.has(key)) {
        this.release(record);
        this.records.delete(key);
        this.issues.delete(key);
      }
    for (const key of this.issues.keys()) if (key !== 'manifest' && !wanted.has(key)) this.issues.delete(key);
    const ordered = [...this.records.entries()].sort((a, b) => a[1].order - b[1].order);
    this.records.clear();
    for (const [key, record] of ordered) this.records.set(key, record);
    this.mask.invalidate();
    this.lastViewport = '';
  }
  private featureBounds(feature: OverlayFeature): OverlayBounds {
    if (feature.kind === 'curve')
      return curveBounds(feature, feature.style.widthUnit === 'blocks' ? feature.style.width / 2 : 0);
    if (feature.kind === 'area')
      return boundsOf(
        feature.ring.flatMap((p) => [
          [p[0], feature.minY, p[1]],
          [p[0], feature.maxY, p[1]],
        ]),
      );
    const item = this.media.get(`${feature.assetId}/${feature.versionId}`);
    if (!item) throw new Error(`unknown media version ${feature.assetId}/${feature.versionId}`);
    return mediaBounds(feature, item.version);
  }
  render(frame: OverlayFrame) {
    if (this.disposed || !this.enabled) return;
    const camera = frame.camera;
    const matrix = camera.viewProjection();
    const viewport = frame.width + '/' + frame.height;
    const resample = viewport !== this.lastViewport || matrix.some((v, i) => v !== this.matrix[i]);
    if (resample) {
      this.matrix = matrix;
      this.lastViewport = viewport;
    }
    this.suppressed = 0;
    this.samplingLimited = 0;
    let maskBounds: { min: [number, number]; max: [number, number] } | null = null;
    const viewBounds = this.topBounds(frame);
    const candidates: OverlayCandidate[] = [];
    for (const record of this.records.values()) {
      const f = record.feature;
      let visible: boolean;
      if (f.kind === 'area' && frame.topView)
        visible =
          record.bounds.max[0] >= viewBounds.min[0] &&
          record.bounds.min[0] <= viewBounds.max[0] &&
          record.bounds.max[2] >= viewBounds.min[1] &&
          record.bounds.min[2] <= viewBounds.max[1];
      else {
        const { min, max } = record.bounds;
        let padding = 0;
        if (f.kind === 'curve' && f.style.widthUnit === 'pixels') {
          const distance =
            camera.position.distanceTo({
              x: (min[0] + max[0]) / 2,
              y: (min[1] + max[1]) / 2,
              z: (min[2] + max[2]) / 2,
            }) + Math.hypot(max[0] - min[0], max[1] - min[1], max[2] - min[2]);
          const span =
            camera instanceof PerspectiveCamera
              ? 2 * distance * Math.tan((camera.fov * Math.PI) / 360)
              : camera.top - camera.bottom;
          padding = (span * f.style.width) / (camera.zoom * Math.max(1, frame.height));
        }
        visible = camera.intersects(
          padding ? min.map((v) => v - padding) : min,
          padding ? max.map((v) => v + padding) : max,
          matrix,
        );
      }
      candidates.push({
        key: record.key,
        feature: f,
        spatiallyVisible: visible,
        retryAt: record.retryAt,
        active: record.object !== undefined || !!record.lease || !!record.curve,
        curvePoints: record.curve ? record.curve.positions.length / 3 : 0,
      });
    }
    const plan = planOverlayAdmission(
      candidates,
      {
        now: frame.now,
        topView: frame.topView,
        projectionChanged: resample,
      },
      OVERLAY_ADMISSION_LIMITS,
    );
    this.suppressed = plan.suppressed;
    for (const key of plan.release) this.release(this.records.get(key)!);
    for (const admission of plan.admitted) {
      const record = this.records.get(admission.key)!;
      const f = record.feature;
      if (admission.activate) {
        try {
          this.activate(record);
        } catch (error) {
          record.retryAt = frame.now + OVERLAY_RETRY_MS;
          this.issue(record.key, error);
        }
      }
      if (admission.sample && record.curve) this.sample(record, frame);
      if (record.curve?.capped) this.samplingLimited++;
      if (f.kind === 'area' && frame.topView && record.object !== undefined) {
        const min: [number, number] = [
            Math.max(record.bounds.min[0], viewBounds.min[0]),
            Math.max(record.bounds.min[2], viewBounds.min[1]),
          ],
          max: [number, number] = [
            Math.min(record.bounds.max[0], viewBounds.max[0]),
            Math.min(record.bounds.max[2], viewBounds.max[1]),
          ];
        if (!maskBounds) maskBounds = { min, max };
        else
          for (let axis = 0; axis < 2; axis++) {
            maskBounds.min[axis] = Math.min(maskBounds.min[axis], min[axis]);
            maskBounds.max[axis] = Math.max(maskBounds.max[axis], max[axis]);
          }
      }
    }
    this.mask.update(frame.topView ? maskBounds : null, this.worldPerPixel(frame));
    const normal = frame.sky === 'normal';
    const hemisphere = normal ? 0.4 + frame.dayFactor * 1.1 : Math.max(0.65, frame.ambient * 2);
    const sun = normal ? 0.3 + frame.dayFactor * 2 : 0.7;
    const tint = frame.sky === 'nether' ? [1, 0.5271, 0.3515] : frame.sky === 'end' ? [0.5776, 0.4969, 1] : [1, 1, 1];
    this.display.gpu.overlay_frame(
      frame.topView,
      new Float32Array([frame.width, frame.height, hemisphere, sun, ...tint, 0]),
    );
  }
  private topBounds(frame: OverlayFrame) {
    const c = frame.camera;
    const halfH =
      c instanceof PerspectiveCamera
        ? (Math.max(c.near, c.position.y + 2048) * Math.tan((c.fov * Math.PI) / 360)) / c.zoom
        : (c.top - c.bottom) / c.zoom / 2;
    const halfW = c instanceof PerspectiveCamera ? halfH * c.aspect : (c.right - c.left) / c.zoom / 2;
    return {
      min: [c.position.x - halfW, c.position.z - halfH] as [number, number],
      max: [c.position.x + halfW, c.position.z + halfH] as [number, number],
    };
  }
  private worldPerPixel(frame: OverlayFrame) {
    const c = frame.camera;
    return c instanceof PerspectiveCamera
      ? (2 * Math.max(c.near, c.position.y - frame.surfaceMaxY) * Math.tan((c.fov * Math.PI) / 360)) /
          c.zoom /
          Math.max(1, frame.height)
      : (c.top - c.bottom) / c.zoom / Math.max(1, frame.height);
  }
  private activate(record: RecordBase) {
    const feature = record.feature;
    record.retryAt = undefined;
    this.issues.delete(record.key);
    if (feature.kind === 'area') {
      const fill = buildAreaFill(feature),
        wall = buildAreaWall(feature);
      record.object = this.display.gpu.overlay_area(
        record.order,
        JSON.stringify(feature),
        fill.positions,
        fill.indices,
        wall.positions,
        wall.indices,
      );
      this.mask.invalidate();
    } else if (feature.kind === 'curve') {
      record.curve = { positions: [], capped: false };
    } else {
      const item = this.media.get(`${feature.assetId}/${feature.versionId}`);
      if (!item) throw new Error('unknown pinned media version');
      const lease = this.pool.acquire(`${item.version.digest}:${item.version.mediaType}:decode-v1`, (signal) =>
        this.loadMedia(item, signal, this.display.gpu.overlay_limit(), this.display.gpu),
      );
      record.lease = lease;
      lease.promise
        .then((resource) => {
          if (this.disposed || record.lease !== lease) return;
          record.object = resource.instantiate(feature, record.order);
        })
        .catch((error) => {
          if (record.lease !== lease || this.disposed) return;
          lease.release();
          record.lease = undefined;
          record.retryAt = performance.now() + OVERLAY_RETRY_MS;
          if (!(error instanceof DOMException && error.name === 'AbortError')) this.issue(record.key, error);
        });
    }
  }
  private sample(record: RecordBase, frame: OverlayFrame) {
    const feature = record.feature as CurveFeature;
    try {
      const sampled = sampleCurve(feature, {
        projection: { matrix: this.matrix, width: frame.width, height: frame.height },
        ...curveSamplingBudget(this.curvePoints, record.curve!.positions.length / 3, OVERLAY_ADMISSION_LIMITS),
      });
      record.curve!.capped = sampled.capped;
      const origin = feature.nodes[0].anchor,
        positions = sampled.points.flatMap((point) => point.map((v, i) => v - origin[i]));
      const previous = record.curve!.positions;
      if (previous.length !== positions.length || positions.some((v, i) => v !== previous[i])) {
        const id = this.display.gpu.overlay_curve(record.order, JSON.stringify(feature), new Float32Array(positions));
        if (record.object !== undefined) this.display.gpu.overlay_remove(record.object);
        record.object = id;
        this.curvePoints += (positions.length - previous.length) / 3;
        record.curve!.positions = positions;
      }
    } catch (error) {
      this.issue(record.key, error);
      this.release(record);
      record.retryAt = frame.now + OVERLAY_RETRY_MS;
    }
  }
  private issue(key: string, error: unknown) {
    const message = error instanceof Error ? error.message : String(error);
    if (this.issues.get(key) !== message) log('warn', 'overlay', message, { feature: key });
    this.issues.set(key, message);
  }
  private release(record: RecordBase) {
    if (record.curve) this.curvePoints -= record.curve.positions.length / 3;
    if (record.object !== undefined) {
      this.display.gpu.overlay_remove(record.object);
      if (record.feature.kind === 'area') this.mask.invalidate();
    }
    record.object = undefined;
    record.curve = undefined;
    record.lease?.release();
    record.lease = undefined;
  }
  private clear() {
    for (const record of this.records.values()) this.release(record);
    this.records.clear();
    this.media.clear();
    this.mask.dispose();
    this.issues.clear();
    this.suppressed = this.samplingLimited = 0;
  }
  /** Retained instances, in manifest order. Bounds use the same transforms as admission. */
  objects() {
    return [...this.records.values()].flatMap((record) => {
      if (record.object === undefined) return [];
      const { feature, bounds } = record;
      const position =
        feature.kind === 'media' ? feature.position : feature.kind === 'curve' ? feature.nodes[0].anchor : bounds.min;
      const scale = feature.kind === 'media' ? feature.scale : [1, 1, 1];
      return [{ id: record.object, position, scale, bounds }];
    });
  }

  diagnosticSnapshot(): OverlayDisplaySnapshot {
    const resources = this.pool.snapshot();
    return {
      features: this.records.size,
      active: [...this.records.values()].filter((record) => record.object !== undefined || record.lease).length,
      suppressed: this.suppressed,
      versions: resources.versions,
      pending: resources.pending,
      resourceBytes: resources.bytes,
      maskBytes: this.mask.bytes,
      maskLimited: this.mask.layout?.limited ?? false,
      samplingLimited: this.samplingLimited,
      curvePoints: this.curvePoints,
      errors: [...this.issues].slice(0, 20).map(([feature, message]) => ({ feature, message })),
    };
  }
  dispose() {
    if (this.disposed) return;
    this.disposed = true;
    this.clear();
    this.pool.dispose();
  }
}
