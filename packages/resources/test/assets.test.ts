import assert from 'node:assert/strict';
import { mkdir, mkdtemp, rm, truncate, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { PNG } from 'pngjs';
import { collectTextureIds } from '@violet-map/core/assets';
import { parseAtlasDocument } from '@violet-map/core/resources';
import { createAssetPack } from '../src/assetPack.js';

test('asset JSON size is checked before allocation and a failed build does not retain a rejected result', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'violet-asset-budget-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const directory = path.join(root, 'test/models');
  await mkdir(directory, { recursive: true });
  const file = path.join(directory, 'large.json');
  await writeFile(file, '{}');
  await truncate(file, 8 * 1024 ** 2 + 1);
  const pack = createAssetPack({ assets: { dirs: [root] }, cache: { textureBytes: 0 } });
  await assert.rejects(pack.buildAssetBundle(), { code: 'RESOURCE_BUSY' });
  await writeFile(file, '{}');
  assert.deepEqual((await pack.buildAssetBundle()).models['test:large'], {});
});

test('atlas keeps animation frames when interpolation would exceed the pixel budget', async () => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'violet-atlas-'));
  const previousAssetsDirs = process.env.ASSETS_DIRS;
  process.env.ASSETS_DIRS = root;
  try {
    const textureDir = path.join(root, 'test', 'textures', 'block');
    await mkdir(textureDir, { recursive: true });
    const png = new PNG({ width: 256, height: 1024 });
    png.data.fill(255);
    for (let i = 3; i < png.data.length; i += 4) png.data[i] = 180;
    await writeFile(path.join(textureDir, 'sheet.png'), PNG.sync.write(png));
    await writeFile(
      path.join(textureDir, 'sheet.png.mcmeta'),
      JSON.stringify({ animation: { frametime: 255, interpolate: true } }),
    );
    const { createAssetPack } = await import('../src/assetPack.js');
    const { prepareTextureAtlas } = createAssetPack({
      assets: { dirs: [root] },
      cache: { textureBytes: 0 },
    });
    const { manifest } = await (await prepareTextureAtlas(['test:block/sheet'])).generate();
    assert.equal(manifest.schemaVersion, 2);
    assert.deepEqual([manifest.width, manifest.height], [1024, 544]);
    const sheet = manifest.index['test:block/sheet'];
    assert.equal((sheet.v1 - sheet.v0) * manifest.height, 256);
    assert.deepEqual(manifest.avgColors['test:block/sheet'], [1, 1, 1, 180 / 255]);
    assert.equal(manifest.index['test:block/sheet'].animation?.frames.length, 4);
    assert.deepEqual(manifest.index['test:block/sheet'].animation?.times, [255, 255, 255, 255]);
  } finally {
    if (previousAssetsDirs === undefined) delete process.env.ASSETS_DIRS;
    else process.env.ASSETS_DIRS = previousAssetsDirs;
    await rm(root, { recursive: true, force: true });
  }
});

test('parallel atlas reads retain frame order, interpolation and padded edge pixels', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'violet-atlas-padding-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const dir = path.join(root, 'test/textures');
  await mkdir(dir, { recursive: true });
  const sheet = new PNG({ width: 2, height: 4 });
  for (let i = 0; i < 8; i++) sheet.data.set([i * 30, i * 10, 0, 255], i * 4);
  await writeFile(path.join(dir, 'anim.png'), PNG.sync.write(sheet));
  await writeFile(path.join(dir, 'skin.png'), PNG.sync.write(new PNG({ width: 7, height: 43 })));
  const pack = createAssetPack({ assets: { dirs: [root] }, cache: { textureBytes: 1024 } });
  const bundle = {
    blockstates: {},
    models: {},
    textureAnimations: { 'test:anim': { frames: [{ index: 1, time: 2 }, { index: 0 }], interpolate: true } },
  };
  const ids = ['test:anim', 'test:skin'];
  const cold = await (await pack.prepareTextureAtlas(ids, bundle)).generate();
  const warm = await (await pack.prepareTextureAtlas(ids.reverse(), bundle)).generate();
  assert.deepEqual(warm, cold);
  const manifest = parseAtlasDocument(Buffer.from(JSON.stringify(cold.manifest)), cold.manifest.image);
  const image = PNG.sync.read(Buffer.from(cold.png));
  const animation = manifest.index['test:anim'].animation!;
  assert.deepEqual(animation.times, [1, 1, 1]);
  for (const [i, frame] of animation.frames.entries()) {
    const x = Math.round(frame.u0 * image.width);
    const y = Math.round(frame.v0 * image.height);
    for (const dx of [-8, 0, 1, 9])
      for (const dy of [-8, 0, 1, 9]) {
        const source = 4 - 2 * i + Number(dx > 0) + 2 * Number(dy > 0);
        const offset = ((y + dy) * image.width + x + dx) * 4;
        assert.deepEqual([...image.data.subarray(offset, offset + 4)], [source * 30, source * 10, 0, 255]);
      }
  }
});

