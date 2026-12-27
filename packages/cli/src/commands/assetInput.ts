import { defaultDataUrl } from '@violet-map/core/defaults';
import type { Rgba } from '@violet-renderer/wasm/analysis';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { loadCapability } from '../capabilities.js';

import { type AssetBundle, type BlockInfo, type BlockInfoMap } from '@violet-map/core/assets';
import { PNG } from 'pngjs';
import { isMissingPath, resolvePath } from './paths.js';

export async function readTextureAverageColors(assetDirs: string[]): Promise<Record<string, Rgba>> {
  const { averageTexture } = await loadCapability('@violet-renderer/wasm/analysis');
  const { createAssetPack } = await loadCapability('@violet-map/resources/asset-pack');
  const assets = createAssetPack({
    assets: { dirs: assetDirs },
    cache: { textureBytes: 0 },
  });
  const colors: Record<string, Rgba> = Object.create(null);
  for (const id of await assets.textureIds()) {
    const texture = await assets.readTextureFile(id);
    if (!texture) continue;
    try {
      const { bytes } = texture;
      const png = PNG.sync.read(Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength));
      const color = averageTexture(png.data);
      if (color) colors[id] = color;
    } catch (error) {
      throw new Error('invalid texture PNG: ' + id, { cause: error });
    }
  }
  return colors;
}

export function dataFileCandidates(name: string, explicit?: string): string[] {
  if (explicit) return [resolvePath(explicit)];
  const out: string[] = [];
  const dataDir = process.env.DATA_DIR ? resolvePath(process.env.DATA_DIR) : null;
  const version = process.env.MC_VERSION;
  if (dataDir && version) out.push(path.join(dataDir, 'versions', version, name));
  if (dataDir) out.push(path.join(dataDir, name));
  out.push(fileURLToPath(defaultDataUrl(name as 'biomes.json' | 'dimensions.json' | 'block-overrides.json')));
  return out;
}

export async function readJsonFirst<T>(candidates: string[]): Promise<T | null> {
  for (const file of candidates) {
    let text: string;
    try {
      text = await fs.readFile(file, 'utf8');
    } catch (error) {
      if (isMissingPath(error)) continue;
      throw error;
    }
    try {
      return JSON.parse(text) as T;
    } catch (error) {
      throw new Error(`invalid JSON in ${file}`, { cause: error });
    }
  }
  return null;
}

export async function readColormapFromAssets(assetDirs: string[], name: string): Promise<Uint8Array | null> {
  const { createAssetPack } = await loadCapability('@violet-map/resources/asset-pack');
  const assets = createAssetPack({
    assets: { dirs: assetDirs },
    cache: { textureBytes: 0 },
  });
  const texture = await assets.readTextureFile(`minecraft:colormap/${name}`);
  if (!texture) return null;
  const png = PNG.sync.read(Buffer.from(texture.bytes));
  if (png.width !== 256 || png.height !== 256) throw new Error('colormap must be 256 by 256');
  return Uint8Array.from(png.data);
}

export async function loadBlockInfo(file?: string): Promise<BlockInfoMap | undefined> {
  if (file) return JSON.parse(await fs.readFile(resolvePath(file), 'utf8')) as BlockInfoMap;
  const { createGameDataSource } = await loadCapability('@violet-map/resources/game-data');
  return createGameDataSource({
    dataVersion: process.env.MC_DATA_VERSION ?? process.env.MC_VERSION ?? '1.21.4',
    readOverrides: async () =>
      (await readJsonFirst<Record<string, Partial<BlockInfo>>>(dataFileCandidates('block-overrides.json'))) ?? {},
  }).buildBlockInfo();
}

export async function loadAssetBundleFromDirs(dirs: string[]): Promise<AssetBundle> {
  const { createAssetPack } = await loadCapability('@violet-map/resources/asset-pack');
  return createAssetPack({
    assets: { dirs },
    cache: { textureBytes: 0 },
  }).buildAssetBundle();
}
