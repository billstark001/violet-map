import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import sharp from 'sharp';
import { getRegionChunkRecord } from '../../../packages/core/dist/region.js';

// Use the same native snapshot and MCA payloads in Node and browser runs.
export async function rendererInput({ dimension, fixture, region }) {
  const doc = JSON.parse(await fs.readFile(path.join(fixture, 'scene.json'), 'utf8'));
  const { bundle: models, atlas, blockInfo, textureHasAlpha } = doc;
  const { origin, size, camera } = region ? JSON.parse(await fs.readFile(region, 'utf8')) : doc;

  for (let i = 0; i < 3; i++)
    assert(origin[i] >= doc.origin[i] && origin[i] + size[i] <= doc.origin[i] + doc.size[i], 'view outside snapshot');

  const png = await fs.readFile(path.join(fixture, 'atlas.png'));

  const {
    data: pixels,
    info: { width, height },
  } = await sharp(png).ensureAlpha().raw().toBuffer({ resolveWithObject: true });
  const avgColors = {};

  for (const [id, rect] of Object.entries(atlas)) {
    const rgb = [0, 0, 0];
    let n = 0,
      opacity = 0,
      count = 0;
    for (let y = Math.round(rect.v0 * height); y < Math.round(rect.v1 * height); y++)
      for (let x = Math.round(rect.u0 * width); x < Math.round(rect.u1 * width); x++) {
        const i = 4 * (y * width + x);
        opacity += pixels[i + 3];
        count++;
        if (pixels[i + 3] < 32) continue;
        for (let c = 0; c < 3; c++) rgb[c] += pixels[i + c];
        n++;
      }
    if (n) avgColors[id] = [...rgb.map((v) => v / n / 255), opacity / count / 255];
  }

  const biomes = {};

  const hex = (rgb) => rgb.reduce((v, n) => v * 256 + Math.round(n * 255), 0);

  doc.biomeNames.forEach((id, i) => {
    const b = doc.biomes[i];
    biomes[id] = {
      temperature: 0.8,
      downfall: 0.4,
      effects: { grass_color: hex(b.grass), foliage_color: hex(b.foliage), water_color: hex(b.water) },
    };
  });

  biomes.default = biomes['minecraft:plains'] ?? Object.values(biomes)[0];

  const init = {
    type: 'init',
    bundle: models,
    atlasIndex: atlas,
    textureHasAlpha,
    blockInfo,
    biomes,
    avgColors,
    grassColormap: null,
    foliageColormap: null,
  };
  const regions = new Map();

  async function column(kind, x, z) {
    const file = path.join(dimension, kind, `r.${Math.floor(x / 32)}.${Math.floor(z / 32)}.mca`);
    if (!regions.has(file))
      regions.set(
        file,
        await fs.readFile(file).catch((e) => {
          if (e.code === 'ENOENT' && kind === 'entities') return null;
          throw e;
        }),
      );
    const bytes = regions.get(file);
    if (!bytes) return;
    const record = getRegionChunkRecord(bytes, x & 31, z & 31);
    return record && Buffer.from(record.payload).toString('base64');
  }

  const columns = [];

  for (let x = origin[0]; x < origin[0] + size[0]; x += 16)
    for (let z = origin[2]; z < origin[2] + size[2]; z += 16) {
      const cx = x / 16,
        cz = z / 16,
        key = `bench|minecraft:overworld|${cx},${cz}`;
      const chunk = await column('region', cx, cz);
      assert(chunk, 'missing ' + key);
      columns.push({
        type: 'chunk',
        cx,
        cz,
        key,
        dimension: { hasSkyLight: true },
        chunk,
        entities: await column('entities', cx, cz),
        contentDigest: key,
      });
    }

  return { png, columns, init, camera, origin, size };
}
