import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import http from 'node:http';
import { listenForBrowser } from '../helpers/process.mjs';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { createRequire } from 'node:module';
import { pathToFileURL } from 'node:url';
import { chromium } from 'playwright';
import sharp from 'sharp';
import { chromiumExecutablePath } from '../helpers/browser.mjs';
import { getRegionChunkRecord } from '../../packages/core/dist/region.js';

const { values } = parseArgs({
  options: {
    dimension: { type: 'string' },
    fixture: { type: 'string' },
    region: { type: 'string' },
    baseline: { type: 'string' },
    'baseline-worker': { type: 'boolean' },
    vendor: { type: 'string' },
    cold: { type: 'boolean' },
    high: { type: 'boolean' },
    atomic: { type: 'boolean' },
    mipmaps: { type: 'boolean' },
    turns: { type: 'string', default: '9' },
    runs: { type: 'string', default: '7' },
    out: { type: 'string', default: 'renderer/results/browser' },
  },
});
const { dimension, fixture, out } = values;

assert(dimension && fixture, 'provide --dimension <directory containing region/> --fixture <native --prepare output>');

assert(!values['baseline-worker'] || values.baseline, '--baseline-worker requires --baseline <checkout>');

const runs = Number(values.runs);
const turns = Number(values.turns);

assert(Number.isInteger(turns) && turns >= 1);

assert(Number.isInteger(runs) && runs >= 1);

await fs.mkdir(out, { recursive: true });

const web = path.resolve('packages/web');
const vite = createRequire(path.join(web, 'package.json')).resolve('vite');
const { build } = await import(pathToFileURL(vite));
const files = new Map();

const serve = (key, type, body) => files.set(key, { type, body });

serve('/favicon.ico', 'image/x-icon', '');

serve('/', 'text/html', '<!doctype html><title>Renderer benchmark</title>');

// Production worker URLs are content-hashed, with absolute /assets/ WASM
// references. Never silently replace another checkout's bytes at the same URL.
async function productionWorker(root) {
  const assets = path.join(root, 'dist/assets');
  const names = await fs.readdir(assets);
  const worker = names.find((n) => /^meshWorker-.*\.js$/.test(n));
  assert(worker, 'build @violet-map/web before benchmarking ' + root);
  for (const name of names.filter((n) => n === worker || n.endsWith('.wasm'))) {
    const url = '/assets/' + name;
    const body = await fs.readFile(path.join(assets, name));
    if (files.has(url)) assert(files.get(url).body.equals(body), 'conflicting worker asset: ' + url);
    else serve(url, name.endsWith('.wasm') ? 'application/wasm' : 'text/javascript', body);
  }
  return '/assets/' + worker;
}

// Both entries use the same app build. Vite library mode would inline the
// baseline WASM, moving its transfer outside the measured interval.
async function variant(root, base, sharedWorker) {
  const bundle = await build({
    root,
    base,
    configFile: false,
    logLevel: 'error',
    build: {
      target: 'esnext',
      write: false,
      assetsInlineLimit: 0,
      rolldownOptions: {
        input: path.join(root, 'test/renderer-bench.js'),
        preserveEntrySignatures: 'strict',
        output: { entryFileNames: 'bench.js' },
      },
    },
  });
  let displayWasm;
  for (const file of [bundle].flat()[0].output) {
    const url = base + file.fileName;
    if (file.type === 'chunk') serve(url, 'text/javascript', file.code);
    else if (file.fileName.endsWith('.wasm')) {
      const production = await fs.readFile(path.join(root, 'dist', file.fileName));
      assert(production.equals(file.source), 'display WASM differs from production: ' + root);
      serve(url, 'application/wasm', file.source);
      displayWasm = url;
    }
  }
  return { entry: base + 'bench.js', displayWasm, worker: sharedWorker ?? (await productionWorker(root)) };
}

const variants = { webgpu: await variant(web, '/webgpu/') };

assert(variants.webgpu.displayWasm, 'missing WebGPU display WASM');

if (values.baseline)
  variants.baseline = await variant(
    path.resolve(values.baseline, 'packages/web'),
    '/baseline/',
    values['baseline-worker'] ? undefined : variants.webgpu.worker,
  );

const doc = JSON.parse(await fs.readFile(path.join(fixture, 'scene.json'), 'utf8'));
const { bundle: models, atlas, blockInfo, textureHasAlpha } = doc;
const { origin, size, camera } = values.region ? JSON.parse(await fs.readFile(values.region, 'utf8')) : doc;

for (let i = 0; i < 3; i++)
  assert(origin[i] >= doc.origin[i] && origin[i] + size[i] <= doc.origin[i] + doc.size[i], 'view outside snapshot');

const png = await fs.readFile(path.join(fixture, 'atlas.png'));

serve('/atlas', 'image/png', png);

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

serve('/input', 'application/json', JSON.stringify({ columns, init, camera, origin, size }));

const server = http.createServer((req, res) => {
  const file = files.get(req.url);
  if (!file) return res.writeHead(404).end();
  res.writeHead(200, { 'Content-Type': file.type, 'Cache-Control': 'no-store' }).end(file.body);
});

await listenForBrowser(server);

const url = 'http://127.0.0.1:' + server.address().port;
const results = [];
let browser;

