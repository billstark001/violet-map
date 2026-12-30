import type { RenderLayer, MeshBuffers, SectionMesh } from '@violet-renderer/data/mesh';
import { surfaceRepresentationAllowed } from '../view/representation';
import type { ViewState } from '../view/state';
import { meshByteLength, SECTION_VISIBILITY_ALL } from '../view/meshBuffers';
import type { TerrainDisplay } from './display';
import { WORLD_MIN_Y, WORLD_MAX_Y, type TopClipRange } from '../view/worldGeometry';
import type { LodStep, TerrainMesh, TerrainChunk, ChunkDisplayState } from '../view/terrain';
import type { ChunkDisplay } from '../runtime/chunkDisplay';

interface FullSectionRender {
  key: string;
  chunkKey: string;
  cx: number;
  sy: number;
  cz: number;
  visibility: number;
  meshes: number[];
  specialMeshes: number[];
  specialVisible: boolean;
  visible: boolean;
}

interface ChunkSceneEntry extends TerrainChunk, ChunkDisplayState {
  lod: number | null;
  lodVisible: boolean;
  fullSections: FullSectionRender[];
}

const SECTION_VISIBILITY_DIRS = ['down', 'up', 'north', 'south', 'west', 'east'] as const;
const SECTION_NEIGHBOR: [number, number, number][] = [
  [0, -1, 0],
  [0, 1, 0],
  [0, 0, -1],
  [0, 0, 1],
  [-1, 0, 0],
  [1, 0, 0],
];
const SECTION_OPPOSITE = [1, 0, 3, 2, 5, 4] as const;

export class ChunkScene implements ChunkDisplay {
  private readonly chunks = new Map<string, ChunkSceneEntry>();
  private readonly coordinateIndex = new Map<string, ChunkSceneEntry>();
  private fullSectionIndex = new Map<string, FullSectionRender>();
  private displayedMeshBytes = 0;
  private latestCamera: ViewState | null = null;
  private displayedChunkKeyCache: ReadonlySet<string> = new Set();
  private readonly changedColumns = new Set<string>();
  private visibilityRevision = 0;
  private lastVisibilityRevision = -1;
  private lastVisibilityStartKey = '';
  private lastVisibilityAboveSurface = false;
  private visibleSectionKeys = new Set<string>();
  private visibilityEntryMasks = new Map<string, number>();
  private visibilityQueueSections: FullSectionRender[] = [];
  private visibilityQueueEntries: number[] = [];
  private topDownView = false;
  private topClipRange: TopClipRange = { minY: WORLD_MIN_Y, maxY: WORLD_MAX_Y };
  private fullDetailKeys: ReadonlySet<string> = new Set();
  constructor(
    private readonly display: Pick<TerrainDisplay, 'upload' | 'visible' | 'remove'>,
    private readonly hasDetailedSurface?: (cx: number, cz: number) => boolean,
  ) {}
  get view() {
    return { topDownView: this.topDownView, topClipRange: this.topClipRange };
  }
  get meshBytes() {
    return this.displayedMeshBytes;
  }
  setView(camera: ViewState) {
    const topDownView = camera.mode === 'top';
    const topClipRange = camera.clip;
    const projectionChanged = this.latestCamera?.projection.kind !== camera.projection.kind;
    this.latestCamera = camera;
    const changed = this.topDownView !== topDownView;
    if (
      changed ||
      projectionChanged ||
      topClipRange.minY !== this.topClipRange.minY ||
      topClipRange.maxY !== this.topClipRange.maxY
    ) {
      this.topDownView = topDownView;
      this.topClipRange = topClipRange;
      this.applyTopClipVisibility();
      if (changed) this.lastVisibilityRevision = -1;
    }
  }
  updateVisibility(fullDetailKeys: ReadonlySet<string>) {
    const detailChanged = this.fullDetailKeys !== fullDetailKeys;
    this.fullDetailKeys = fullDetailKeys;
    if (this.latestCamera) this.updateFullSectionVisibility(this.latestCamera);
    if (this.topDownView && this.latestCamera?.projection.kind === 'orthographic') this.applyLodTopClip();
    if (detailChanged) {
      for (const section of this.fullSectionIndex.values()) this.updateSpecialVisibility(section);
    }
  }
  replace(chunk: TerrainChunk, mesh: TerrainMesh, version: number, step: LodStep): ChunkDisplayState {
    const entry: ChunkSceneEntry = {
      key: chunk.key,
      cx: chunk.cx,
      cz: chunk.cz,
      surfaceY: chunk.surfaceY,
      meshBytes: 0,
      lod: null,
      lodVisible: false,
      fullSections: [],
      displayed: mesh.mode,
      displayedVersion: version,
      displayedLodStep: mesh.mode === 'full' ? 0 : step,
    };
    // Keep the current representation alive until all its replacement layers
    // are uploaded. A rejected upload must not leave partially visible terrain.
    try {
      if (mesh.mode === 'full') this.uploadFull(entry, mesh.sections);
      else if (mesh.mesh?.positions.length && mesh.mesh.indices.length) {
        entry.meshBytes = meshByteLength(mesh.mesh);
        entry.lod = this.display.upload('lod', mesh.mesh, entry.cx * 16, 0, entry.cz * 16, undefined, step);
        entry.lodVisible = this.lodVisible(entry);
        if (!entry.lodVisible) this.display.visible(entry.lod, false);
      }
    } catch (error) {
      this.release(entry);
      throw error;
    }
    this.remove(chunk.key);
    this.chunks.set(entry.key, entry);
    this.coordinateIndex.set(entry.cx + ',' + entry.cz, entry);
    for (const section of entry.fullSections) this.fullSectionIndex.set(section.key, section);
    if (entry.fullSections.length) this.visibilityRevision++;
    this.displayedMeshBytes += entry.meshBytes;
    this.invalidateDisplayedChunkKeys(entry);
    return {
      displayed: entry.displayed,
      displayedVersion: entry.displayedVersion,
      displayedLodStep: entry.displayedLodStep,
      meshBytes: entry.meshBytes,
    };
  }

