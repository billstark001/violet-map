import { ResourceError, type ArtifactRef } from '@violet-map/core/resources';
import { WorkLimiter } from '@violet-map/core/async';
import type { ObjectReader } from '@violet-map/core/storage';
import {
  ContentAddressedStorage,
  createPublicObjectUrl,
  publicObjectKey,
  verifyPublicArtifact,
} from '@violet-map/storage';
import type { PublicationStore } from './publication.js';
import { ByteBudget } from './budget.js';

export const MAX_PUBLIC_IO = 8;

export class PublicTarget {
  private readonly cas: ContentAddressedStorage;
  private readonly url: (key: string) => string;
  private readonly verifications = new WorkLimiter(
    MAX_PUBLIC_IO,
    MAX_PUBLIC_IO,
    () => new ResourceError('RESOURCE_BUSY', 'public verification queue exhausted', true),
  );
  readonly metrics = { put: 0, uploadedBytes: 0, verifyGet: 0, verifiedBytes: 0 };
  constructor(
    private readonly reader: ObjectReader,
    private readonly writer:
      | (ObjectReader &
          import('@violet-map/storage').ConditionalObjectWriter &
          import('@violet-map/storage').ObjectScanner & { delete(key: string): Promise<void> })
      | undefined,
    baseUrl: string,
    private readonly authority: PublicationStore,
    private readonly origins: readonly string[],
    private readonly work = new ByteBudget(128 * 1024 ** 2),
    readonly objectSuffix: '' | '.bin' = '',
  ) {
    this.cas = new ContentAddressedStorage(reader, writer);
    this.url = createPublicObjectUrl(baseUrl);
  }
  key(ref: ArtifactRef) {
    return publicObjectKey(ref) + this.objectSuffix;
  }
  async ensure(ref: ArtifactRef, bytes: Uint8Array): Promise<void> {
    const key = this.key(ref);
    const existing = await this.reader.stat(key);
    if (existing) {
      if (existing.size !== ref.bytes)
        throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'public object size conflict');
      return;
    }
    if (!this.writer) throw new ResourceError('RESOURCE_NOT_PUBLISHED', 'public object is not published');
    await this.authority.acquire();
    if (
      await this.cas.createIfMissing(ref, bytes, key, {
        contentType: ref.mediaType,
        cacheControl: 'public, max-age=31536000, immutable',
        digest: ref.digest,
      })
    ) {
      this.metrics.put++;
      this.metrics.uploadedBytes += bytes.byteLength;
    }
  }
  async verify(ref: ArtifactRef, signal = new AbortController().signal): Promise<void> {
    signal.throwIfAborted();
    return this.verifications.run(async () => {
      // Generation and public verification share a work budget. Never hold an
      // upload lease while waiting here, or a large object could block itself.
      const release = await this.work.waitReserve(ref.bytes * 2, MAX_PUBLIC_IO, signal);
      try {
        for (const origin of this.origins.length ? this.origins : ['*']) {
          signal.throwIfAborted();
          await verifyPublicArtifact(ref, this.url(this.key(ref)), {
            origin: origin === '*' ? 'https://violet-resource-verification.invalid' : origin,
            onAttempt: () => {
              // Drain an already-started anonymous GET, but never start a
              // retry after the publication was canceled.
              signal.throwIfAborted();
              this.metrics.verifyGet++;
            },
          });
          this.metrics.verifiedBytes += ref.bytes;
        }
      } finally {
        release();
      }
    });
  }
  async exists(ref: ArtifactRef): Promise<boolean> {
    const info = await this.reader.stat(this.key(ref));
    if (!info) return false;
    if (info.size !== ref.bytes) throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'public object size mismatch');
    return true;
  }
  async *inventory() {
    if (!this.writer) throw new Error('public target is read-only');
    for await (const object of this.writer.scan('objects')) if (this.owns(object.path)) yield object;
  }
  private owns(key: string) {
    const match = /^objects\/([a-f0-9]{2})\/([a-f0-9]{64})(\.bin)?$/.exec(key);
    return match && match[2].startsWith(match[1]) && (match[3] ?? '') === this.objectSuffix;
  }
  async deleteObject(key: string) {
    if (!this.writer || !this.owns(key)) throw new Error('invalid public object GC key');
    await this.authority.assertWriter();
    await this.writer.delete(key);
  }
}