test('atlas source limits include cached bytes without poisoning a shared texture read', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'violet-atlas-input-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const dir = path.join(root, 'test/textures');
  await mkdir(dir, { recursive: true });
  await writeFile(path.join(dir, 'cached.png'), new Uint8Array(24));
  const large = path.join(dir, 'large.png');
  await writeFile(large, '');
  await truncate(large, 32 * 1024 ** 2);
  const pack = createAssetPack({ assets: { dirs: [root] }, cache: { textureBytes: 1024 } });
  await pack.readTextureFile('test:cached');
  const atlas = pack.prepareTextureAtlas(['test:cached', 'test:large'], { blockstates: {}, models: {} });
  const direct = pack.readTextureFile('test:large');
  await assert.rejects(atlas, { code: 'RESOURCE_BUSY' });
  assert.equal((await direct)?.bytes.length, 32 * 1024 ** 2);
});

test('tiny animation frames cannot bypass the atlas work budget', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'violet-atlas-frames-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const dir = path.join(root, 'test/textures');
  await mkdir(dir, { recursive: true });
  const sheet = PNG.sync.write(new PNG({ width: 1, height: 32 }));
  const ids = Array.from({ length: 8 }, (_, index) => 'test:' + index);
  for (let i = 0; i < ids.length; i++) await writeFile(path.join(dir, i + '.png'), sheet);
  const pack = createAssetPack({ assets: { dirs: [root] }, cache: { textureBytes: 0 } });
  const prepared = await pack.prepareTextureAtlas(ids, {
    blockstates: {},
    models: {},
    textureAnimations: Object.fromEntries(ids.map((id) => [id, { interpolate: true, frametime: 128 }])),
  });
  await assert.rejects(prepared.generate(), { code: 'RESOURCE_BUSY', message: /frames/ });
});

test('static model skins follow block states independently of block entities', async (t) => {
  const root = await mkdtemp(path.join(os.tmpdir(), 'violet-block-parts-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const ns = path.join(root, 'test');
  await mkdir(path.join(ns, 'violet_map'), { recursive: true });
  await mkdir(path.join(ns, 'blockstates'));
  await writeFile(path.join(ns, 'blockstates', 'panel.json'), '{}');
  const blocks = {
    'test:panel': [{ model: 'test:fixture', texture: 'test:panel_skin' }],
    'test:unused': [{ model: 'test:unused', texture: 'test:unused_skin' }],
  };
  await writeFile(path.join(ns, 'violet_map', 'renderers.json'), JSON.stringify({ blocks }));
  const pack = createAssetPack({ assets: { dirs: [root] }, cache: { textureBytes: 0 } });
  const bundle = await pack.buildAssetBundle();
  assert.deepEqual(bundle.renderers?.blocks?.['test:panel'], blocks['test:panel']);
  const ids = collectTextureIds(bundle, {});
  assert.ok(ids.includes('test:panel_skin'));
  assert.ok(!ids.includes('test:unused_skin'));
});