  updateSurface(key: string, surfaceY: number) {
    const entry = this.chunks.get(key);
    if (entry) entry.surfaceY = surfaceY;
  }

  private entryAt(cx: number, cz: number) {
    return this.coordinateIndex.get(cx + ',' + cz);
  }

  dispose() {
    for (const key of this.chunks.keys()) this.remove(key);
    this.visibleSectionKeys.clear();
    this.visibilityEntryMasks.clear();
    this.visibilityQueueSections.length = 0;
    this.visibilityQueueEntries.length = 0;
  }
  private sectionKey(cx: number, sy: number, cz: number) {
    return `${cx},${sy},${cz}`;
  }

  displayedChunkKeys(): ReadonlySet<string> {
    // The tile scheduler retains the last set to detect lost coverage.
    // A change in LOD or a replacement in the same frame often leaves the
    // visible columns unchanged. Only copy the old set on the first delta.
    let next: Set<string> | undefined;
    for (const key of this.changedColumns) {
      const entry = this.coordinateIndex.get(key);
      const visible = !!entry && this.hasVisibleMesh(entry.key);
      if (visible === this.displayedChunkKeyCache.has(key)) continue;
      next ??= new Set(this.displayedChunkKeyCache);
      if (visible) next.add(key);
      else next.delete(key);
    }
    if (this.changedColumns.size) this.changedColumns.clear();
    if (next) this.displayedChunkKeyCache = next;
    return this.displayedChunkKeyCache;
  }

  private visibilityAllows(mask: number, from: number, to: number): boolean {
    return Math.floor(mask / 2 ** (from * 6 + to)) % 2 >= 1;
  }

  private invalidateDisplayedChunkKeys(column: { cx: number; cz: number }) {
    this.changedColumns.add(column.cx + ',' + column.cz);
  }