try {
  const launch = () =>
    chromium.launch({
      headless: true,
      executablePath: chromiumExecutablePath(),
      args: [
        ...(process.platform === 'win32' ? ['--use-angle=d3d11'] : []),
        ...(values.high ? ['--force-high-performance-gpu'] : []),
      ],
    });
  browser = await launch();
  console.log('Chrome', browser.version(), columns.length, 'columns');
  for (let i = 0; i < runs; i++) {
    const order = Object.keys(variants);
    if (i % 2) order.reverse();
    for (const name of order) {
      const { worker, entry, displayWasm } = variants[name];
      if (values.cold && results.length) {
        await browser.close();
        browser = await launch();
      }
      const page = await browser.newPage();
      const errors = [];
      page.on('pageerror', (e) => {
        console.error(e.message);
        errors.push(e.message);
      });
      if (displayWasm)
        await page.addInitScript(() => {
          const original = GPUAdapter.prototype.requestDevice;
          GPUAdapter.prototype.requestDevice = async function (...args) {
            window.actualAdapter = {
              vendor: this.info.vendor,
              architecture: this.info.architecture,
              device: this.info.device,
              description: this.info.description,
            };
            const device = await original.apply(this, args);
            device.addEventListener('uncapturederror', (e) => console.error(e.error.message));
            return device;
          };
        });
      page.on('console', (m) => {
        if (m.type() === 'error') {
          console.error(m.text().slice(0, 500));
          errors.push(m.text().slice(0, 500));
        }
      });
      await page.goto(url);
      const { screenshots, ...data } = await page.evaluate(
        async ([worker, capture, turns, high, atomic, mipmaps, entry]) => {
          const { run } = await import(entry);
          return Promise.race([
            run(worker, capture, turns, high, atomic, mipmaps),
            new Promise((_, reject) => setTimeout(() => reject(Error('renderer timeout')), 30000)),
          ]);
        },
        [worker, i === 0, turns, !!values.high, !!values.atomic, !!values.mipmaps, entry],
      );
      if (i === 0) assert.equal(screenshots.length, 4, 'missing comparison frames');
      for (const [index, png] of screenshots.entries())
        await fs.writeFile(path.join(out, name + index + '.png'), Buffer.from(png, 'base64'));
      data.adapter = await page.evaluate(() => window.actualAdapter);
      await page.close();
      assert.deepEqual(errors, [], 'GPU or page failure');
      if (displayWasm) {
        assert.ok(data.adapter, 'missing WebGPU adapter for ' + name);
        if (results.length) assert.deepEqual(data.adapter, results[0].adapter, 'WebGPU adapter changed');
        assert.ok(data.status.triangles > 0, 'empty frame for ' + name);
      }
      if (values.vendor)
        assert.ok(
          (data.adapter?.vendor || data.gpu).toLowerCase().includes(values.vendor.toLowerCase()),
          'unexpected adapter: ' + JSON.stringify(data.adapter ?? data.gpu),
        );
      results.push({ name, round: i, ...data });
      console.log(name, i, Math.round(data.times.first), 'ms', data.meshBytes, 'bytes');
    }
  }
  const median = (xs) => {
    const sorted = xs.slice().sort((a, b) => a - b);
    const m = (xs.length - 1) / 2;
    return +((sorted[Math.floor(m)] + sorted[Math.ceil(m)]) / 2).toFixed(2);
  };
  for (const name of Object.keys(variants)) {
    const rows = results.filter((r) => r.name === name);
    const times = Object.fromEntries(Object.keys(rows[0].times).map((k) => [k, median(rows.map((r) => r.times[k]))]));
    for (const k of ['angles', 'submit', 'edits']) if (rows[0][k]) times[k] = median(rows.flatMap((r) => r[k]));
    times.lod = median(rows.map((r) => r.lod.reduce((a, b) => a + b, 0)));
    console.log(name, rows[0].adapter ?? rows[0].gpu, times);
  }
  const differences = [];
  if (values.baseline)
    for (let i = 0; i < 4; i++) {
      const [a, b] = await Promise.all(
        Object.keys(variants)
          .map((name) => path.join(out, name + i + '.png'))
          .map((file) => sharp(file).removeAlpha().raw().toBuffer()),
      );
      assert.equal(a.length, b.length, 'comparison frame sizes differ');
      for (const frame of [a, b])
        assert(
          frame.some((v, j) => v !== frame[j % 3]),
          'uniform comparison frame ' + i,
        );
      let sum = 0,
        different = 0,
        maxDelta = 0,
        large = 0;
      for (let j = 0; j < a.length; j += 3) {
        const diffs = [0, 1, 2].map((c) => Math.abs(a[j + c] - b[j + c]));
        const max = Math.max(...diffs);
        maxDelta = Math.max(maxDelta, max);
        sum += diffs[0] + diffs[1] + diffs[2];
        if (max) different++;
        if (max > 8) large++;
      }
      differences.push({ different, large, maxDelta, mae: sum / a.length });
    }
  console.log(differences);

  await fs.writeFile(
    path.join(out, 'timings.json'),
    JSON.stringify(
      {
        chrome: browser.version(),
        coldBrowser: !!values.cold,
        baselineWorker: !!values['baseline-worker'],
        variants,
        mipmaps: !!values.mipmaps,
        origin,
        size,
        results,
        differences,
      },
      null,
      2,
    ) + '\n',
  );
  if (values.baseline) {
    for (const key of ['full', 'lod1', 'lod2', 'lod4', 'lod8'])
      assert.match(results[0].checks[key], /^[0-9a-f]{64}$/, 'missing mesh digest: ' + key);
    assert.deepEqual(results[0].checks, results[1].checks, 'full-detail or LOD mesh changed');
    console.log('Verified full mesh and LOD equivalence');
  }
} finally {
  await browser?.close();
  server.close();
}
