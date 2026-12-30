import type { ChunkState } from '../scheduling/contracts';

interface IoEntry {
  key: string;
  state: ChunkState;
  ioRequest?: ChunkIoBatch;
}

/** The batch itself identifies a request generation. A reused key still has to own the same entry. */
export class ChunkIoBatch {
  private readonly leases = new Map<string, IoEntry>();
  private readonly controller = new AbortController();
  readonly signal: AbortSignal;
  constructor(
    entries: readonly IoEntry[],
    private readonly state: 'resolving' | 'fetching',
    lifetime?: AbortSignal,
  ) {
    this.signal = lifetime ? AbortSignal.any([lifetime, this.controller.signal]) : this.controller.signal;
    for (const entry of entries) {
      entry.ioRequest = this;
      entry.state = state;
      this.leases.set(entry.key, entry);
    }
  }
  current<E extends IoEntry>(key: string, entries: ReadonlyMap<string, E>): E | undefined {
    const entry = entries.get(key);
    return entry && this.leases.get(key) === entry && entry.ioRequest === this && entry.state === this.state
      ? entry
      : undefined;
  }
  abortIfUnused(entries: ReadonlyMap<string, IoEntry>) {
    for (const key of this.leases.keys()) if (this.current(key, entries)) return;
    this.controller.abort();
  }
  release() {
    for (const entry of this.leases.values()) if (entry.ioRequest === this) entry.ioRequest = undefined;
    this.leases.clear();
  }
}
