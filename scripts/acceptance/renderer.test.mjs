// Exercise the standalone build on the same WebGPU backend as map acceptance.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { listenForBrowser } from '../helpers/process.mjs';
import { createServer } from 'node:http';
import fs from 'node:fs/promises';
import path from 'node:path';
import { chromium } from 'playwright';
import sharp from 'sharp';
import { chromiumExecutablePath, webGpuTestArgs } from '../helpers/browser.mjs';

const site = new URL('../../renderer/viewer/site/', import.meta.url);
const assets = new Map([
  ['/', ['index.html', 'text/html']],
  ['/style.css', ['style.css', 'text/css']],
  ['/viewer.js', ['viewer.js', 'text/javascript']],
  ['/generated/viewer.js', ['generated/viewer.js', 'text/javascript']],
  ['/generated/viewer_bg.wasm', ['generated/viewer_bg.wasm', 'application/wasm']],
]);

test('standalone viewer presents real WebGPU frames, edits and restores a building', { timeout: 60000 }, async (t) => {
  const files = new Map();
  for (const [name, [file, mime]] of assets) files.set(name, { mime, body: await fs.readFile(new URL(file, site)) });
  const http = createServer((req, res) => {
    const file = files.get(req.url);
    if (!file) return res.writeHead(404).end();
    res.writeHead(200, { 'content-type': file.mime }).end(file.body);
  });
  await listenForBrowser(http);
  t.after(() => http.close());
  const browser = await chromium.launch({
    headless: true,
    executablePath: chromiumExecutablePath(),
    args: webGpuTestArgs(),
  });
  t.after(() => browser.close());
  const page = await browser.newPage({ viewport: { width: 1440, height: 960 } });
  page.setDefaultTimeout(10000);
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  page.on('console', (msg) => {
    if (msg.text().includes('GPUValidationError')) errors.push(msg.text());
  });
  await page.goto('http://127.0.0.1:' + http.address().port);
  await page.waitForSelector('body[data-state=ready],body[data-state=error]');
  assert.equal(
    await page.locator('body').getAttribute('data-state'),
    'ready',
    await page.locator('#loading-detail').textContent(),
  );
  const stats = page.locator('#stats');
  const original = await stats.textContent();
  assert.match(original, /三角形/);
  async function capture() {
    const download = page.waitForEvent('download');
    await page.click('#capture');
    const raw = sharp(await (await download).path());
    const info = await raw.metadata();
    assert.deepEqual([info.width, info.height], [960, 720]);
    const { channels } = await raw.stats();
    assert.ok(channels[0].stdev > 5, 'empty frame');
    return raw.removeAlpha().raw().toBuffer();
  }
  const before = await capture();
  await page.click('#run');
  assert.equal(await page.locator('#result').getAttribute('data-kind'), 'success');
  await page.waitForFunction((old) => document.querySelector('#stats').textContent !== old, original);
  const after = await capture();
  assert.ok(!before.equals(after), 'brush had no visible effect');
  await page.click('#undo');
  await page.waitForFunction((old) => document.querySelector('#stats').textContent === old, original);
  const restored = await capture();
  assert.ok(
    before.every((v, i) => Math.abs(v - restored[i]) <= 1),
    'undo changed original pixels',
  );
  await page.click('#redo');
  await page.fill('#command', '{"mode":"sphere","center":[10000,0,0],"radius":1,"state":1}');
  await page.click('#run');
  assert.equal(await page.locator('#result').getAttribute('data-kind'), 'error');
  await page.click('#sphere');
  await page.click('#run');
  assert.equal(await page.locator('#result').getAttribute('data-kind'), 'success');
  const snapshot = process.env.VIOLET_VIEWER_SNAPSHOT;
  if (snapshot) {
    const files = ['scene.json', 'cells.bin', 'atlas.png'].map((f) => path.join(snapshot, f));
    const bad = JSON.parse(await fs.readFile(files[0], 'utf8'));
    bad.camera.eye = bad.camera.target;
    const prior = await stats.textContent();
    await page.setInputFiles(
      '#files',
      await Promise.all(
        files.map(async (file, i) => ({
          name: path.basename(file),
          mimeType: 'application/octet-stream',
          buffer: i === 0 ? Buffer.from(JSON.stringify(bad)) : await fs.readFile(file),
        })),
      ),
    );
    await page.waitForSelector('#result[data-kind=error]');
    assert.equal(await stats.textContent(), prior);
    assert.ok(await page.isEnabled('#undo'));
    await page.setInputFiles('#files', files);
    await page.waitForSelector('#sample:visible');
    await capture();
    assert.notEqual(await stats.textContent(), original);
    if (process.env.VIOLET_VIEWER_SCREENSHOT) await page.screenshot({ path: process.env.VIOLET_VIEWER_SCREENSHOT });
    await page.click('#sample');
    await page.waitForFunction((old) => document.querySelector('#stats').textContent === old, original);
  }
  await page.setViewportSize({ width: 390, height: 820 });
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), true);
  assert.deepEqual(errors, []);
});
