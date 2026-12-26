import type { MediaVersion, OverlayMediaReference } from '@violet-map/core/overlays';
import { resourceDownloader } from '../resources/download';

export type OverlayMediaLoader<T, Device> = (
  reference: OverlayMediaReference,
  signal: AbortSignal,
  maxTextureSize: number,
  device: Device,
) => Promise<T>;

export function createOverlayMediaLoader<T, Device>(
  decode: (
    bytes: ArrayBuffer,
    version: MediaVersion,
    signal: AbortSignal,
    maxTextureSize: number,
    device: Device,
  ) => Promise<T>,
): OverlayMediaLoader<T, Device> {
  return async (reference, signal, maxTextureSize, device) => {
    const bytes = await resourceDownloader.download(reference.resource, signal);
    signal.throwIfAborted();
    const buffer =
      bytes.byteOffset === 0 && bytes.byteLength === bytes.buffer.byteLength ? bytes.buffer : bytes.slice().buffer;
    return decode(buffer, reference.version, signal, maxTextureSize, device);
  };
}
