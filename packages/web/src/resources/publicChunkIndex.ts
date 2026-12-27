import { decode } from '@msgpack/msgpack';
import { forEachConcurrent } from '@violet-map/core/async';
import { LruCache } from '@violet-map/core/cache';
import { readLimitedBody } from '@violet-map/core/http';
import { parseChunkRange, ResourceError, type ResourceViewHead } from '@violet-map/core/resources';
import type { ResolvedChunk } from '../api';
import { apiFetch } from '../runtime';
import { decodeChunkCoverage, hasChunkSource, type ChunkSourceCoverage } from './chunkCoverage';
import { resourceClient } from './client';
import { resourceDownloader } from './download';
import { joinRequest, type SharedRequest } from './sharedRequest';

interface Projection {
  world: string;
  dimension: string;
  coverage: ChunkSourceCoverage;
  decoded: LruCache<string, Page>;
}

interface Pending extends SharedRequest<Projection> {
  head: ResourceViewHead;
  world: string;
  dimension: string;
}

// The runtime and its first hash batch share coverage. Binding the result to
// the head object also releases it when the last viewer leaves that world.
const projections = new WeakMap<ResourceViewHead, Projection>();
const pending = new Set<Pending>();

export async function publicProjection(
  head: ResourceViewHead,
  world: string,
  dimension: string,
  signal?: AbortSignal,
): Promise<Projection> {
  signal?.throwIfAborted();
  resourceClient.assertCurrent(head, world);
  const hit = projections.get(head);
  if (hit?.world === world && hit.dimension === dimension) return hit;
  for (const job of pending)
    if (job.head === head && job.world === world && job.dimension === dimension && !job.controller.signal.aborted)
      return joinRequest(job, signal);
  if (pending.size >= 8) throw new ResourceError('RESOURCE_BUSY', 'too many pending chunk coverage requests', true);
  const controller = new AbortController();
  const job: Pending = {
    head,
    world,
    dimension,
    controller,
    users: 0,
    promise: (async () => {
      const lifetime = AbortSignal.any([controller.signal, AbortSignal.timeout(30_000)]);
      const response = await apiFetch(
        `api/worlds/${encodeURIComponent(world)}/${encodeURIComponent(dimension)}/chunk-coverage?viewId=${encodeURIComponent(head.viewId)}`,
        { signal: lifetime },
      );
      if (!response.ok) {
        await response.body?.cancel();
        throw new ResourceError(
          response.status === 409 ? 'RESOURCE_VIEW_EXPIRED' : 'RESOURCE_BACKEND_UNAVAILABLE',
          'public chunk coverage HTTP ' + response.status,
          response.status >= 500 || response.status === 429 || response.status === 409,
        );
      }
      const body = await readLimitedBody(response, 16 * 1024 ** 2);
      lifetime.throwIfAborted();
      resourceClient.assertCurrent(head, world);
      let raw: unknown;
      try {
        raw = body && JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(body));
      } catch {
        throw new ResourceError('UNSUPPORTED_RESOURCE_FORMAT', 'invalid public chunk coverage document');
      }
      const result: Projection = {
        world,
        dimension,
        coverage: decodeChunkCoverage(raw, true),
        decoded: new LruCache({ maxEntries: 8 }),
      };
      projections.set(head, result);
      return result;
    })().finally(() => pending.delete(job)),
  };
  pending.add(job);
  return joinRequest(job, signal);
}

// Keep digests binary in the bounded page cache. Expand only requested slots.
type Row = [
  number,
  number,
  Uint8Array,
  Uint8Array,
  Uint8Array,
  Uint8Array,
  ...([] | [Uint8Array] | [Uint8Array | null, number, number]),
];

type Page = ReadonlyMap<number, Row>;

const hexBytes = Array.from({ length: 256 }, (_, i) => i.toString(16).padStart(2, '0'));

const hex = (bytes: Uint8Array) => Array.from(bytes, (byte) => hexBytes[byte]).join('');

function invalid(): never {
  throw new ResourceError('UNSUPPORTED_RESOURCE_FORMAT', 'invalid public region chunk index');
}

