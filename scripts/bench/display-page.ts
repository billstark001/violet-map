// pnpm exec tsx --conditions=development scripts/bench/display-page.ts --baseline <dist> --gpu low --runs 5
// One fresh Chrome per navigation. Both sites share a local server cache, warmed before measuring.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { serve } from '@hono/node-server';
import { serveStatic } from '@hono/node-server/serve-static';
import { chromium } from 'playwright';
import { extractMinecraftAssets } from '../../packages/cli/src/commands/assetArchive.js';
import { parseRegionChunkRecord, regionChunkRange } from '../../packages/core/src/region.js';
import { createApp } from '../../packages/server/src/app.js';
import { loadServerConfig } from '../../packages/server/src/configuration.js';
import { createServices } from '../../packages/server/src/services.js';
import { closeServer, serverOrigin, project } from '../acceptance/helpers/frontend.js';
import { chromiumExecutablePath } from '../helpers/browser.mjs';

const { values } = parseArgs({
  options: {
    baseline: { type: 'string' },
    gpu: { type: 'string', default: 'low' },
    runs: { type: 'string', default: '5' },
    warmups: { type: 'string', default: '1' },
  },
});
const { gpu, baseline } = values,
  runs = Number(values.runs),
  warmups = Number(values.warmups);

assert(
  ['low', 'high'].includes(gpu) &&
    Number.isSafeInteger(runs) &&
    runs > 0 &&
    Number.isSafeInteger(warmups) &&
    warmups >= 0,
);

const { VIOLET_MCA_TEST_SAVE: save, VIOLET_TEST_CLIENT_JAR: jar } = process.env;

assert(save && jar, 'Set VIOLET_MCA_TEST_SAVE and VIOLET_TEST_CLIENT_JAR');

const sites = [{ name: 'current', root: path.join(project, 'packages/web/dist') }];

if (baseline) sites.unshift({ name: 'baseline', root: path.resolve(baseline) });

for (const { root } of sites) await fs.access(path.join(root, 'index.html'));

const args = [gpu === 'high' ? '--force-high-performance-gpu' : '--force-low-power-gpu'];

if (process.platform === 'win32') args.push('--use-angle=d3d11');

const url = '/?world=surv&viewMode=perspective&x=-22&y=114&z=159&lookAtX=-66&lookAtY=81&lookAtZ=75';
const viewport = { width: 960, height: 720 };
const results = path.join(project, 'renderer/results');

await fs.mkdir(results, { recursive: true });

const out = await fs.mkdtemp(path.join(results, 'display-' + gpu + '-'));

console.log('Output', out);

const hash = (b: Uint8Array) => createHash('sha256').update(b).digest('hex');
const jarHash = hash(await fs.readFile(jar));
const assets = path.join(results, 'client-' + jarHash);
const marker = path.join(assets, 'complete');

if ((await fs.readFile(marker, 'utf8').catch(() => null)) !== jarHash) {
  await extractMinecraftAssets(jar, assets);
  await fs.writeFile(marker, jarHash);
}

// Rebuild the two headers and copy only the selected 4x4 full-height columns.
async function subset(root: string, kind: string) {
  const file = path.join('dimensions/minecraft/overworld', kind, 'r.-1.0.mca');
  const source = await fs.open(path.join(root, file), 'r');
  try {
    async function read(start: number, length: number) {
      const bytes = Buffer.alloc(length);
      assert.equal((await source.read(bytes, 0, length, start)).bytesRead, length);
      return bytes;
    }
    const header = await read(0, 8192),
      target = Buffer.alloc(8192),
      blocks = [target];
    let next = 2;
    for (let z = 3; z <= 6; z++)
      for (let x = -6; x <= -3; x++) {
        const i = 4 * ((x & 31) + 32 * z),
          range = regionChunkRange(header, x & 31, z);
        if (!range) {
          assert.equal(kind, 'entities', 'Missing terrain column ' + x + ',' + z);
          continue;
        }
        const bytes = await read(range.start, range.length);
        assert(parseRegionChunkRecord(bytes, range.length));
        target.writeUInt32BE(next * 256 + range.length / 4096, i);
        header.copy(target, 4096 + i, 4096 + i, 4100 + i);
        blocks.push(bytes);
        next += range.length / 4096;
      }
    const dst = path.join(out, 'worlds/surv', file),
      data = Buffer.concat(blocks);
    await fs.mkdir(path.dirname(dst), { recursive: true });
    await fs.writeFile(dst, data);
    return { columns: blocks.length - 1, sha256: hash(data) };
  } finally {
    await source.close();
  }
}

const mca = { region: await subset(save, 'region'), entities: await subset(save, 'entities') };
const config = loadServerConfig({
  cwd: out,
  env: {
    DEPLOYMENT_PROFILE: 'public',
    MC_VERSION: '26.1.2',
    DATA_DIR: out,
    WORLDS_DIR: path.join(out, 'worlds'),
    ASSETS_DIRS: path.join(assets, 'assets'),
  },
});
const services = await createServices(config);
const servers = sites.map(({ name, root }) => {
  const app = createApp(config, services);
  app.get('*', serveStatic({ root }));
  return { name, server: serve({ hostname: '127.0.0.1', port: 0, fetch: app.fetch }) };
});

