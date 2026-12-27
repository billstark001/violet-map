import { publicResourceUrl } from '@violet-map/core/http';
import { parseResourceRef, ResourceError, type ResourceRef } from '@violet-map/core/resources';

export interface ChunkSourceCoverage {
  regions: ReadonlyMap<string, Uint8Array>;
  chunks: ReadonlySet<string>;
  index?: {
    pages: ReadonlyMap<string, ResourceRef>;
    objectBaseUrl: string;
    objectSuffix: '' | '.bin';
  };
}

export function hasChunkSource(coverage: ChunkSourceCoverage, cx: number, cz: number): boolean {
  if (coverage.chunks.has(`${cx},${cz}`)) return true;
  const mask = coverage.regions.get(`${Math.floor(cx / 32)},${Math.floor(cz / 32)}`);
  const slot = (cx & 31) + (cz & 31) * 32;
  return !!mask && (mask[slot >> 3] & (1 << (slot & 7))) !== 0;
}

function invalid(): never {
  throw new ResourceError('UNSUPPORTED_RESOURCE_FORMAT', 'invalid chunk source coverage');
}

function record(value: unknown): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return invalid();
  return value as Record<string, unknown>;
}

function coordinate(value: unknown): value is number {
  return typeof value === 'number' && Number.isSafeInteger(value);
}

/** Region masks are required protocol data, never a hint to infer source holes.
 * Reject the whole projection instead of treating a malformed region as absent.
 */
export function decodeChunkCoverage(value: unknown, publicView = false): ChunkSourceCoverage {
  const payload = record(value);
  if (!Array.isArray(payload.regions) || !Array.isArray(payload.chunks)) return invalid();
  const regions = new Map<string, Uint8Array>();
  const chunks = new Set<string>();
  const expected = 'indexes' in payload ? new Set<string>() : undefined;
  for (const item of payload.regions) {
    const region = record(item);
    if (!coordinate(region.x) || !coordinate(region.z)) return invalid();
    const key = `${region.x},${region.z}`;
    expected?.add(key);
    if (regions.has(key) || typeof region.mask !== 'string' || !/^[A-Za-z0-9+/]{171}=$/.test(region.mask))
      return invalid();
    let bytes: string;
    try {
      bytes = atob(region.mask);
    } catch {
      return invalid();
    }
    if (bytes.length !== 128) return invalid();
    regions.set(
      key,
      Uint8Array.from(bytes, (byte) => byte.charCodeAt(0)),
    );
  }
  for (const item of payload.chunks) {
    const chunk = record(item);
    if (!coordinate(chunk.cx) || !coordinate(chunk.cz)) return invalid();
    const key = `${chunk.cx},${chunk.cz}`;
    if (chunks.has(key)) return invalid();
    chunks.add(key);
    expected?.add(`${Math.floor(chunk.cx / 32)},${Math.floor(chunk.cz / 32)}`);
  }
  if (!expected && !('objectBaseUrl' in payload) && !('objectSuffix' in payload)) return { regions, chunks };
  if (!publicView || !expected || !Array.isArray(payload.indexes) || payload.indexes.length !== expected.size)
    return invalid();
  const objectSuffix = payload.objectSuffix;
  if (objectSuffix !== '' && objectSuffix !== '.bin') return invalid();
  const pages = new Map<string, ResourceRef>();
  try {
    const objectBaseUrl = publicResourceUrl(payload.objectBaseUrl);
    if (!objectBaseUrl.endsWith('/objects/') || new URL(objectBaseUrl).search) return invalid();
    for (const item of payload.indexes) {
      const page = record(item);
      if (!coordinate(page.x) || !coordinate(page.z)) return invalid();
      const key = `${page.x},${page.z}`;
      const ref = parseResourceRef(page.resource);
      const url = publicResourceUrl(ref.url);
      const name = url.slice(objectBaseUrl.length);
      if (
        !expected.delete(key) ||
        ref.kind !== 'region-index' ||
        ref.artifact.format !== 'region-msgpack-v1' ||
        ref.artifact.mediaType !== 'application/msgpack' ||
        ref.artifact.bytes < 1 ||
        ref.artifact.bytes > 256 * 1024 ||
        !url.startsWith(objectBaseUrl) ||
        !name.endsWith(objectSuffix) ||
        !/^([0-9a-f]{2})\/\1[0-9a-f]{62}$/.test(name.slice(0, name.length - objectSuffix.length))
      )
        return invalid();
      pages.set(key, ref);
    }
    return { regions, chunks, index: { pages, objectBaseUrl, objectSuffix } };
  } catch {
    return invalid();
  }
}
