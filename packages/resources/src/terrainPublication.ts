import { mapWithConcurrency } from '@violet-map/core/async';
import type { ChunkCoverage } from '@violet-map/core/contracts';
import { getRegionChunkRecord } from '@violet-map/core/region';
import {
  canonicalJson,
  MAX_CHUNK_PACK_BYTES,
  ResourceError,
  type ArtifactRef,
  type PublicationEntry,
  type PublicationManifest,
} from '@violet-map/core/resources';
import type { ObjectReader } from '@violet-map/core/storage';
import { artifactRef, sha256 } from '@violet-map/storage';
import { gzipSync, inflateSync } from 'node:zlib';
import type { ByteBudget } from './budget.js';
import { prepareChunkArtifact } from './chunkArtifact.js';
import { chunkIdentity } from './chunkIdentity.js';
import { projectionKey } from './engineSupport.js';
import { actionKey } from './keys.js';
import { regionPage, type PublicationStore } from './publication.js';
import type { PublicTarget } from './publicTarget.js';
import { publicRegionIndex } from './regionIndex.js';

/** Internal contract for the offline exporter. Only filtered, immutable Anvil snapshots qualify. */
export interface TerrainSnapshot {
  regionDigests: Record<string, string>;
  targetIdentity: string;
}

export function terrainMetrics() {
  return { reusedRegions: 0, changedRegions: 0, reusedChunks: 0, changedChunks: 0, packs: 0 };
}

type Region = PublicationManifest['regions'][number];

const MiB = 1024 ** 2;
const sourceLimit = 32 * MiB;

const snapshotChanged = () =>
  new ResourceError('SOURCE_SNAPSHOT_CHANGED', 'filtered terrain differs from the export snapshot');

/** Old pages are inherited only from a committed, verified snapshot of this
 * target. A changed page may retain slices in several old immutable packs.
 * Only changed records enter a new pack, in deterministic row-major order. */