function decodePage(bytes: Uint8Array, projection: Projection, rx: number, rz: number): Page {
  let page;
  try {
    page = decode(bytes, {
      maxArrayLength: 1024,
      maxMapLength: 6,
      maxBinLength: 32,
      maxStrLength: 4096,
      maxExtLength: 0,
    }) as { schemaVersion: number; world: string; dimension: string; rx: number; rz: number; chunks: Row[] };
  } catch {
    return invalid();
  }
  if (
    page?.schemaVersion !== 1 ||
    page.world !== projection.world ||
    page.dimension !== projection.dimension ||
    page.rx !== rx ||
    page.rz !== rz ||
    !Array.isArray(page.chunks)
  )
    return invalid();
  const rows = new Map<number, Row>();
  for (const row of page.chunks) {
    if (
      !Array.isArray(row) ||
      (row.length !== 6 && row.length !== 7 && row.length !== 9) ||
      !Number.isInteger(row[0]) ||
      row[0] < 0 ||
      row[0] >= 1024 ||
      rows.has(row[0]) ||
      !Number.isSafeInteger(row[1]) ||
      row[1] < 1 ||
      row[1] > 64 * 1024 ** 2 ||
      row
        .slice(2, row.length === 9 && row[6] === null ? 6 : 7)
        .some((value) => !(value instanceof Uint8Array) || value.length !== 32)
    )
      return invalid();
    if (row.length === 9) {
      try {
        parseChunkRange(row[7], row[8]);
      } catch {
        return invalid();
      }
    }
    rows.set(row[0], row);
  }
  for (let slot = 0; slot < 1024; slot++)
    if (rows.has(slot) !== hasChunkSource(projection.coverage, rx * 32 + (slot & 31), rz * 32 + (slot >> 5)))
      return invalid();
  return rows;
}

/** Only an older publication with no index directory uses POST resolution.
 * Failed or malformed pages must never turn into source holes. */
export async function resolvePublicChunks(
  head: ResourceViewHead,
  world: string,
  dimension: string,
  chunks: { cx: number; cz: number }[],
  signal?: AbortSignal,
): Promise<ResolvedChunk[] | undefined> {
  const projection = await publicProjection(head, world, dimension, signal);
  const index = projection.coverage.index;
  if (!index) return;
  const validUntil = resourceClient.publicViewDeadline(head, world);
  const groups = new Map<string, number[]>();
  chunks.forEach(({ cx, cz }, i) => {
    if (!Number.isSafeInteger(cx) || !Number.isSafeInteger(cz)) return invalid();
    const key = `${Math.floor(cx / 32)},${Math.floor(cz / 32)}`;
    const group = groups.get(key);
    if (group) group.push(i);
    else groups.set(key, [i]);
  });
  const results: ResolvedChunk[] = new Array(chunks.length);
  await forEachConcurrent([...groups], 2, async ([key, positions]) => {
    signal?.throwIfAborted();
    resourceClient.assertCurrent(head, world);
    const ref = index.pages.get(key);
    let rows = projection.decoded.get(key);
    if (ref && !rows) {
      const bytes = await resourceDownloader.download(ref, signal);
      signal?.throwIfAborted();
      resourceClient.assertCurrent(head, world);
      const { cx, cz } = chunks[positions[0]];
      // Another owner of the same download may have decoded it already.
      rows = projection.decoded.get(key) ?? decodePage(bytes, projection, Math.floor(cx / 32), Math.floor(cz / 32));
      projection.decoded.set(key, rows);
    }
    for (const i of positions) {
      const { cx, cz } = chunks[i];
      const selected = { kind: 'chunk' as const, world, dimension, cx, cz, head, validUntil };
      const row = rows?.get((cx & 31) + (cz & 31) * 32);
      if (!row) {
        results[i] = { ...selected, missing: true };
        continue;
      }
      const [, bytes, objectKey, digest, content, terrain, entity] = row;
      const id = hex(objectKey);
      results[i] = {
        ...selected,
        resource: {
          schemaVersion: 1,
          kind: 'chunk',
          artifact: { bytes, digest: hex(digest), mediaType: 'application/msgpack', format: 'chunk-msgpack-v1' },
          url: new URL(id.slice(0, 2) + '/' + id + index.objectSuffix, index.objectBaseUrl).href,
          ...(row.length === 9 ? { range: { offset: row[7], bytes: row[8] } } : {}),
        },
        contentDigest: hex(content),
        terrainDigest: hex(terrain),
        ...(entity ? { entityDigest: hex(entity) } : {}),
      };
    }
  });
  signal?.throwIfAborted();
  resourceClient.assertCurrent(head, world);
  return results;
}
