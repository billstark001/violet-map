import { isWorldName } from './worldName.js';
import { isTopMapFormat } from './formats/topMap.js';
import { isDimensionId } from './dimensionId.js';
import type { AtlasFrameRect } from './assets.js';
import type { AtlasDocument } from './contracts.js';
import { canonicalJson } from './resourceCanonical.js';
import {
  RESOURCE_ERROR_CODES,
  RESOURCE_KINDS,
  type ArtifactRef,
  type ResourceErrorCode,
  type ResourceKind,
  type ResourceRef,
  type ResourceViewHead,
} from './resourceTypes.js';

function record(value: unknown, keys: readonly string[]): Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new TypeError('invalid resource document');
  const item = value as Record<string, unknown>;
  if (Object.keys(item).some((key) => !keys.includes(key))) throw new TypeError('unknown resource field');
  return item;
}

function text(value: unknown): string {
  if (typeof value !== 'string' || !value || value.length > 4096) throw new TypeError('invalid resource string');
  return value;
}

function digest(value: unknown): string {
  if (typeof value !== 'string' || !/^[a-f0-9]{64}$/.test(value)) throw new TypeError('invalid SHA-256');
  return value;
}

function integer(value: unknown): number {
  if (!Number.isSafeInteger(value) || (value as number) < 0) throw new TypeError('invalid resource integer');
  return value as number;
}

export function parseArtifactRef(value: unknown): ArtifactRef {
  const item = record(value, ['digest', 'bytes', 'mediaType', 'format']);
  const mediaType = text(item.mediaType);
  if (!/^[a-z0-9!#$&^_.+-]+\/[a-z0-9!#$&^_.+-]+$/.test(mediaType)) throw new TypeError('invalid resource MIME type');
  return { digest: digest(item.digest), bytes: integer(item.bytes), mediaType, format: text(item.format) };
}

export const MAX_CHUNK_PACK_BYTES = 8 * 1024 ** 2;

export function parseChunkRange(offset: unknown, bytes: unknown) {
  const range = { offset: integer(offset), bytes: integer(bytes) };
  if (!range.bytes || range.offset + range.bytes > MAX_CHUNK_PACK_BYTES)
    throw new TypeError('invalid chunk pack range');
  return range;
}

export function parseResourceRef(value: unknown): ResourceRef {
  const item = record(value, ['schemaVersion', 'kind', 'artifact', 'url', 'range']);
  if (item.schemaVersion !== 1 || !RESOURCE_KINDS.includes(item.kind as ResourceKind))
    throw new TypeError('unsupported resource reference');
  const url = text(item.url);
  if (url.startsWith('/') && !url.startsWith('//')) {
    if (url.includes('\\') || [...url].some((char) => char.charCodeAt(0) <= 32) || url.includes('#'))
      throw new TypeError('invalid resource URL');
  } else {
    const parsed = new URL(url);
    if (!['http:', 'https:'].includes(parsed.protocol) || parsed.username || parsed.password || parsed.hash)
      throw new TypeError('invalid resource URL');
  }
  const ref: ResourceRef = {
    schemaVersion: 1,
    kind: item.kind as ResourceKind,
    artifact: parseArtifactRef(item.artifact),
    url,
  };
  if ('range' in item) {
    if (
      ref.kind !== 'chunk' ||
      url.startsWith('/') ||
      ref.artifact.format !== 'chunk-msgpack-v1' ||
      ref.artifact.mediaType !== 'application/msgpack'
    )
      throw new TypeError('invalid packed chunk reference');
    const range = record(item.range, ['offset', 'bytes']);
    ref.range = parseChunkRange(range.offset, range.bytes);
  }
  return ref;
}

export function parseResourceViewHead(value: unknown): ResourceViewHead {
  const item = record(value, [
    'schemaVersion',
    'viewId',
    'mode',
    'sourceScope',
    'generation',
    'renderRoot',
    'publicationId',
  ]);
  if (item.schemaVersion !== 1) throw new TypeError('unsupported resource view');
  const base = {
    schemaVersion: 1 as const,
    viewId: text(item.viewId),
    sourceScope: text(item.sourceScope),
    generation: integer(item.generation),
    renderRoot: digest(item.renderRoot),
  };
  if (item.mode === 'public') return { ...base, mode: 'public', publicationId: digest(item.publicationId) };
  if (item.mode !== 'server' || 'publicationId' in item) throw new TypeError('invalid resource delivery mode');
  return { ...base, mode: 'server' };
}

export class ResourceError extends Error {
  constructor(
    readonly code: ResourceErrorCode,
    message: string,
    readonly retryable = false,
  ) {
    super(message);
    this.name = 'ResourceError';
  }
}

function atlasFrame(frame: AtlasFrameRect): boolean {
  return (
    Number.isFinite(frame?.u0) &&
    Number.isFinite(frame?.v0) &&
    Number.isFinite(frame?.u1) &&
    Number.isFinite(frame?.v1) &&
    frame.u0 >= 0 &&
    frame.v0 >= 0 &&
    frame.u0 < frame.u1 &&
    frame.v0 < frame.v1 &&
    frame.u1 <= 1 &&
    frame.v1 <= 1
  );
}

/** Validate the whole atlas once. The renderer consumes every entry, even
 * when the caller only requests a subset of the published texture IDs. */
export function parseAtlasDocument(bytes: Uint8Array, image: ArtifactRef): AtlasDocument {
  let doc: AtlasDocument;
  try {
    doc = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
    if (
      doc?.schemaVersion !== 2 ||
      canonicalJson(parseArtifactRef(doc.image)) !== canonicalJson(image) ||
      ![doc.width, doc.height].every((n) => Number.isSafeInteger(n) && n > 0 && n <= 8192) ||
      ![doc.index, doc.avgColors, doc.hasAlpha].every((v) => v && typeof v === 'object' && !Array.isArray(v))
    )
      throw new TypeError('invalid atlas header');
  } catch {
    throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'invalid atlas manifest or image mismatch');
  }
  for (const [id, rect] of Object.entries(doc.index)) {
    const rgba = doc.avgColors[id];
    if (
      !atlasFrame(rect) ||
      typeof doc.hasAlpha[id] !== 'boolean' ||
      !Array.isArray(rgba) ||
      rgba.length !== 4 ||
      !rgba.every((v) => Number.isFinite(v) && v >= 0 && v <= 1)
    )
      throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'invalid atlas sprite: ' + id);
    const animation = rect.animation;
    if (
      animation !== undefined &&
      (!Array.isArray(animation?.frames) ||
        !Array.isArray(animation.times) ||
        !animation.frames.length ||
        animation.frames.length !== animation.times.length ||
        !animation.frames.every(atlasFrame) ||
        !animation.times.every((n) => Number.isSafeInteger(n) && n > 0 && n <= 255))
    )
      throw new ResourceError('RESOURCE_INTEGRITY_FAILED', 'invalid atlas animation: ' + id);
  }
  return doc;
}