  private setSectionVisible(section: FullSectionRender, visible: boolean) {
    if (section.visible === visible) return;
    section.visible = visible;
    for (const id of section.meshes) this.display.visible(id, visible);
    this.updateSpecialVisibility(section);
    this.invalidateDisplayedChunkKeys(section);
  }

  private setAllFullSectionsVisible(visible: boolean) {
    for (const section of this.fullSectionIndex.values()) this.setSectionVisible(section, visible);
  }

  private fullSectionWithinTopClip(sy: number): boolean {
    if (!this.topDownView) return true;
    const sectionMinY = sy * 16;
    const sectionMaxY = sectionMinY + 16;
    return sectionMaxY > this.topClipRange.minY && sectionMinY < this.topClipRange.maxY;
  }

  private lodVisible(entry: ChunkSceneEntry): boolean {
    if (!this.topDownView) return true;
    if (!surfaceRepresentationAllowed('top', this.topClipRange)) return false;
    return this.latestCamera?.projection.kind !== 'orthographic' || !this.hasDetailedSurface?.(entry.cx, entry.cz);
  }

  private applyFullSectionTopClip() {
    for (const section of this.fullSectionIndex.values()) {
      this.setSectionVisible(section, this.fullSectionWithinTopClip(section.sy));
    }
  }

  private applyLodTopClip() {
    for (const e of this.chunks.values()) {
      if (e.lod === null) continue;
      const visible = this.lodVisible(e);
      if (e.lodVisible === visible) continue;
      e.lodVisible = visible;
      this.display.visible(e.lod, visible);
      this.invalidateDisplayedChunkKeys(e);
    }
  }

  private applyTopClipVisibility() {
    if (this.topDownView) this.applyFullSectionTopClip();
    else this.setAllFullSectionsVisible(true);
    this.applyLodTopClip();
  }

  private updateFullSectionVisibility(camera: ViewState) {
    if (!this.fullSectionIndex.size) return;
    if (this.topDownView) return;
    const startCx = Math.floor(camera.position.x / 16);
    const startSy = Math.floor(camera.position.y / 16);
    const startCz = Math.floor(camera.position.z / 16);
    const startKey = this.sectionKey(startCx, startSy, startCz);
    const startEntry = this.entryAt(startCx, startCz);
    const aboveSurface = !!startEntry && camera.position.y >= startEntry.surfaceY + 2;
    if (
      this.lastVisibilityRevision === this.visibilityRevision &&
      this.lastVisibilityStartKey === startKey &&
      this.lastVisibilityAboveSurface === aboveSurface
    )
      return;
    this.lastVisibilityRevision = this.visibilityRevision;
    this.lastVisibilityStartKey = startKey;
    this.lastVisibilityAboveSurface = aboveSurface;
    const start = this.fullSectionIndex.get(startKey);
    if (!start || start.visibility <= 0) {
      this.setAllFullSectionsVisible(true);
      return;
    }
    if (aboveSurface) {
      this.setAllFullSectionsVisible(true);
      return;
    }
    if (start.visibility === SECTION_VISIBILITY_ALL) {
      this.setAllFullSectionsVisible(true);
      return;
    }

    const visible = this.visibleSectionKeys;
    const queueSections = this.visibilityQueueSections;
    const queueEntries = this.visibilityQueueEntries;
    const entryMasks = this.visibilityEntryMasks;
    visible.clear();
    entryMasks.clear();
    entryMasks.set(start.key, (1 << SECTION_VISIBILITY_DIRS.length) - 1);
    queueSections.length = 1;
    queueEntries.length = 1;
    queueSections[0] = start;
    queueEntries[0] = -1;
    let head = 0;
    visible.add(start.key);

    while (head < queueSections.length) {
      const section = queueSections[head];
      const entry = queueEntries[head++];
      const mask = section.visibility;
      for (let dir = 0; dir < SECTION_VISIBILITY_DIRS.length; dir++) {
        if (entry >= 0 && !this.visibilityAllows(mask, entry, dir)) continue;
        const delta = SECTION_NEIGHBOR[dir];
        const next = this.fullSectionIndex.get(
          this.sectionKey(section.cx + delta[0], section.sy + delta[1], section.cz + delta[2]),
        );
        if (!next) continue;
        visible.add(next.key);
        // Visibility belongs to an entrance, not just to the section. Separate
        // tunnels can be reached from different sides at different BFS depths.
        // A solid neighbor is visible at its boundary but cannot transmit sight.
        if (next.visibility === 0) continue;
        const entrance = SECTION_OPPOSITE[dir];
        const entered = entryMasks.get(next.key) ?? 0;
        if (entered & (1 << entrance)) continue;
        entryMasks.set(
          next.key,
          next.visibility === SECTION_VISIBILITY_ALL
            ? (1 << SECTION_VISIBILITY_DIRS.length) - 1
            : entered | (1 << entrance),
        );
        queueSections.push(next);
        queueEntries.push(entrance);
      }
    }

    for (const section of this.fullSectionIndex.values()) this.setSectionVisible(section, visible.has(section.key));
    // Do not retain removed section objects/GPU geometry through the scratch queue.
    queueSections.length = 0;
    queueEntries.length = 0;
  }

