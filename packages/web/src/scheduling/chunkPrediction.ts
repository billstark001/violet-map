import type { ViewState } from '../view/state';
import { CHUNK_SIZE_BLOCKS } from '../view/worldGeometry';
import type { ChunkSchedulerEntry } from './contracts';

interface Sample {
  x: number;
  z: number;
  now: number;
}

/** Estimate time to first usable geometry, including batching, decoding and
 * Worker queues. An evicted request can never time its replacement. */
export class ChunkPrediction {
  private started = new WeakMap<ChunkSchedulerEntry, number>();
  private readonly delays: number[] = [];
  private next = 0;
  private previous?: Sample;
  private vx = 0;
  private vz = 0;
  private horizonMs = 480;

  clear() {
    this.previous = undefined;
    this.started = new WeakMap();
    this.delays.length = this.next = 0;
    this.horizonMs = 480;
    this.vx = this.vz = 0;
  }

  dispatched(entry: ChunkSchedulerEntry, now: number) {
    if (entry.displayed === 'none') this.started.set(entry, now);
  }

  displayed(entry: ChunkSchedulerEntry, now: number) {
    const start = this.started.get(entry);
    if (start === undefined) return;
    this.started.delete(entry);
    const delay = now - start;
    if (!(delay > 0 && delay < 5000)) return;
    this.delays[this.next] = delay;
    this.next = (this.next + 1) % 48;
    if (this.next % 8 !== 0) return;
    const ordered = this.delays.slice().sort((a, b) => a - b);
    const p90 = ordered[Math.ceil(ordered.length * 0.9) - 1];
    // Allow one scheduler interval, but don't extrapolate a long cold load.
    this.horizonMs = Math.min(800, Math.max(240, p90 + 80));
  }

  /** Discrete future disk centers, nearest first. Use translation, not gaze:
   * strafing and reversing must lead the same way as forward flight. */
  advance(view: ViewState, now: number) {
    const { x, z } = view.position;
    const last = this.previous;
    this.previous = view.mode === 'perspective' ? { x, z, now } : undefined;
    const centers: { cx: number; cz: number }[] = [];
    const dt = last ? now - last.now : 0;
    if (!last || !this.previous || dt <= 0 || dt > 400) {
      this.vx = this.vz = 0;
      return centers;
    }
    const dx = (x - last.x) / dt;
    const dz = (z - last.z) / dt;
    const speed = Math.hypot(dx, dz);
    // Jumps, pauses and sub-block camera jitter are not evidence of continued flight.
    if (!(speed >= 0.002 && speed <= 0.24) || speed * dt > 3 * CHUNK_SIZE_BLOCKS) {
      this.vx = this.vz = 0;
      return centers;
    }
    const blend = dx * this.vx + dz * this.vz <= 0 ? 1 : 1 - Math.exp(-dt / 110);
    this.vx += (dx - this.vx) * blend;
    this.vz += (dz - this.vz) * blend;
    const duration = Math.min(this.horizonMs, (3 * CHUNK_SIZE_BLOCKS) / Math.hypot(this.vx, this.vz));
    let cx = Math.floor(x / CHUNK_SIZE_BLOCKS);
    let cz = Math.floor(z / CHUNK_SIZE_BLOCKS);
    for (let i = 1; i <= 6; i++) {
      const t = (duration * i) / 6;
      const px = Math.floor((x + this.vx * t) / CHUNK_SIZE_BLOCKS);
      const pz = Math.floor((z + this.vz * t) / CHUNK_SIZE_BLOCKS);
      if (cx === px && cz === pz) continue;
      cx = px;
      cz = pz;
      centers.push({ cx, cz });
    }
    return centers;
  }
}