export class TerrainPublication {
  readonly targetDigest: string;
  readonly previous?: PublicationManifest;
  private seen = 0;
  constructor(
    private readonly snapshot: TerrainSnapshot,
    previous: PublicationManifest | undefined,
    private readonly store: PublicationStore,
    private readonly target: PublicTarget,
    private readonly source: ObjectReader,
    private readonly work: ByteBudget,
    private readonly concurrency: number,
    private readonly metrics: ReturnType<typeof terrainMetrics>,
    private readonly changed: (ref: ArtifactRef) => void,
  ) {
    if (!snapshot.targetIdentity) throw new TypeError('missing publication target identity');
    this.targetDigest = sha256(canonicalJson(['terrain-pack-v1', snapshot.targetIdentity, target.objectSuffix]));
    if (previous?.incrementalTarget === this.targetDigest) this.previous = previous;
  }
  complete() {
    if (this.seen !== Object.keys(this.snapshot.regionDigests).length) throw snapshotChanged();
  }
  async dimension(world: string, dimension: string, coverage: ChunkCoverage, signal: AbortSignal) {
    if (coverage.chunks.length) throw snapshotChanged();
    const oldMasks = new Map(
      this.previous?.coverage[projectionKey(world, dimension)]?.regions.map((r) => [r.x + ',' + r.z, r.mask]),
    );
    const workers = Math.max(1, Math.min(this.concurrency, Math.floor(this.work.capacity / (128 * MiB))));
    return mapWithConcurrency(coverage.regions, workers, async ({ x: rx, z: rz, mask }): Promise<Region> => {
      signal.throwIfAborted();
      const digest = this.snapshot.regionDigests[JSON.stringify([world, dimension, rx, rz])];
      if (typeof digest !== 'string' || !/^[a-f0-9]{64}$/.test(digest)) throw snapshotChanged();
      this.seen++;
      const old = this.previous && this.store.region(this.previous, world, dimension, rx, rz);
      if (old?.sourceDigest === digest) {
        if (oldMasks.get(rx + ',' + rz) !== mask) throw snapshotChanged();
        this.metrics.reusedRegions++;
        for (let b of Buffer.from(mask, 'base64'))
          while (b) {
            this.metrics.reusedChunks++;
            b &= b - 1;
          }
        return old;
      }
      this.metrics.changedRegions++;
      const oldChunks = new Map<number, PublicationEntry>();
      if (old) {
        const prior = await this.store.page(old.artifact);
        if (prior.world !== world || prior.dimension !== dimension || prior.rx !== rx || prior.rz !== rz)
          throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'region page does not match its publication');
        for (const entry of prior.chunks) {
          const s = entry.selector;
          if (s.kind === 'chunk') oldChunks.set((s.cx & 31) + 32 * (s.cz & 31), entry);
        }
      }
      // One MCA (32 MiB), one decoded record and its encoded output, gzip
      // buffers and index documents. Leave 16 MiB per worker for verification.
      if (this.work.capacity < 128 * MiB)
        throw new ResourceError('RESOURCE_BUSY', 'terrain publication requires a 128 MiB work budget');
      const release = await this.work.waitReserve(112 * MiB, this.concurrency, signal);
      try {
        const path = world + '/dimensions/' + dimension.replace(':', '/') + '/region/r.' + rx + '.' + rz + '.mca';
        const info = await this.source.stat(path);
        if (!info || info.size > sourceLimit) throw snapshotChanged();
        const data = await this.source.readRange(path, 0, info.size + 1);
        if (!data || data.byteLength !== info.size || sha256(data) !== digest) throw snapshotChanged();
        const bits = Buffer.from(mask, 'base64');
        if (bits.length !== 128) throw snapshotChanged();
        const chunks: PublicationEntry[] = [];
        let slices: { entry: PublicationEntry; bytes: Uint8Array }[] = [];
        let size = 0;
        const flush = async () => {
          if (!size) return;
          const payload = Buffer.concat(
            slices.map((s) => s.bytes),
            size,
          );
          const artifact = artifactRef(payload, 'application/octet-stream', 'chunk-pack-gzip-v1');
          let offset = 0;
          for (const slice of slices) {
            slice.entry.pack = { artifact, offset, bytes: slice.bytes.length };
            offset += slice.bytes.length;
          }
          slices = [];
          size = 0;
          await this.upload(artifact, payload, signal);
          this.metrics.packs++;
        };
        for (let i = 0; i < 1024; i++) {
          signal.throwIfAborted();
          const record = getRegionChunkRecord(data, i & 31, i >> 5);
          if (!(bits[i >> 3] & (1 << (i & 7)))) {
            if (record) throw snapshotChanged();
            continue;
          }
          if (record?.compression !== 2) throw snapshotChanged();
          const nbt = inflateSync(record.payload, { maxOutputLength: 16 * MiB - 96 });
          const identity = chunkIdentity(nbt);
          const prior = oldChunks.get(i);
          if (prior && prior.contentDigest === identity.contentDigest) {
            chunks.push(prior);
            this.metrics.reusedChunks++;
            continue;
          }
          const cx = rx * 32 + (i & 31),
            cz = rz * 32 + (i >> 5);
          const prepared = prepareChunkArtifact({ cx, cz, data: nbt }, identity);
          const encoded = prepared.generate();
          const artifact = artifactRef(encoded, 'application/msgpack', 'chunk-msgpack-v1');
          const entry: PublicationEntry = {
            selector: { kind: 'chunk', world, dimension, cx, cz },
            artifact,
            ...identity,
            actionKey: actionKey({
              generator: 'chunk',
              version: 1,
              format: artifact.format,
              params: { dimension, cx, cz },
              dependencies: prepared.dependencies,
            }),
          };
          const bytes = gzipSync(encoded, { level: 3, maxOutputLength: MAX_CHUNK_PACK_BYTES });
          if (size + bytes.length > MAX_CHUNK_PACK_BYTES) await flush();
          chunks.push(entry);
          slices.push({ entry, bytes });
          size += bytes.length;
          this.metrics.changedChunks++;
        }
        await flush();
        const page = regionPage(world, dimension, rx, rz, chunks);
        const index = publicRegionIndex(page.page);
        if (page.artifact.digest !== old?.artifact.digest) await this.store.ensureIndex(page.artifact, page.bytes);
        if (index.artifact.digest !== old?.index?.digest) await this.upload(index.artifact, index.bytes, signal);
        return { world, dimension, rx, rz, sourceDigest: digest, artifact: page.artifact, index: index.artifact };
      } finally {
        release();
      }
    });
  }
  private async upload(ref: ArtifactRef, bytes: Uint8Array, signal: AbortSignal) {
    signal.throwIfAborted();
    await this.target.ensure(ref, bytes);
    await this.target.verify(ref, signal);
    this.changed(ref);
  }
}