  private updateSpecialVisibility(section: FullSectionRender) {
    if (!section.specialMeshes.length) return;
    const visible = section.visible && this.fullDetailKeys.has(section.chunkKey);
    if (section.specialVisible === visible) return;
    section.specialVisible = visible;
    for (const id of section.specialMeshes) this.display.visible(id, visible);
    this.invalidateDisplayedChunkKeys(section);
  }

  private uploadFull(entry: ChunkSceneEntry, sections: SectionMesh[]) {
    for (const { sy, layers, visibility } of sections) {
      const visible = this.fullSectionWithinTopClip(sy);
      const section: FullSectionRender = {
        key: this.sectionKey(entry.cx, sy, entry.cz),
        chunkKey: entry.key,
        cx: entry.cx,
        sy,
        cz: entry.cz,
        visibility,
        meshes: [],
        specialMeshes: [],
        visible,
        specialVisible: visible && this.fullDetailKeys.has(entry.key),
      };
      // Empty sections still participate in portal traversal.
      entry.fullSections.push(section);
      for (const [layer, mesh] of Object.entries(layers) as [RenderLayer, MeshBuffers][]) {
        if (!mesh.positions.length || !mesh.indices.length) continue;
        entry.meshBytes += meshByteLength(mesh);
        const id = this.display.upload(layer, mesh, entry.cx * 16, sy * 16, entry.cz * 16);
        if (layer === 'specialOpaque' || layer === 'specialCutout' || layer === 'specialTranslucent') {
          section.specialMeshes.push(id);
          if (!section.specialVisible) this.display.visible(id, false);
        } else {
          section.meshes.push(id);
          if (!visible) this.display.visible(id, false);
        }
      }
    }
  }

  private release(entry: ChunkSceneEntry) {
    if (entry.lod !== null) this.display.remove(entry.lod);
    for (const section of entry.fullSections) {
      for (const id of section.meshes) this.display.remove(id);
      for (const id of section.specialMeshes) this.display.remove(id);
    }
  }

  remove(key: string) {
    const entry = this.chunks.get(key);
    if (!entry) return;
    this.chunks.delete(key);
    this.coordinateIndex.delete(entry.cx + ',' + entry.cz);
    for (const section of entry.fullSections) this.fullSectionIndex.delete(section.key);
    if (entry.fullSections.length) this.visibilityRevision++;
    this.release(entry);
    this.displayedMeshBytes -= entry.meshBytes;
    this.invalidateDisplayedChunkKeys(entry);
  }

  hasVisibleMesh(key: string): boolean {
    const entry = this.chunks.get(key);
    if (!entry) return false;
    if (entry.displayed === 'lod') return entry.lod !== null && entry.lodVisible;
    return entry.fullSections.some(
      (s) => (s.visible && s.meshes.length > 0) || (s.specialVisible && s.specialMeshes.length > 0),
    );
  }
}