export function parseResourceError(value: unknown): ResourceError {
  const item = record(value, ['code', 'message', 'retryable']);
  if (!RESOURCE_ERROR_CODES.some((code) => code === item.code) || typeof item.retryable !== 'boolean')
    throw new TypeError('invalid resource error document');
  return new ResourceError(item.code as ResourceErrorCode, text(item.message), item.retryable);
}

export function parseResourceSelector(value: unknown): import('./resources.js').ResourceSelector {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw new TypeError('invalid resource selector');
  const v = value as Record<string, unknown>;
  const fields: Record<string, string[]> = {
    chunk: ['world', 'dimension', 'cx', 'cz'],
    atlas: ['textureSetId'],
    texture: ['id'],
    'asset-bundle': [],
    'game-data': ['name'],
    'top-map-tile': ['world', 'dimension', 'rx', 'rz'],
    'overlay-media': ['mapId', 'dimension', 'assetId', 'versionId'],
  };
  if (typeof v.kind !== 'string' || !Object.hasOwn(fields, v.kind))
    throw new TypeError('unsupported resource selector');
  record(v, ['kind', ...fields[v.kind]]);
  for (const key of fields[v.kind]) {
    if (['cx', 'cz', 'rx', 'rz'].includes(key)) {
      if (!Number.isSafeInteger(v[key]) || Math.abs(v[key] as number) > 2147483647)
        throw new TypeError('invalid resource coordinate');
    } else if (typeof v[key] !== 'string' || !(v[key] as string).length || (v[key] as string).length > 256)
      throw new TypeError('invalid selector string');
  }
  if ('world' in v && !isWorldName(v.world)) throw new TypeError('invalid resource world');
  for (const key of ['mapId', 'assetId', 'textureSetId'])
    if (key in v && !/^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(v[key] as string))
      throw new TypeError('invalid resource identity');
  if ('dimension' in v && !isDimensionId(v.dimension)) throw new TypeError('invalid resource dimension');
  if (
    v.kind === 'texture' &&
    (!/^[a-z0-9_.-]+:[a-z0-9_./-]+$/.test(v.id as string) || (v.id as string).split(/[/:]/).includes('..'))
  )
    throw new TypeError('invalid texture id');
  if (v.kind === 'game-data' && !['blocks', 'biomes', 'dimensions'].includes(v.name as string))
    throw new TypeError('invalid game data name');
  if ('versionId' in v) digest(v.versionId);
  return { ...v } as unknown as import('./resources.js').ResourceSelector;
}