type Probe = { canvasMs?: number; firstFullMs?: number; readyMs?: number; presentedMs?: number; adapter?: string };

declare global {
  interface Window {
    terrainProbe: Probe;
  }
}

function observe() {
  const state: Probe = (window.terrainProbe = {});
  // Record the actual adapter without creating a separate GPU context.
  if (navigator.gpu) {
    const request = navigator.gpu.requestAdapter.bind(navigator.gpu);
    navigator.gpu.requestAdapter = async (options) => {
      const adapter = await request(options),
        i = adapter?.info;
      if (i) state.adapter = [i.vendor, i.architecture, i.device, i.description].join(' ').trim();
      return adapter;
    };
  }
  const complete = () => {
    const text = document.body?.textContent ?? '';
    return (
      text.includes('Full 16/16') &&
      text.includes('Queue H0 F0 M0') &&
      text.includes('active 0') &&
      text.includes('Cache wait 0, retry 0, errors 0')
    );
  };
  let pending = false;
  const observer = new MutationObserver(() => {
    if (!state.canvasMs && document.querySelector('#viewport canvas')) state.canvasMs = performance.now();
    const badge = document.querySelector('[data-color=jade]')?.textContent ?? '';
    if (/Full [1-9]/.test(badge)) state.firstFullMs ??= performance.now();
    if (pending || badge !== 'Full 16/16') return;
    state.readyMs ??= performance.now();
    if (!complete()) return;
    pending = true;
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        pending = false;
        if (!complete()) return;
        state.presentedMs = performance.now();
        observer.disconnect();
      }),
    );
  });
  observer.observe(document, { childList: true, subtree: true, characterData: true });
}

const samples: (Probe & { name: string; round: number; valid: boolean })[] = [];

async function measure({ name, server }: (typeof servers)[number], round: number) {
  const browser = await chromium.launch({ executablePath: chromiumExecutablePath(), headless: true, args });
  try {
    const page = await browser.newPage({ locale: 'en-US', viewport, deviceScaleFactor: 1 });
    const errors: string[] = [],
      warnings: string[] = [];
    page.on('pageerror', (e) => errors.push(String(e)));
    page.on('console', (m) => {
      if (m.type() === 'error') errors.push(m.text());
      if (m.type() === 'warning' && warnings.length < 12) warnings.push(m.text());
    });
    page.on('response', (r) => {
      if (r.status() >= 400) errors.push(r.status() + ' ' + r.url());
    });
    await page.addInitScript('globalThis.__name = fn => fn');
    await page.addInitScript(observe);
    await page.goto((await serverOrigin(server)) + url, { waitUntil: 'commit' });
    await page
      .waitForFunction(
        () => window.terrainProbe.presentedMs || document.querySelector('[role=alert]')?.textContent,
        null,
        { timeout: 90000 },
      )
      .catch((e) => errors.push(String(e)));
    const probe = await page.evaluate(() => ({ ...window.terrainProbe, ui: document.body.innerText }));
    const cdp = await browser.newBrowserCDPSession();
    const { gpu: info } = await cdp.send('SystemInfo.getInfo');
    const glRenderer = (info.auxAttributes as { glRenderer?: string })?.glRenderer;
    const screenshot = name + '-' + round + '.png';
    await page.screenshot({ path: path.join(out, screenshot) });
    const valid = Boolean(probe.presentedMs && !errors.length);
    const sample = {
      name,
      round,
      valid,
      chrome: browser.version(),
      glRenderer,
      ...probe,
      screenshot,
      errors,
      warnings,
    };
    samples.push(sample);
    console.log(name, round, probe.adapter ?? glRenderer, probe.presentedMs);
    assert(valid, JSON.stringify(sample));
  } finally {
    await browser.close();
  }
}

try {
  for (let round = 1 - warmups; round <= runs; round++) {
    for (const site of round % 2 ? servers : [...servers].reverse()) await measure(site, round);
  }
} finally {
  await Promise.all(servers.map(({ server }) => closeServer(server)));
  await services.close();
  const summary = sites.map(({ name }) => {
    const times = samples
        .filter((s) => s.name === name && s.round > 0 && s.valid)
        .map((s) => s.presentedMs!)
        .sort((a, b) => a - b),
      n = times.length;
    return { name, n, min: times[0], p50: n ? (times[(n - 1) >> 1] + times[n >> 1]) / 2 : null, max: times[n - 1] };
  });
  const report = {
    gpu,
    args,
    runs,
    warmups,
    url,
    viewport,
    mca,
    jarHash,
    timing:
      'Navigation to Full 16/16, queue, active, retries and errors zero, then two RAF callbacks. UI reports throttled. No GPU fence. Warmups have round <= 0.',
    summary,
    samples,
  };
  await fs.writeFile(path.join(out, 'samples.json'), JSON.stringify(report, null, 2));
  console.table(summary);
}
