import { readLimitedBody } from '@violet-map/core/http';
import { parseArtifactRef, ResourceError, type ArtifactRef } from '@violet-map/core/resources';
import { setTimeout as delay } from 'node:timers/promises';
import { verifyArtifact } from './contentAddressed.js';

function publicCachePolicy(header: string | null) {
  const directives = new Map<string, string | undefined>();
  for (const raw of header?.toLowerCase().split(',') ?? []) {
    const match = /^([\w-]+)(?:\s*=\s*([^\s",]+|"[^"]*"))?$/.exec(raw.trim());
    if (!match || directives.has(match[1])) return false;
    directives.set(match[1], match[2]);
  }
  return (
    directives.has('public') &&
    directives.get('public') === undefined &&
    directives.has('immutable') &&
    directives.get('immutable') === undefined &&
    directives.get('max-age') === '31536000' &&
    (!directives.has('s-maxage') || directives.get('s-maxage') === '31536000') &&
    !directives.has('private') &&
    !directives.has('no-cache') &&
    !directives.has('no-store')
  );
}

const networkErrors = new Set([
  'ECONNRESET',
  'ECONNREFUSED',
  'EPIPE',
  'EAI_AGAIN',
  'ENETUNREACH',
  'EHOSTUNREACH',
  'ETIMEDOUT',
  'UND_ERR_SOCKET',
  'UND_ERR_CONNECT_TIMEOUT',
  'UND_ERR_HEADERS_TIMEOUT',
  'UND_ERR_BODY_TIMEOUT',
]);

function transientNetworkError(error: unknown) {
  if (!(error instanceof Error) || error instanceof ResourceError) return false;
  const cause = error.cause ?? error;
  if (typeof cause === 'object' && 'code' in cause) return networkErrors.has(String(cause.code));
  // Fetch can expose a network failure without an underlying OS error.
  // A known cause such as a rejected redirect or TLS error is not retried.
  return (
    !error.cause &&
    error instanceof TypeError &&
    /^(fetch failed|network request failed|terminated)$/i.test(error.message)
  );
}

function retryDelay(header: string | null, attempt: number) {
  const backoff = 100 * 2 ** attempt;
  if (!header) return backoff;
  const requested = /^\d+$/.test(header) ? Number(header) * 1000 : Date.parse(header) - Date.now();
  return Number.isNaN(requested) ? backoff : Math.max(backoff, requested);
}

/** Verify the anonymous download channel, with optional browser-origin policy. */
export async function verifyPublicArtifact(
  ref: ArtifactRef,
  url: string,
  options: { origin?: string; signal?: AbortSignal; onAttempt?(): void } = {},
): Promise<void> {
  parseArtifactRef(ref);
  // Every attempt, its body and backoff share one deadline and one caller's
  // work reservation. Never switch URLs or repeat a failed integrity check.
  const signal = options.signal ?? AbortSignal.timeout(30000);
  for (let attempt = 0; ; attempt++) {
    signal.throwIfAborted();
    options.onAttempt?.();
    let retryAfter: string | null = null;
    try {
      const response = await fetch(url, {
        headers: options.origin ? { origin: options.origin } : {},
        credentials: 'omit',
        redirect: 'error',
        signal,
      });
      if (response.status === 429 || response.status >= 500) {
        retryAfter = response.headers.get('retry-after');
        await response.body?.cancel().catch(() => {});
      } else {
        const cors = response.headers.get('access-control-allow-origin');
        if (
          response.status !== 200 ||
          response.headers.get('content-type')?.split(';')[0].trim().toLowerCase() !== ref.mediaType ||
          !publicCachePolicy(response.headers.get('cache-control')) ||
          (options.origin !== undefined && cors !== '*' && cors !== options.origin)
        ) {
          await response.body?.cancel().catch(() => {});
          throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'public resource HTTP/CORS contract failed');
        }
        const bytes = await readLimitedBody(response, ref.bytes);
        signal.throwIfAborted();
        if (!bytes) throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'public resource exceeds declared byte size');
        verifyArtifact(ref, bytes);
        return;
      }
    } catch (error) {
      signal.throwIfAborted();
      if (!transientNetworkError(error)) throw error;
    }
    signal.throwIfAborted();
    const wait = retryDelay(retryAfter, attempt);
    // Defer long rate limits to the calling operation rather than ignoring
    // Retry-After or occupying the snapshot barrier indefinitely.
    if (attempt >= 2 || wait > 2000)
      throw new ResourceError('RESOURCE_BACKEND_UNAVAILABLE', 'public resource verification unavailable', true);
    await delay(wait, undefined, { signal }).catch((error) => {
      signal.throwIfAborted();
      throw error;
    });
  }
}