export function mediaArtifact(version: { digest: string; bytes: number; mediaType: string }): ArtifactRef {
  const formats: Record<string, string> = {
    'image/png': 'png',
    'image/jpeg': 'jpeg',
    'image/webp': 'webp',
    'image/svg+xml': 'svg',
    'model/gltf-binary': 'glb',
  };
  const format = formats[version.mediaType];
  if (!format) throw new TypeError('unsupported media representation');
  return parseArtifactRef({ digest: version.digest, bytes: version.bytes, mediaType: version.mediaType, format });
}

export function parseResolvedResource(value: unknown): import('./resourceTypes.js').ResolvedResource {
  const item = record(value, [
    'selector',
    'missing',
    'resource',
    'manifest',
    'image',
    'contentDigest',
    'terrainDigest',
    'entityDigest',
  ]);
  const selector = parseResourceSelector(item.selector);
  if (item.missing === true) {
    if (
      !['chunk', 'texture'].includes(selector.kind) ||
      Object.keys(item).some((k) => !['selector', 'missing'].includes(k))
    )
      throw new TypeError('invalid missing resource');
    return { selector, missing: true };
  }
  if ('missing' in item) throw new TypeError('invalid missing discriminator');
  if (selector.kind === 'atlas') {
    if (Object.keys(item).some((k) => !['selector', 'manifest', 'image'].includes(k)))
      throw new TypeError('invalid atlas result');
    const manifest = parseResourceRef(item.manifest),
      image = parseResourceRef(item.image);
    if (
      manifest.kind !== 'atlas-manifest' ||
      image.kind !== 'atlas-image' ||
      manifest.artifact.format !== 'atlas-manifest-v2' ||
      manifest.artifact.mediaType !== 'application/json' ||
      image.artifact.mediaType !== 'image/png' ||
      image.artifact.format !== 'png'
    )
      throw new TypeError('unsupported atlas representation');
    return { selector, manifest, image };
  }
  if ('manifest' in item || 'image' in item) throw new TypeError('mixed resource result');
  const resource = parseResourceRef(item.resource);
  if (resource.kind !== selector.kind) throw new TypeError('resource kind mismatch');
  if (selector.kind === 'chunk') {
    if (resource.artifact.format !== 'chunk-msgpack-v1' || resource.artifact.mediaType !== 'application/msgpack')
      throw new TypeError('unsupported chunk format');
    return {
      selector,
      resource,
      contentDigest: digest(item.contentDigest),
      terrainDigest: digest(item.terrainDigest),
      ...(item.entityDigest !== undefined ? { entityDigest: digest(item.entityDigest) } : {}),
    };
  }
  const expected: Record<string, [string, string]> = {
    texture: ['png', 'image/png'],
    'asset-bundle': ['asset-bundle-json-v1', 'application/json'],
    'game-data': ['game-data-json-v1', 'application/json'],
  };
  const representation = expected[selector.kind];
  if (
    (representation &&
      (resource.artifact.format !== representation[0] || resource.artifact.mediaType !== representation[1])) ||
    (selector.kind === 'top-map-tile' &&
      (!isTopMapFormat(resource.artifact.format) || resource.artifact.mediaType !== 'application/msgpack'))
  )
    throw new TypeError('unsupported resource representation');
  if (
    selector.kind === 'overlay-media' &&
    (resource.artifact.digest !== selector.versionId ||
      resource.artifact.format !== mediaArtifact(resource.artifact).format)
  )
    throw new TypeError('media business version does not match resource');
  if (Object.keys(item).some((k) => !['selector', 'resource'].includes(k)))
    throw new TypeError('invalid resource result fields');
  return { selector, resource };
}
