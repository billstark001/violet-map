import { LruCache } from '@violet-map/core/cache';
import { readLimitedBody } from '@violet-map/core/http';
import { parseResourceRef, ResourceError, type ResourceRef } from '@violet-map/core/resources';
import { resolveApiResourceUrl } from '../runtime';
import { mobileViewer } from '../runtime/capabilities';
import { joinRequest, type SharedRequest } from './sharedRequest';
import { resourceCache, type ResourceCache } from './resourceCache';

async function matchesDigest(bytes: Uint8Array<ArrayBuffer>, digest: string) {
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  return Array.from(hash, (byte) => byte.toString(16).padStart(2, '0')).join('') === digest;
}

interface DownloadJob extends SharedRequest<Uint8Array<ArrayBuffer>> {
  readonly key: string;
  readonly bytes: number;
}

/** Local contention that can clear when an in-flight download finishes. */
export class DownloadBudgetBusyError extends ResourceError {
  constructor() {
    super('RESOURCE_BUSY', 'resource download budget exhausted', true);
  }
}

/** Shared anonymous, integrity-checked transport. Every failure stays on the selected URL. */
export class ResourceDownloader {
  private readonly cache: LruCache<string, Uint8Array<ArrayBuffer>>;
  private readonly pending = new Set<DownloadJob>();
  constructor(
    memoryBytes = 32 * 1024 ** 2,
    private readonly inFlightBytes = 64 * 1024 ** 2,
    private readonly maxRequests = 8,
    private readonly persistent: ResourceCache | undefined = memoryBytes ? resourceCache : undefined,
  ) {
    if (
      !Number.isSafeInteger(memoryBytes) ||
      memoryBytes < 0 ||
      !Number.isSafeInteger(inFlightBytes) ||
      inFlightBytes < 1 ||
      !Number.isSafeInteger(maxRequests) ||
      maxRequests < 1
    )
      throw new RangeError('invalid resource download budget');
    this.cache = new LruCache({
      maxEntries: 4096,
      maxWeight: memoryBytes,
      weightOf: (bytes) => Math.max(1, bytes.byteLength),
    });
  }
  async download(reference: ResourceRef, signal?: AbortSignal): Promise<Uint8Array<ArrayBuffer>> {
    const ref = parseResourceRef(reference);
    signal?.throwIfAborted();
    const key = `${ref.artifact.digest}:${ref.artifact.bytes}:${ref.artifact.mediaType}:${ref.artifact.format}`;
    const hit = this.cache.get(key);
    if (hit) return hit;
    let pending: DownloadJob | undefined;
    let activeBytes = 0;
    for (const job of this.pending) {
      activeBytes += job.bytes;
      if (job.key === key && !job.controller.signal.aborted) pending = job;
    }
    if (!pending) {
      const reservation = ref.artifact.bytes + (ref.range?.bytes ?? 0);
      if (reservation > this.inFlightBytes)
        throw new ResourceError('RESOURCE_BUSY', 'resource download budget exhausted', true);
      if (activeBytes > this.inFlightBytes - reservation || this.pending.size >= this.maxRequests)
        throw new DownloadBudgetBusyError();
      const controller = new AbortController();
      const url = ref.url.startsWith('/') ? resolveApiResourceUrl(ref.url) : ref.url;
      const store = this.persistent;
      const generation = store?.generation ?? 0;
      const job: DownloadJob = {
        key,
        bytes: reservation,
        controller,
        users: 0,
        promise: (async () => {
          const downloadSignal = AbortSignal.any([controller.signal, AbortSignal.timeout(30000)]);
          // The shared job owns disk reads and verification too. A corrupt hit
          // is a miss, and only the current reference can supply a replacement.
          if (store?.enabled) {
            const saved = await store.get(key, generation);
            downloadSignal.throwIfAborted();
            if (saved) {
              const valid =
                saved.byteLength === ref.artifact.bytes && (await matchesDigest(saved, ref.artifact.digest));
              downloadSignal.throwIfAborted();
              if (valid && generation === store.generation) {
                this.cache.set(key, saved);
                return saved;
              }
              if (!valid) void store.remove(key, generation);
            }
          }
          const { range } = ref;
          const response = await fetch(url, {
            signal: downloadSignal,
            credentials: 'omit',
            redirect: 'error',
            ...(range ? { headers: { Range: `bytes=${range.offset}-${range.offset + range.bytes - 1}` } } : {}),
          });
          if (!response.ok) {
            const status = response.status;
            await response.body?.cancel();
            throw new ResourceError(
              status === 409 ? 'RESOURCE_VIEW_EXPIRED' : 'RESOURCE_BACKEND_UNAVAILABLE',
              `${ref.kind}: HTTP ${status}`,
              status >= 500 || status === 409 || status === 429,
            );
          }
          if (
            response.headers.get('content-type')?.split(';')[0] !==
            (range ? 'application/octet-stream' : ref.artifact.mediaType)
          ) {
            await response.body?.cancel();
            throw new ResourceError('RESOURCE_INTEGRITY_FAILED', `${ref.kind}: incorrect content type`);
          }
          let payload = response;
          if (range) {
            // Do not consume a whole region when a proxy ignores Range. Bound
            // both compressed input and decompression before verifying the original digest.
            const interval = response.headers.get('content-range');
            if (
              response.status !== 206 ||
              (interval && !interval.startsWith(`bytes ${range.offset}-${range.offset + range.bytes - 1}/`))
            ) {
              await response.body?.cancel();
              throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'invalid chunk pack response');
            }
            const compressed = await readLimitedBody(response, range.bytes);
            if (!compressed || compressed.length !== range.bytes)
              throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'invalid compressed chunk length');
            payload = new Response(new Blob([compressed]).stream().pipeThrough(new DecompressionStream('gzip')));
          }
          const bytes = await readLimitedBody(payload, ref.artifact.bytes);
          if (!bytes || bytes.byteLength !== ref.artifact.bytes)
            throw new ResourceError('RESOURCE_INTEGRITY_FAILED', `${ref.kind}: incorrect resource size`);
          if (!(await matchesDigest(bytes, ref.artifact.digest)))
            throw new ResourceError('RESOURCE_INTEGRITY_FAILED', `${ref.kind}: incorrect resource digest`);
          downloadSignal.throwIfAborted();
          this.cache.set(key, bytes);
          void store?.put(key, bytes, generation);
          return bytes;
        })().finally(() => {
          this.pending.delete(job);
        }),
      };
      pending = job;
      this.pending.add(job);
    }
    return joinRequest(pending, signal);
  }
  clear() {
    this.cache.clear();
    for (const job of this.pending) job.controller.abort();
  }
}

export const resourceDownloader = new ResourceDownloader(mobileViewer ? 16 * 1024 ** 2 : undefined);
