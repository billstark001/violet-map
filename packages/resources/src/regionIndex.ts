import { encode } from '@msgpack/msgpack';
import { ResourceError, type RegionResourcePage } from '@violet-map/core/resources';
import { artifactRef, representationKey } from '@violet-map/storage';

// The private control page contains generation keys. Only expose the pinned
// content identities and the exact public object keys needed by a viewer.
export function publicRegionIndex(page: RegionResourcePage) {
  const { world, dimension, rx, rz } = page;
  const chunks = page.chunks.map(({ selector, artifact, contentDigest, terrainDigest, entityDigest }) => {
    if (
      selector.kind !== 'chunk' ||
      artifact.mediaType !== 'application/msgpack' ||
      artifact.format !== 'chunk-msgpack-v1' ||
      !contentDigest ||
      !terrainDigest
    )
      throw new ResourceError('UNSUPPORTED_RESOURCE_FORMAT', 'invalid indexed chunk');
    const slot = (selector.cx & 31) + 32 * (selector.cz & 31);
    const digests = [representationKey(artifact), artifact.digest, contentDigest, terrainDigest];
    if (entityDigest) digests.push(entityDigest);
    return [slot, artifact.bytes, ...digests.map((hex) => Buffer.from(hex, 'hex'))];
  });
  const bytes = encode({ schemaVersion: 1, world, dimension, rx, rz, chunks });
  return { bytes, artifact: artifactRef(bytes, 'application/msgpack', 'region-msgpack-v1') };
}
