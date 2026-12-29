import { execute, stopProcess, waitForProcessOutput } from '../helpers/process.mjs';
import { launchTestBrowser } from '../helpers/browser.mjs';
import assert from 'node:assert/strict';
import { test } from 'node:test';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn } from 'node:child_process';
import type {} from '../../packages/web/test/transparency-browser';

const project = fileURLToPath(new URL('../../', import.meta.url));

function near(actual: number[], expected: number[], tolerance = 2) {
  assert.equal(actual.length, expected.length);
  actual.forEach((value, i) =>
    assert.ok(Math.abs(value - expected[i]) <= tolerance, `channel ${i}: ${actual} vs ${expected}`),
  );
}

test(
  'depth-binned WebGPU: synthetic voxel world, order invariance, alpha, materials and ownership',
  { timeout: 180_000 },
  async (t) => {
    const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-transparency-'));
    t.after(() => fs.rm(root, { recursive: true, force: true }));
    const output = path.join(project, 'LOCAL_render_acceptance/transparency');
    await fs.mkdir(output, { recursive: true });
    await execute(
      'pnpm',
      [
        '--filter',
        '@violet-map/web',
        'exec',
        'vite',
        'build',
        '--config',
        'vite.acceptance.config.ts',
        '--outDir',
        root,
      ],
      { cwd: project, timeout: 60000, maxBuffer: 4 * 1024 ** 2 },
    );
    await fs.copyFile(path.join(project, 'scripts/serve-static.mjs'), path.join(root, 'serve.mjs'));
    const server = spawn(process.execPath, [path.join(root, 'serve.mjs'), '0', 'http://127.0.0.1:1/'], {
      env: { ...process.env, PORT: '0', STATIC_BASE_PATH: '/', API_BASE_URL: undefined },
      stdio: ['ignore', 'pipe', 'pipe', 'ipc'],
    });
    t.after(() => stopProcess(server));
    const marker = await waitForProcessOutput(server, /Static Violet Map on :(\d+)(?=\/|\s)/, 'transparency fixture');
    const url = `http://127.0.0.1:${marker[1]}/test/transparency-browser.html`;
    const browser = await launchTestBrowser({ webgpu: true });
    t.after(() => browser.close());
    const page = await browser.newPage({ viewport: { width: 960, height: 720 }, deviceScaleFactor: 1 });
    await page.addInitScript('globalThis.__name = fn => fn');
    const errors: string[] = [];
    page.on('pageerror', (error) => errors.push(error.message));
    page.on('console', (message) => {
      const text = message.text();
      if (
        message.type() === 'error' ||
        (message.type() === 'warning' && /Error while parsing WGSL|\[Invalid |While validating /i.test(text))
      )
        errors.push(text);
    });
    await page.goto(url);
    await page.waitForFunction(() => !!window.transparencyHarness || !!window.transparencyError);
    assert.equal(await page.evaluate(() => window.transparencyError), undefined);
    const light = await page.evaluate(() => window.transparencyHarness.environment());
    near(light.cave, [24, 24, 24, 255]);
    near(light.nether, [96, 80, 66, 255]);
    near(light.halfFog, [48, 40, 161, 255]);
    near(light.distanceFog, [0, 0, 255, 255]);
    near(light.midnight, [71, 71, 129, 255]);
    const results = [];
    for (const projection of ['orthographic', 'perspective'] as const) {
      for (const kind of ['single', 'layers', 'crossing', 'occluded', 'foreground', 'special'] as const) {
        const result = await page.evaluate(
          ({ kind, projection }) => window.transparencyHarness.setup(kind, projection),
          { kind, projection },
        );
        if (kind === 'single') near(result.center, [128, 0, 0, 255]);
        if (kind === 'layers') near(result.center, [128, 0, 64, 255]);
        if (kind === 'occluded') near(result.center, [0, 255, 0, 255]);
        if (kind === 'foreground') near(result.center, [64, 128, 32, 255]);
        if (kind === 'special') near(result.center, [128, 0, 0, 255]);
        assert.equal(result.status.bins, 16);
        assert.equal(result.status.contextLost, false);
        if (kind === 'crossing') {
          assert.ok(result.left[0] > result.left[2] + 40);
          assert.ok(result.right[2] > result.right[0] + 40);
          await page.screenshot({ path: path.join(output, `crossing-${projection}.png`) });
        }
        const order = await page.evaluate(() => window.transparencyHarness.reorder());
        assert.ok(
          order.maxDifference <= 1,
          `${kind}/${projection}: reordering uploads and triangles affected the image`,
        );
        if (result.status.transparentDraws > 1) assert.notDeepEqual(order.beforeOrder, order.afterOrder);
        results.push({ kind, projection, ...result, order });
      }
    }
    const edges = await page.evaluate(() => window.transparencyHarness.edges());
    near(edges.opaque, [0, 255, 0, 255]);
    near(edges.hidden, [0, 0, 128, 255]);
    near(edges.dynamic, [128, 0, 64, 255]);
    const coveredRange = await page.evaluate(() => window.transparencyHarness.coveredRange());
    near(coveredRange, [128, 128, 0, 255]);
    const textured = await page.evaluate(() => window.transparencyHarness.textured());
    near(textured.alpha.left, [0, 0, 0, 255]);
    near(textured.alpha.right, [128, 0, 0, 255]);
    near(textured.cutout.left, [0, 0, 128, 255]);
    near(textured.cutout.right, [0, 255, 0, 255]);
    const glb = await page.evaluate(() => window.transparencyHarness.glb());
    near(glb.layered, [128, 0, 64, 255]);
    assert.ok(glb.center[0] > 110 && glb.center[0] < 140);
    assert.equal(glb.status.transparentDraws, 1);
    const empty = await page.evaluate(() => window.transparencyHarness.empty());
    assert.deepEqual(empty.memory, glb.before, 'GLB resources remained after release');
    near(empty.center, [0, 0, 0, 255]);
    const invalid = await page.evaluate(() => window.transparencyHarness.invalidUpload());
    assert.match(invalid.error, /inconsistent mesh attributes/);
    assert.match(invalid.quads, /invalid terrain indices/);
    assert.match(invalid.triangle, /invalid terrain indices/);
    near(invalid.center, [51, 102, 153, 255], 1);
    assert.equal(invalid.maxDifference, 0);
    assert.deepEqual(invalid.before, invalid.after);
    const lod = await page.evaluate(() => window.transparencyHarness.lod());
    near(lod, [16, 128, 224, 255], 1);
    const worlds = [];
    for (const projection of ['perspective', 'orthographic'] as const) {
      const world = await page.evaluate((projection) => window.transparencyHarness.world(projection), projection);
      assert.equal(world.chunks, 4);
      assert.ok(world.blocks > 1800 && world.triangles > 2000);
      assert.ok(world.nonBlack > 20_000, 'the synthetic world must cover the frame');
      assert.ok(world.status.transparentDraws >= 6, JSON.stringify(world.status));
      const order = await page.evaluate(() => window.transparencyHarness.reorder());
      assert.ok(order.maxDifference <= 2 && order.changed < 100, `voxel ${projection}: ${JSON.stringify(order)}`);
      assert.notDeepEqual(order.beforeOrder, order.afterOrder);
      await page.screenshot({ path: path.join(output, `world-${projection}.png`) });
      const benchmark = await page.evaluate(() => window.transparencyHarness.benchmark());
      worlds.push({ projection, ...world, order, benchmark });
    }
    const nativeResolution = await page.evaluate(() => window.transparencyHarness.resize(2560, 1080));
    assert.deepEqual(
      [nativeResolution.width, nativeResolution.height],
      [2560, 1080],
      'original render resolution was reduced',
    );
    const large = await page.evaluate(() => window.transparencyHarness.resize(3840, 2160));
    assert.ok(large.width * large.height <= 3_145_728);
    assert.equal(large.bufferBytes, large.width * large.height * (large.atomicBounds ? 60 : 64));
    const small = await page.evaluate(() => window.transparencyHarness.resize(320, 240));
    assert.deepEqual([small.width, small.height], [320, 240]);
    const lifetimes = [];
    for (let i = 0; i < 3; i++) {
      await page.evaluate(() => window.transparencyHarness.world());
      await page.evaluate(() => window.transparencyHarness.setup('single'));
      lifetimes.push(await page.evaluate(() => window.transparencyHarness.memory()));
    }
    assert.deepEqual(lifetimes.at(-1), lifetimes[0]);
    assert.equal(lifetimes[0].residentBatches, 1);
    const culling = await page.evaluate(() => window.transparencyHarness.culling());
    for (const [i, frame] of culling.entries()) {
      near(frame.center, i === 1 ? [128, 0, 0, 255] : [0, 128, 0, 255]);
      assert.equal(frame.maxDifference, 0, 'automatic culling disagrees with explicit visibility');
      assert.equal(frame.status.residentBatches, 64);
      assert.equal(frame.status.batches, 1);
      assert.equal(frame.status.transparentDraws, 1);
    }
    const topMap = await page.evaluate(() => {
      const harness = window.transparencyHarness;
      harness.setup('single');
      // The logical batch count drops even if the WebGPU allocation lives
      // until GC. Observe eviction before the device itself is torn down.
      const destroyBuffer = GPUBuffer.prototype.destroy;
      const destroyTexture = GPUTexture.prototype.destroy;
      let buffers = 0;
      let images = 0;
      GPUBuffer.prototype.destroy = function () {
        if (this.label === 'map geometry') buffers++;
        destroyBuffer.call(this);
      };
      GPUTexture.prototype.destroy = function () {
        if (this.label === 'map image') images++;
        destroyTexture.call(this);
      };
      try {
        harness.empty();
        const customBuffers = buffers;
        harness.lod();
        const reused = harness.lod();
        const quadBuffers = buffers - customBuffers;
        return { ...harness.topMapOwnership(), customBuffers, quadBuffers, reused, images };
      } finally {
        GPUBuffer.prototype.destroy = destroyBuffer;
        GPUTexture.prototype.destroy = destroyTexture;
      }
    });
    assert.equal(topMap.customBuffers, 2, 'a custom mesh owns its vertex and index buffers');
    assert.equal(topMap.quadBuffers, 2, 'two quad meshes must keep their shared index buffer alive');
    near(topMap.reused, lod, 0);
    assert.equal(topMap.images, topMap.cycles.length, 'each tile owns one image across all LOD changes');
    for (const cycle of topMap.cycles) {
      for (const frame of cycle.frames) {
        assert.ok(
          frame.center[1] > frame.center[0] * 2 && frame.center[1] > frame.center[2],
          'Top Map terrain disappeared',
        );
        near(frame.center, cycle.frames[0].center, 0);
        assert.equal(frame.memory.residentBatches, topMap.before.residentBatches + (frame.step === 2 ? 64 : 1));
        assert.equal(frame.memory.textures, topMap.before.textures + 1);
      }
      near(cycle.hidden, [0, 0, 0, 255], 0);
      near(cycle.restored, cycle.frames[0].center, 0);
      assert.deepEqual(cycle.after, topMap.before, 'Top Map retained GPU resources after disposal');
    }
    const sky = await page.evaluate(() => window.transparencyHarness.sky());
    assert.deepEqual(sky.names, { sun: 'sun', moon: 'atlas' });
    near(sky.day, [255, 0, 0, 255]);
    near(sky.night, [0, 204, 0, 255]);
    near(sky.hidden, [0, 0, 0, 255]);
    const negative = await page.evaluate(() => window.transparencyHarness.negativeDepth());
    near(negative, [128, 0, 64, 255]);
    // Exercise the storage-atomic path even on adapters with float blending.
    const atomic = await page.evaluate(() => window.transparencyHarness.reopenAtomic());
    assert.equal(atomic.reason, 'destroyed');
    assert.equal(atomic.lost, true);
    assert.match(atomic.error, /device lost/i);
    assert.equal(atomic.restored.status.atomicBounds, true);
    assert.equal(atomic.restored.status.contextLost, false);
    near(atomic.restored.center, atomic.original.center, 1);
    near(await page.evaluate(() => window.transparencyHarness.negativeDepth()), negative, 1);
    near(await page.evaluate(() => window.transparencyHarness.coveredRange()), [128, 128, 0, 255]);
    const disposed = await page.evaluate(() => window.transparencyHarness.dispose());
    assert.equal(disposed.before.residentBatches, 0);
    assert.equal(disposed.before.textures, 1);
    assert.equal(disposed.released, true);
    assert.deepEqual(errors, []);
    const unsupported = await browser.newPage();
    await unsupported.addInitScript(() => {
      Object.defineProperty(navigator, 'gpu', { value: undefined });
    });
    await unsupported.goto(url);
    await unsupported.waitForFunction(() => !!window.transparencyError || !!window.transparencyHarness);
    assert.match((await unsupported.evaluate(() => window.transparencyError)) ?? '', /WebGPU is unavailable/);
    await fs.writeFile(
      path.join(output, 'results.json'),
      JSON.stringify(
        {
          capturedAt: new Date().toISOString(),
          browser: browser.version(),
          results,
          edges,
          coveredRange,
          textured,
          glb,
          empty,
          invalid,
          lod,
          worlds,
          large,
          small,
          lifetimes,
          sky,
          negative,
          culling,
          atomic,
          topMap,
          disposed,
          errors,
        },
        null,
        2,
      ),
    );
  },
);
