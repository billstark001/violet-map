// Repeat a short, warm-cache round trip at the supplied viewer URL. All
// probes are local to the test page. Use a normal build for frame comparisons.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { launchTestBrowser } from '../helpers/browser.mjs';

const { values } = parseArgs({
  options: {
    url: { type: 'string', default: process.env.VIOLET_MAP_BENCH_URL },
    runs: { type: 'string', default: '5' },
    out: { type: 'string', default: 'LOCAL_flight' },
    profile: { type: 'boolean' },
    cpu: { type: 'boolean' },
  },
});

assert.ok(values.url, 'Pass a viewer URL including the world and camera pose with --url');

const url = new URL(values.url);
const runs = Number(values.runs);

assert.ok(
  url.searchParams.has('world') && ['x', 'y', 'z'].every((k) => url.searchParams.has(k)),
  'Include world, x, y and z in --url',
);

assert.ok(Number.isInteger(runs) && runs >= 1 && runs <= 100, '--runs must be 1..100');

for (const [key, value] of Object.entries({ diagnosticDetail: 'detailed', frameRate: 'native', idleThrottle: 'false' }))
  url.searchParams.set(key, value);

const out = path.resolve(values.out);

await fs.mkdir(out, { recursive: true });

const save = (file, data) => fs.writeFile(path.join(out, file), JSON.stringify(data));

const quantile = (xs, p) => [...xs].sort((a, b) => a - b)[Math.ceil(xs.length * p) - 1];

const browser = await launchTestBrowser({ webgpu: true });

async function capture(page) {
  const download = page.waitForEvent('download', { timeout: 10000 });
  await page.evaluate(() => {
    const button = [...document.querySelectorAll('button')].find((b) => b.textContent === 'Download snapshot');
    if (!button || button.disabled) throw new Error('No viewer diagnostic provider');
    button.click();
  });
  return JSON.parse(await fs.readFile(await (await download).path(), 'utf8'));
}

// Save the last snapshot even if missing dependencies prevent convergence.
async function settled(page, label) {
  const deadline = Date.now() + 45000;
  let last;
  do {
    last = await capture(page);
    const { stats, workers, terrain } = last.chunkRuntime;
    assert.ok(terrain, 'Flight benchmark requires terrain diagnostics');
    if (
      stats.fullRendered &&
      !terrain.fullGaps.length &&
      ![
        stats.errorChunks,
        stats.retryingChunks,
        stats.hashQueued,
        stats.fetchQueued,
        stats.meshQueued,
        workers.activeMeshTasks,
        workers.cacheLookups,
        workers.waitingMeshes,
        workers.checking,
        workers.fetching,
        last.topMap.coverage?.waiting,
      ].some(Boolean)
    ) {
      await save(label + '.json', last);
      return last;
    }
    await page.waitForTimeout(500);
  } while (Date.now() < deadline);
  await save(label + '-stalled.json', last);
  throw new Error('Terrain did not settle. See ' + label + '-stalled.json');
}

async function fly(page, tag) {
  const cpu = values.cpu ? await page.context().newCDPSession(page) : null;
  if (cpu) {
    await cpu.send('Profiler.enable');
    await cpu.send('Profiler.start');
  }
  const movement = await page.evaluate(async (profile) => {
    const key = (code, on) =>
      document.dispatchEvent(
        new KeyboardEvent(on ? 'keydown' : 'keyup', { code, key: code.slice(-1).toLowerCase(), bubbles: true }),
      );
    const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
    const probe = window.__violetMapProfile;
    if (profile && !probe) throw new Error('Build the viewer with vite build --mode profile first');
    if (profile) probe.start();
    const times = [];
    const canvas = GPUCanvasContext.prototype;
    const acquire = canvas.getCurrentTexture;
    canvas.getCurrentTexture = function () {
      times.push(performance.now());
      return acquire.call(this);
    };
    try {
      key('KeyR', true);
      key('KeyW', true);
      await delay(1400);
      key('KeyW', false);
      key('KeyS', true);
      await delay(900);
    } finally {
      key('KeyS', false);
      key('KeyR', false);
      canvas.getCurrentTexture = acquire;
    }
    const stop = performance.now();
    // Include refinement holds and any post-flight uploads in the trace,
    // while keeping them out of the interval distribution.
    await delay(2000);
    return { times, stop, trace: profile ? probe.stop() : undefined };
  }, !!values.profile);
  if (cpu) {
    const { profile } = await cpu.send('Profiler.stop');
    await save(tag + '.cpuprofile', profile);
    await cpu.detach();
  }
  await save(tag + '-timing.json', movement);
  const { times, stop, trace } = movement;
  assert.ok(times.length > 1, 'Too few WebGPU frames');
  const dt = times.slice(1).map((v, i) => v - times[i]);
  const end = await settled(page, tag + '-end');
  const delays = trace?.spans.filter((s) => s.name === 'install' && s.start >= stop);
  const lastMs = (events) => {
    if (!events) return;
    const last = events.at(-1);
    return last ? last.start + last.ms - stop : 0;
  };
  return {
    tag,
    frames: times.length,
    p50: quantile(dt, 0.5),
    p95: quantile(dt, 0.95),
    max: Math.max(...dt),
    over33: dt.filter((x) => x > 33).length,
    position: end.camera.pos,
    postFlightInstalls: delays?.length,
    dropped: trace?.dropped,
    lastFullMs: lastMs(delays?.filter((s) => s.step === 1)),
    lastDowngradeMs: lastMs(delays?.filter((s) => s.previous > 0 && s.step > s.previous)),
    lastInstallMs: lastMs(delays),
  };
}

try {
  const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.addInitScript(() => {
    localStorage.setItem('violet-map:language', 'en');
    for (const key of ['panel-collapsed', 'diagnostic-panel-collapsed'])
      localStorage.setItem('violet-map:' + key, 'true');
  });
  const results = [];
  for (let i = 0; i <= runs; i++) {
    const tag = i ? 'flight-' + i : 'prime';
    await page.goto(url.href);
    await page.waitForFunction(
      () =>
        Array.from(document.querySelectorAll('section[aria-label="Diagnostics"] span')).some((e) =>
          /Full [1-9]/.test(e.textContent),
        ) &&
        Array.from(document.querySelectorAll('button')).some(
          (b) => b.textContent === 'Download snapshot' && !b.disabled,
        ),
      null,
      { timeout: 60000 },
    );
    await settled(page, tag + '-start');
    if (!i) continue;
    await page.waitForTimeout(500);
    const row = await fly(page, tag);
    console.log(row);
    results.push(row);
    await save('summary.json', { results, errors });
    assert.deepEqual(errors, []);
  }
} finally {
  await browser.close();
}
