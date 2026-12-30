import type { ChunkDisplayState } from '../view/terrain';
import { meshByteLength } from '../view/meshBuffers';
import { ChunkRuntime } from '../runtime/chunkRuntime';
import { TopMapRuntime } from '../runtime/topMapRuntime';
import { ChunkViewPlanner } from '../scheduling/chunkView';
import { ChunkScheduler } from '../scheduling/chunkScheduler';
import { TopMapScheduler } from '../scheduling/topMapScheduler';
import { ChunkScene } from '../render/chunkScene';
import { TopMapScene } from '../render/topMapScene';
import { TerrainBuffers, Display } from '../render/display';
import { FramePacer } from '../render/framePacing';

interface Span {
  name: string;
  start: number;
  ms: number;
  bytes?: number;
  x?: number;
  z?: number;
  step?: number;
  previous?: number;
  dirty?: boolean;
}

interface Trace {
  dropped: number;
  spans: Span[];
}

declare global {
  interface Window {
    __violetMapProfile?: {
      start(): void;
      snapshot(): Trace;
      stop(): Trace;
    };
  }
}

// Only included in a profile build. Instrument the synchronous boundary of
// each operation, including work between animation frames. Never retain a
// chunk, a mesh, the camera or the arguments after a method returns.
export function installTerrainProfiler() {
  const capacity = 65536;
  const spans: Span[] = [];
  const restore: (() => void)[] = [];
  let count = 0;
  let observer: PerformanceObserver | undefined;
  function record(span: Span) {
    spans[count++ % capacity] = span;
  }
  function snapshot(): Trace {
    const dropped = Math.max(0, count - capacity);
    const first = dropped % capacity;
    return { dropped, spans: spans.slice(first).concat(spans.slice(0, first)) };
  }
  function watch<K extends string, T extends Record<K, (...args: never[]) => unknown>>(
    target: T,
    key: K,
    name: string,
    info?: (args: Parameters<T[K]>, result: ReturnType<T[K]>) => Partial<Span>,
  ) {
    const original = target[key];
    const wrapped = function (this: T, ...args: Parameters<T[K]>) {
      const start = performance.now();
      const result = Reflect.apply(original, this, args) as ReturnType<T[K]>;
      const ms = performance.now() - start;
      record({ name, start, ms, ...info?.(args, result) });
      return result;
    } as T[K];
    target[key] = wrapped;
    restore.push(() => {
      if (target[key] === wrapped) target[key] = original;
    });
  }
  function stop() {
    observer?.disconnect();
    observer = undefined;
    for (const undo of restore.splice(0)) undo();
    return snapshot();
  }
  function start() {
    if (restore.length) throw new Error('Stop the current profile before starting another');
    spans.length = count = 0;
    try {
      watch(FramePacer.prototype, 'record', 'frame', ([start, end]) => ({ start, ms: end - start }));
      watch(ChunkRuntime.prototype, 'update', 'chunks');
      watch(ChunkScheduler.prototype, 'tick', 'schedule');
      watch(ChunkViewPlanner.prototype, 'plan', 'plan');
      watch(ChunkScheduler.prototype, 'nextWork', 'dispatch');
      watch(ChunkScene.prototype, 'updateVisibility', 'visibility');
      watch(ChunkScene.prototype, 'displayedChunkKeys', 'coverage');
      watch(ChunkScene.prototype, 'replace', 'install', ([chunk, , , step], result) => {
        // applyMesh updates the caller's state only after replace returns.
        const prior = chunk as typeof chunk & Partial<ChunkDisplayState> & { dirty?: boolean };
        return {
          x: chunk.cx,
          z: chunk.cz,
          step,
          bytes: result.meshBytes,
          previous: prior.displayed === 'full' ? 1 : (prior.displayedLodStep ?? 0),
          dirty: prior.dirty,
        };
      });
      watch(TopMapRuntime.prototype, 'update', 'tiles');
      watch(TopMapScheduler.prototype, 'plan', 'tilePlan');
      watch(TopMapScene.prototype, 'update', 'patches', ([, step]) => ({ step }));
      watch(TerrainBuffers.prototype, 'upload', 'upload', ([layer, mesh]) => ({
        name: layer === 'top' ? 'tileUpload' : 'chunkUpload',
        bytes: meshByteLength(mesh),
      }));
      watch(Display.prototype, 'draw', 'draw');
      if (typeof PerformanceObserver !== 'undefined' && PerformanceObserver.supportedEntryTypes.includes('longtask')) {
        observer = new PerformanceObserver((list) => {
          for (const entry of list.getEntries())
            record({ name: 'longtask', start: entry.startTime, ms: entry.duration });
        });
        observer.observe({ type: 'longtask' });
      }
    } catch (error) {
      stop();
      throw error;
    }
  }
  window.__violetMapProfile?.stop();
  window.__violetMapProfile = { start, snapshot, stop };
  import.meta.hot?.dispose(stop);
}
