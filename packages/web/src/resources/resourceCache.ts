import type { DBSchema } from 'idb';
import { cacheDatabase, deadline, transaction } from './cacheDatabase';

const READ_MS = 150;
const TOUCH_MS = 5 * 60_000;
const MAX_PENDING_BYTES = 64 * 1024 ** 2;
const MAX_PENDING_WRITES = 32;
const STORES = ['bodies', 'usage', 'totals'] as const;

interface Usage {
  bytes: number;
  accessedAt: number;
}

interface CacheDb extends DBSchema {
  bodies: { key: string; value: Uint8Array<ArrayBuffer> };
  usage: { key: string; value: Usage; indexes: { accessedAt: number } };
  totals: { key: string; value: { entries: number; bytes: number } };
}

/** Optional cross-session storage. Keys identify content, never URLs, views or
 * delivery leases. Callers verify each hit against their current authority. */
export class ResourceCache {
  private readonly database;
  private readonly writes = new Set<{ abort(): void }>();
  private pendingBytes = 0;
  private pendingWrites = 0;
  private retryAt = 0;
  private active = true;
  private epoch = 0;

  constructor(
    name: string,
    private readonly maxBytes = 256 * 1024 ** 2,
    private readonly maxEntries = 16_384,
  ) {
    this.database = cacheDatabase<CacheDb>(name, 1, (db) => {
      for (const store of [...db.objectStoreNames]) db.deleteObjectStore(store);
      db.createObjectStore('bodies');
      db.createObjectStore('usage').createIndex('accessedAt', 'accessedAt');
      db.createObjectStore('totals');
    });
  }

  get generation() {
    return this.epoch;
  }
  get enabled() {
    return this.active;
  }
  setEnabled(enabled: boolean) {
    if (enabled === this.active) return;
    this.active = enabled;
    this.invalidate();
  }
  private invalidate() {
    this.epoch++;
    this.retryAt = 0;
    for (const tx of this.writes) {
      try {
        tx.abort();
      } catch {
        /* already committed */
      }
    }
  }
  private current(generation: number) {
    return this.active && generation === this.epoch;
  }

  async get(key: string, generation: number): Promise<Uint8Array<ArrayBuffer> | undefined> {
    if (!this.current(generation)) return;
    try {
      const db = await deadline(this.database.open(), READ_MS);
      if (!this.current(generation)) return;
      const tx = db.transaction(['usage', 'bodies']);
      const [usage, body] = await transaction(
        tx,
        () => Promise.all([tx.objectStore('usage').get(key), tx.objectStore('bodies').get(key)]),
        READ_MS,
      );
      if (!this.current(generation)) return;
      if (!usage && !body) return;
      if (
        !usage ||
        !(body instanceof Uint8Array) ||
        body.byteLength !== usage.bytes ||
        body.byteLength !== body.buffer.byteLength ||
        body.byteLength > MAX_PENDING_BYTES
      ) {
        void this.remove(key, generation);
        return;
      }
      if (Date.now() - usage.accessedAt >= TOUCH_MS) void this.touch(key, generation);
      return body;
    } catch {
      return;
    }
  }

  private async touch(key: string, generation: number) {
    if (this.pendingWrites >= MAX_PENDING_WRITES) return;
    this.pendingWrites++;
    try {
      const db = await deadline(this.database.open(), READ_MS);
      if (!this.current(generation)) return;
      const tx = db.transaction('usage', 'readwrite');
      this.writes.add(tx);
      await transaction(tx, async () => {
        // Never recreate metadata after another tab has evicted this entry.
        const usage = await tx.store.get(key);
        if (usage) await tx.store.put({ ...usage, accessedAt: Date.now() }, key);
      }).finally(() => this.writes.delete(tx));
    } catch {
      /* A missed recency update is harmless. */
    } finally {
      this.pendingWrites--;
    }
  }

  put(key: string, bytes: Uint8Array<ArrayBuffer>, generation: number) {
    return this.update(key, generation, bytes);
  }
  remove(key: string, generation: number) {
    return this.update(key, generation);
  }

  private async update(key: string, generation: number, data?: Uint8Array<ArrayBuffer>) {
    const size = data?.byteLength ?? 0;
    if (
      !this.current(generation) ||
      this.pendingWrites >= MAX_PENDING_WRITES ||
      (data && (Date.now() < this.retryAt || size > this.maxBytes || size + this.pendingBytes > MAX_PENDING_BYTES))
    )
      return;
    this.pendingBytes += size;
    this.pendingWrites++;
    try {
      // A view can otherwise keep or persist an unrelated, much larger buffer.
      const body = data && data.buffer.byteLength !== size ? data.slice() : data;
      const db = await deadline(this.database.open(), READ_MS);
      if (!this.current(generation)) return;
      const tx = db.transaction(STORES, 'readwrite');
      this.writes.add(tx);
      await transaction(tx, async () => {
        const usage = tx.objectStore('usage');
        const bodies = tx.objectStore('bodies');
        const totals = tx.objectStore('totals');
        const [prior, total] = await Promise.all([usage.get(key), totals.get('all')]);
        let count = (total?.entries ?? 0) - (prior ? 1 : 0);
        let bytes = (total?.bytes ?? 0) - (prior?.bytes ?? 0);
        if (!Number.isSafeInteger(count) || count < 0 || !Number.isSafeInteger(bytes) || bytes < 0)
          throw new Error('inconsistent resource cache totals');
        if (prior) await usage.delete(key);
        if (body) {
          // Serialized with the write across tabs. Only evicted metadata is
          // traversed, never the contents of unrelated cached resources.
          if (count >= this.maxEntries || bytes + size > this.maxBytes) {
            let cursor = await usage.index('accessedAt').openCursor();
            while (count >= this.maxEntries || bytes + size > this.maxBytes) {
              if (!cursor) throw new Error('inconsistent resource cache usage');
              count--;
              bytes -= cursor.value.bytes;
              await bodies.delete(cursor.primaryKey);
              await cursor.delete();
              cursor = await cursor.continue();
            }
          }
          await bodies.put(body, key);
          await usage.put({ bytes: size, accessedAt: Date.now() }, key);
          count++;
          bytes += size;
        } else await bodies.delete(key);
        await totals.put({ entries: count, bytes }, 'all');
      }).finally(() => this.writes.delete(tx));
    } catch (error) {
      if (this.current(generation) && error instanceof DOMException && error.name === 'QuotaExceededError')
        this.retryAt = Date.now() + 60_000;
    } finally {
      this.pendingWrites--;
      this.pendingBytes -= size;
    }
  }

  async stats() {
    const db = await deadline(this.database.open(), READ_MS);
    const tx = db.transaction('totals');
    return (await transaction(tx, () => tx.store.get('all'), READ_MS)) ?? { entries: 0, bytes: 0 };
  }

  async clear() {
    this.invalidate();
    const db = await deadline(this.database.open(), READ_MS);
    const tx = db.transaction(STORES, 'readwrite');
    await transaction(tx, () => Promise.all(STORES.map((name) => tx.objectStore(name).clear())));
  }
}

export const resourceCache = new ResourceCache('violet-map-resource-cache');
