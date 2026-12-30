import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { launchTestBrowser } from '../helpers/browser.mjs';

// Supply two viewer URLs including the same world and camera. Use a local
// production build for each and a shared API to avoid deployment changes.
const { values } = parseArgs({
  options: {
    before: { type: 'string' },
    after: { type: 'string' },
    runs: { type: 'string', default: '2' },
    out: { type: 'string', default: 'LOCAL_mobile_bench' },
  },
});

assert.ok(values.before && values.after, 'Pass --before and --after viewer URLs');

const runs = Number(values.runs);

assert.ok(Number.isSafeInteger(runs) && runs > 0);

await fs.mkdir(values.out, { recursive: true });

function summarize(times) {
  assert.ok(times.length > 1, 'Not enough WebGPU frames');
  const durations = times
    .slice(1)
    .map((t, i) => t - times[i])
    .sort((a, b) => a - b);
  const percentile = (p) => durations[Math.ceil(durations.length * p) - 1];
  return {
    frames: times.length,
    fps: (1000 * durations.length) / (times.at(-1) - times[0]),
    p50: percentile(0.5),
    p95: percentile(0.95),
    p99: percentile(0.99),
    over50: durations.filter((x) => x > 50).length,
  };
}

async function measure(browser, side, phone, round) {
  const page = await browser.newPage({
    viewport: phone ? { width: 390, height: 844 } : { width: 1360, height: 800 },
    deviceScaleFactor: phone ? 2.75 : 1,
    isMobile: phone,
    hasTouch: phone,
    locale: 'en-US',
  });
  const errors = [];
  const httpFailures = {};
  page.on('pageerror', (err) => errors.push(err.message));
  page.on('response', (response) => {
    const status = response.status();
    if (status >= 400) httpFailures[status] = (httpFailures[status] ?? 0) + 1;
  });
  await page.addInitScript(() => {
    for (const name of ['panel-collapsed', 'diagnostic-panel-collapsed'])
      localStorage.setItem('violet-map:' + name, 'true');
    localStorage.setItem('violet-map:language', 'en');
    // Count actual surface acquisitions. RAF callbacks keep firing even when
    // the viewer intentionally skips a frame.
    window.draws = [];
    const proto = GPUCanvasContext.prototype;
    const acquire = proto.getCurrentTexture;
    proto.getCurrentTexture = function () {
      window.draws.push(performance.now());
      return acquire.call(this);
    };
    window.badges = () =>
      Array.from(document.querySelectorAll('section[aria-label="Diagnostics"] span'), (e) => e.textContent).join(' ');
  });
  const url = new URL(values[side]);
  url.searchParams.set('diagnosticDetail', 'detailed');
  await page.goto(url.href, { waitUntil: 'domcontentloaded' });
  const id = (phone ? 'mobile' : 'desktop') + '-' + side;
  try {
    await page.waitForFunction(
      () => {
        const text = window.badges();
        const radius = Number(document.querySelector('#view-distance')?.value);
        let count = 0;
        for (let i = -radius; i <= radius; i++)
          for (let j = -radius; j <= radius; j++) if (i * i + j * j <= radius * radius) count++;
        const full = /Full (\d+)\/(\d+)/.exec(text);
        if (count > 0 && full && Number(full[1]) >= count && full[1] === full[2]) {
          window.fullCountMs ??= performance.now();
        }
        return (
          window.fullCountMs &&
          full &&
          Number(full[1]) >= count &&
          full[1] === full[2] &&
          /LOD [1-9]/.test(text) &&
          /Queue H0 F0 M0/.test(text) &&
          /active 0/.test(text) &&
          /Cache wait 0, retry 0, errors 0/.test(text)
        );
      },
      null,
      { timeout: 60000, polling: 125 },
    );
  } catch (err) {
    console.error(id, errors, await page.evaluate(() => window.badges() || document.body.innerText.slice(-500)));
    throw err;
  }
  const ready = await page.evaluate(() => {
    const canvas = document.querySelector('#viewport canvas');
    return {
      readyMs: performance.now(),
      fullCountMs: window.fullCountMs,
      canvas: [canvas.width, canvas.height],
      badges: window.badges(),
      times: window.draws.splice(0),
    };
  });
  const { times, ...data } = ready;
  const sample = async (duration) =>
    page.evaluate(async (ms) => {
      window.draws = [];
      await new Promise((resolve) => setTimeout(resolve, ms));
      return window.draws;
    }, duration);
  await page.waitForTimeout(4300);
  data.settled = await page.evaluate(() => window.badges());
  const idle = summarize(await sample(2400));
  // Hold the speed modifier alone so both versions draw an identical fixed
  // view while active, without moving across a chunk boundary between runs.
  await page.keyboard.down('r');
  await page.waitForTimeout(300);
  const active = summarize(await sample(3200));
  await page.keyboard.up('r');
  if (round === 0) await page.screenshot({ path: path.join(values.out, id + '.png'), scale: 'css' });
  await page.keyboard.down('w');
  const flying = summarize(await sample(3200));
  await page.keyboard.up('w');
  const destination = await page.evaluate(() => window.badges());
  assert.notEqual(destination.match(/XYZ [^A-Z]+/)?.[0], data.settled.match(/XYZ [^A-Z]+/)?.[0], 'camera did not move');
  assert.match(destination, /errors 0/);
  await page.close();
  assert.deepEqual(errors, []);
  return {
    id,
    round,
    ...data,
    firstMs: times[0],
    load: summarize(times),
    active,
    idle,
    flying,
    destination,
    httpFailures,
  };
}

const browser = await launchTestBrowser({ webgpu: true });
const report = { browser: browser.version(), samples: [] };

try {
  for (let round = 0; round < runs; round++) {
    for (const phone of [true, false]) {
      for (const side of round % 2 ? ['after', 'before'] : ['before', 'after']) {
        const result = await measure(browser, side, phone, round);
        console.log(
          result.id,
          Math.round(result.fullCountMs),
          Math.round(result.readyMs),
          result.badges.slice(0, 200),
          result.active.fps.toFixed(1),
          result.idle.fps.toFixed(1),
          result.flying.fps.toFixed(1),
          result.httpFailures,
        );
        report.samples.push(result);
        await fs.writeFile(path.join(values.out, 'results.json'), JSON.stringify(report, null, 2));
      }
    }
  }
} finally {
  await browser.close();
}
