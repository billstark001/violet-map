import { parseStaticGlb } from '@violet-map/core/overlays';

interface Document {
  images?: { bufferView: number; mimeType: string }[];
  bufferViews?: { buffer: number; byteOffset?: number; byteLength: number }[];
}

/** Resolve only embedded images. Geometry, scene transforms and materials
 * are read from the original container in Rust, once per media version. */
export function* embeddedImages(buffer: ArrayBuffer): Generator<Blob> {
  const doc = parseStaticGlb(new Uint8Array(buffer)) as Document;
  if (!doc.images?.length) return;
  const view = new DataView(buffer);
  const header = 20 + view.getUint32(12, true);
  if (header + 8 > buffer.byteLength || view.getUint32(header + 4, true) !== 0x004e4942)
    throw new Error('missing GLB binary chunk');
  const payload = header + 8,
    size = view.getUint32(header, true);
  if (payload + size > buffer.byteLength) throw new Error('truncated GLB binary chunk');
  for (const image of doc.images) {
    const source = doc.bufferViews?.[image.bufferView];
    if (!source || source.buffer !== 0) throw new Error('invalid GLB image buffer');
    const start = source.byteOffset ?? 0,
      length = source.byteLength;
    if (
      !Number.isSafeInteger(start) ||
      !Number.isSafeInteger(length) ||
      start < 0 ||
      length <= 0 ||
      start + length > size
    )
      throw new Error('invalid GLB image range');
    yield new Blob([new Uint8Array(buffer, payload + start, length)], { type: image.mimeType });
  }
}
