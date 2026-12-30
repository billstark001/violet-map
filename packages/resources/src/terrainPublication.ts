import { mapWithConcurrency } from '@violet-map/core/async';
import type { ChunkCoverage } from '@violet-map/core/contracts';
import {
  TOP_MAP_TILE_BLOCKS,
  topMapFormat,
  type TopMapRegionManifestEntry,
  type TopMapTileSetManifest,
} from '@violet-map/core/formats/top-map';
import { getRegionChunkRecord } from '@violet-map/core/region';
import {
  canonicalJson,
  MAX_CHUNK_PACK_BYTES,
  parseArtifactRef,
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
import {
  TOPMAP_COLOR_VERSION,
  TOPMAP_LIGHT_VERSION,
  topMapAction,
  topMapParameters,
  topMapTerrainDigest,
} from './topMapDependencies.js';
import { readBakedTile } from './topMapSource.js';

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

function tileParameters(top: TopMapTileSetManifest) {
  return canonicalJson({
    parameters: topMapParameters(top, top.dependency!.hasSkyLight),
    environment: top.dependency!.environment,
    colorVersion: top.colorVersion,
    lightVersion: top.lightVersion,
    format: top.format,
    tileSizeBlocks: top.tileSizeBlocks,
  });
}

/** Old pages are inherited only from a committed, verified snapshot of this
 * target. A changed page may retain slices in several old immutable packs.
 * Only changed records enter a new pack, in deterministic row-major order. */
export class TerrainPublication {
  readonly targetDigest: string;
  readonly previous?: PublicationManifest;
  private readonly terrainDigests = new WeakMap<Region, string>();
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
  private async readRegion(world: string, dimension: string, rx: number, rz: number, digest: string) {
    const path = world + '/dimensions/' + dimension.replace(':', '/') + '/region/r.' + rx + '.' + rz + '.mca';
    const info = await this.source.stat(path);
    if (!info || info.size > sourceLimit) throw snapshotChanged();
    const data = await this.source.readRange(path, 0, info.size + 1);
    if (!data || data.byteLength !== info.size || sha256(data) !== digest) throw snapshotChanged();
    return data;
  }
  /** Adding tiles to a terrain-only publication or changing the bake profile
   * needs the dependency digest of an inherited region. Read the filtered MCA
   * once locally, without fetching its private page or any public objects. */
  private async tileTerrain(region: Region) {
    const known = this.terrainDigests.get(region);
    if (known) return known;
    const { world, dimension, rx, rz } = region;
    const data = await this.readRegion(world, dimension, rx, rz, region.sourceDigest!);
    const digests = new Map<number, string>();
    for (let i = 0; i < 1024; i++) {
      const record = getRegionChunkRecord(data, i & 31, i >> 5);
      if (!record) continue;
      if (record.compression !== 2) throw snapshotChanged();
      digests.set(i, sha256(inflateSync(record.payload, { maxOutputLength: 16 * MiB - 96 })));
    }
    return topMapTerrainDigest(rx, rz, digests);
  }
  /** The validated manifest fixes the environment for the duration of the
   * snapshot. Inherit an entry only when provenance and output both match. */
  tilePlan(world: string, dimension: string, top: TopMapTileSetManifest, regions: Region[]) {
    if (
      !top.dependency ||
      top.dependency.schemaVersion !== 1 ||
      top.colorVersion !== TOPMAP_COLOR_VERSION ||
      top.lightVersion !== TOPMAP_LIGHT_VERSION ||
      top.tileSizeBlocks !== TOP_MAP_TILE_BLOCKS ||
      top.format !== 'msgpack'
    )
      throw new ResourceError('TOPMAP_REBAKE_REQUIRED', 'unsupported baked tile profile');
    const previous = this.previous?.topMaps[projectionKey(world, dimension)]?.topMap;
    const comparable = previous?.dependency && tileParameters(previous) === tileParameters(top);
    const priorTiles = new Map((comparable ? previous.regions : []).map((tile) => [tile.x + ',' + tile.z, tile]));
    const selected = new Map(regions.map((r) => [r.rx + ',' + r.rz, r]));
    const parameters = topMapParameters(top, top.dependency.hasSkyLight);
    const environment = top.dependency.environment;
    return (tile: TopMapRegionManifestEntry, old?: PublicationEntry) => {
      const key = tile.x + ',' + tile.z;
      const region = selected.get(key);
      const ref = tile.artifact && parseArtifactRef(tile.artifact);
      if (!region || !ref || ref.format !== topMapFormat(top.wallColors) || ref.mediaType !== 'application/msgpack')
        throw new ResourceError('TOPMAP_REBAKE_REQUIRED', 'baked tile has no matching terrain or artifact');
      const prior = priorTiles.get(key);
      if (
        old &&
        prior?.artifact &&
        prior.hash === tile.hash &&
        canonicalJson(prior.artifact) === canonicalJson(ref) &&
        canonicalJson(old.artifact) === canonicalJson(ref) &&
        this.previous &&
        this.store.region(this.previous, world, dimension, tile.x, tile.z)?.sourceDigest === region.sourceDigest
      )
        return null;
      return async () => {
        const digest = await this.tileTerrain(region);
        if (tile.hash !== topMapAction(digest, environment, parameters))
          throw new ResourceError('TOPMAP_REBAKE_REQUIRED', 'effective terrain changed; rebake this topmap region');
        return readBakedTile(this.source, world, dimension, tile);
      };
    };
  }
  async dimension(world: string, dimension: string, coverage: ChunkCoverage, signal: AbortSignal, withTiles = false) {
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
        const data = await this.readRegion(world, dimension, rx, rz, digest);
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
        const region = {
          world,
          dimension,
          rx,
          rz,
          sourceDigest: digest,
          artifact: page.artifact,
          index: index.artifact,
        };
        if (withTiles) {
          const digests = new Map<number, string>();
          for (const entry of chunks) {
            const s = entry.selector;
            if (s.kind === 'chunk') digests.set((s.cx & 31) + 32 * (s.cz & 31), entry.terrainDigest!);
          }
          this.terrainDigests.set(region, topMapTerrainDigest(rx, rz, digests));
        }
        return region;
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
