export const RENDER_SCALES = ['auto', '0.75', '1', '1.25', '1.5'] as const;
export const FRAME_RATES = ['native', '30', '60'] as const;

export interface FrameSettings {
  renderScale: (typeof RENDER_SCALES)[number];
  frameRate: (typeof FRAME_RATES)[number];
  idleThrottle: boolean;
}

export function scenePixelRatio(scale: FrameSettings['renderScale'], dpr: number, mobile: boolean, memory?: number) {
  const automatic = mobile || (memory !== undefined && memory <= 4) ? 1 : 1.5;
  return Math.min(dpr, scale === 'auto' ? automatic : Number(scale));
}

/** Decide on RAF timestamps, carrying fractional deadlines across refreshes
 * (e.g. 30 FPS on a 144 Hz display). Never queue catch-up draws after a stall. */
export class FramePacer {
  private due = 0;
  private activeUntil = 0;
  private period = 0;
  private resumedAt = 0;
  private previous = 0;
  private idle = false;
  private animation = 0;
  private idleTimer?: number;
  private idleTick?: FrameRequestCallback;

  // An uninterrupted series of empty RAF callbacks can cause Chrome to
  // suspend RAF for ~500 ms. Sleep until the next idle draw instead. A
  // gesture or key cancels this timer and requests the next display frame.
  schedule(tick: FrameRequestCallback) {
    if (!this.idle || document.hidden) {
      this.animation = requestAnimationFrame(tick);
      return;
    }
    this.idleTick = tick;
    this.idleTimer = window.setTimeout(
      () => {
        this.idleTimer = undefined;
        this.idleTick = undefined;
        tick(performance.now());
      },
      Math.max(1, Math.ceil(this.due - performance.now())),
    );
  }

  cancel() {
    cancelAnimationFrame(this.animation);
    window.clearTimeout(this.idleTimer);
    this.idleTimer = undefined;
    this.idleTick = undefined;
  }

  wake(now: number) {
    if (this.idle && now >= this.activeUntil) this.resumedAt = now;
    this.activeUntil = now + 1200;
    if (this.idle) this.due = 0;
    if (this.idleTick) {
      window.clearTimeout(this.idleTimer);
      this.idleTimer = undefined;
      this.animation = requestAnimationFrame(this.idleTick);
      this.idleTick = undefined;
    }
  }

  reset(now: number) {
    this.resumedAt = now;
    this.due = this.previous = this.period = 0;
    this.idle = this.wasIdle = false;
    this.wake(now);
  }

  motionSeconds(now: number, previous: number) {
    // A newly pressed direction should not include time asleep or hidden.
    return Math.min((now - Math.max(previous, this.resumedAt)) / 1000, 0.1);
  }

  shouldDraw(now: number, settings: FrameSettings, busy: boolean) {
    if (busy) this.wake(now);
    const idle = settings.idleThrottle && now >= this.activeUntil;
    const fps = idle ? 15 : settings.frameRate === 'native' ? 0 : Number(settings.frameRate);
    const period = fps ? 1000 / fps : 0;
    if (this.period !== period) {
      this.period = period;
      this.due = 0;
    }
    this.idle = idle;
    if (now + 0.5 < this.due) return false;
    this.due = (this.due && now - this.due < period ? this.due : now) + period;
    return true;
  }

  // Count rendered intervals, never skipped RAF callbacks. Keep idle samples
  // separate so opening diagnostics after a pause does not hide movement stalls.
  private readonly active = new FrameSamples();
  private readonly resting = new FrameSamples();
  private wasIdle = false;

  record(start: number, submitted: number) {
    if (this.previous && this.wasIdle === this.idle)
      (this.idle ? this.resting : this.active).add(start - this.previous, submitted - start);
    this.previous = start;
    this.wasIdle = this.idle;
  }

  snapshot() {
    return { idle: this.idle, active: this.active.snapshot(), resting: this.resting.snapshot() };
  }
}

class FrameSamples {
  private readonly intervals = new Float32Array(180);
  private readonly work = new Float32Array(180);
  private count = 0;

  add(interval: number, work: number) {
    const i = this.count++ % this.intervals.length;
    this.intervals[i] = interval;
    this.work[i] = work;
  }

  snapshot() {
    const sorted = this.intervals.slice(0, this.count).sort();
    const n = sorted.length;
    const percentile = (p: number) => sorted[Math.ceil(n * p) - 1] ?? 0;
    const total = sorted.reduce((sum, v) => sum + v, 0);
    return {
      samples: n,
      fps: total ? (1000 * n) / total : 0,
      p50Ms: percentile(0.5),
      p95Ms: percentile(0.95),
      p99Ms: percentile(0.99),
      over50Ms: sorted.filter((v) => v > 50).length,
      cpuSubmitMsAvg: n ? this.work.reduce((sum, v) => sum + v, 0) / n : 0,
    };
  }
}
