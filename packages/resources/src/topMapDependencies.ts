import { canonicalJson, ResourceError } from '@violet-map/core/resources';
import { sha256 } from '@violet-map/storage';
import { deflateSync } from 'node:zlib';
import type { WorldSource } from './sources/worldChunks.js';

// The v6 wire format stays compatible. Invalidate both tile actions and
// existing manifests when CPU sampling rules or color/light profiles change.
export const TOPMAP_COLOR_VERSION = 5;
export const TOPMAP_LIGHT_VERSION = 2;
export const TOPMAP_GENERATOR = `topmap-v6-rust2-colors${TOPMAP_COLOR_VERSION}-light${TOPMAP_LIGHT_VERSION}-dependencies1`;

export interface TopMapDependencies {
  schemaVersion: 1;
  environment: string;
  hasSkyLight: boolean;
}

/** All 1,024 slots contribute to the action, including missing columns. */
export function topMapTerrainDigest(rx: number, rz: number, digestBySlot: ReadonlyMap<number, string>) {
  return sha256(
    canonicalJson(
      Array.from({ length: 1024 }, (_, slot) => ({
        cx: rx * 32 + (slot & 31),
        cz: rz * 32 + (slot >> 5),
        digest: digestBySlot.get(slot) ?? null,
      })),
    ),
  );
}

/** Uses the effective override-before-region terrain source, exactly as the viewer does. */
export async function prepareTopMapRegion(
  source: Pick<WorldSource, 'readChunks'>,
  world: string,
  dimension: string,
  rx: number,
  rz: number,
  columns = false,
) {
  const dependencies = new Map<number, string>();
  const entries = new Map<string, { cx: number; cz: number; data: Uint8Array }>();
  let inputBytes = 0;
  // Two decoded columns at a time preserve the work bound even for maximum
  // sized NBT inputs, while sharing layout/header/revision probes.
  for (let offset = 0; offset < 1024; offset += 2) {
    const coordinates = [offset, offset + 1].map((i) => ({ cx: rx * 32 + (i % 32), cz: rz * 32 + Math.floor(i / 32) }));
    const chunks = await source.readChunks(world, dimension, coordinates);
    for (let index = 0; index < coordinates.length; index++) {
      const { cx, cz } = coordinates[index];
      const chunk = chunks[index] ?? null;
      if (chunk) dependencies.set(offset + index, chunk.terrainDigest);
      if (chunk && columns) {
        // Dense, filtered worlds routinely exceed 64 MiB of raw NBT in a
        // single region. Keep large TAG_Compound records compressed between
        // the two passes. The Rust sampler accepts both raw and zlib payloads.
        const data =
          chunk.data[0] === 10 && chunk.data.byteLength > 48 * 1024
            ? deflateSync(chunk.data, { level: 1 })
            : chunk.data;
        inputBytes += data.byteLength;
        if (inputBytes > 64 * 1024 ** 2)
          throw new ResourceError('RESOURCE_BUSY', 'topmap region exceeds terrain input budget');
        entries.set(`${cx},${cz}`, { cx, cz, data });
      }
    }
  }
  return { digest: topMapTerrainDigest(rx, rz, dependencies), entries };
}

export function topMapAction(terrain: string, environment: string, parameters: unknown) {
  return sha256(canonicalJson({ generator: TOPMAP_GENERATOR, terrain, environment, parameters }));
}

export function topMapParameters(
  top: {
    sampleStride: number;
    colorStride: number;
    lightStride: number;
    approach: string;
    lightMode: string;
    wallColors?: boolean;
  },
  hasSkyLight: boolean,
) {
  return {
    sampleStride: top.sampleStride,
    colorStride: top.colorStride,
    lightStride: top.lightStride,
    approach: top.approach,
    lightMode: top.lightMode,
    // Keep all v6 action keys stable. Bump this only when D changes.
    ...(top.wallColors ? { wallColors: 'rgb565le-v2' } : {}),
    hasSkyLight,
  };
}

export function topMapEnvironment(assets: string, blocks: unknown, biomes: unknown) {
  return sha256(
    canonicalJson({
      generator: TOPMAP_GENERATOR,
      assets,
      blocks: JSON.parse(JSON.stringify(blocks)),
      biomes: JSON.parse(JSON.stringify(biomes)),
    }),
  );
}
