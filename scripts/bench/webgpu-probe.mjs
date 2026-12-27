// Compile and exercise the real display WASM on a secure localhost origin.
// Run from the workspace with node scripts/bench/webgpu-probe.mjs.
import { createHash } from 'node:crypto';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { chromium } from 'playwright';

async function deadline(task, ms, name) {
  let timer;
  try {
    return await Promise.race([
      task,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(name + ' timed out after ' + ms + ' ms')), ms);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

const wasm = readFileSync(new URL('../../renderer/npm/generated/display_bg.wasm', import.meta.url));
const glue = readFileSync(new URL('../../renderer/npm/generated/display.js', import.meta.url));
const result = {
  scope: 'Production WebGPU pipeline initialization, empty frame, queue fence and color readback.',
  wasmSha256: createHash('sha256').update(wasm).digest('hex'),
  runs: [],
};

async function probe({ high, atomic }) {
  const report = { secureContext: isSecureContext, webgpu: Boolean(navigator.gpu), errors: [] };
  if (!navigator.gpu) return report;
  const request = GPUAdapter.prototype.requestDevice;
  GPUAdapter.prototype.requestDevice = async function (...args) {
    const { vendor, architecture, description, device } = this.info;
    report.adapter = { vendor, architecture, description, device };
    report.float32Blendable = this.features.has('float32-blendable');
    const gpu = await request.apply(this, args);
    report.features = [...gpu.features];
    gpu.addEventListener('uncapturederror', (e) => report.errors.push(e.error.message));
    return gpu;
  };
  let display;
  try {
    const { default: init, MapRenderer } = await import('/display.js');
    await init();
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 64;
    display = await MapRenderer.open(
      canvas,
      1,
      1,
      new Uint8Array(4).fill(255),
      new Float32Array(4),
      false,
      high,
      atomic,
    );
    const identity = Float32Array.from({ length: 16 }, (_, i) => Number(i % 5 === 0));
    const frame = new Float32Array(28);
    frame[15] = 500;
    frame.set([0.2, 0.4, 0.6, 1], 24);
    report.frame = JSON.parse(display.draw(identity, identity, frame));
    const ctx = new OffscreenCanvas(64, 64).getContext('2d');
    ctx.drawImage(canvas, 0, 0);
    report.pixel = [...ctx.getImageData(0, 0, 1, 1).data];
    if (report.pixel.join() !== '51,102,153,255') report.errors.push('clear color mismatch');
    await display.wait();
  } catch (e) {
    report.errors.push(String(e));
  } finally {
    display?.free();
  }
  return report;
}

const server = createServer((req, res) => {
  if (req.url === '/display.js') return res.writeHead(200, { 'Content-Type': 'text/javascript' }).end(glue);
  if (req.url === '/display_bg.wasm') return res.writeHead(200, { 'Content-Type': 'application/wasm' }).end(wasm);
  res.setHeader('Content-Type', 'text/html');
  res.end('<!doctype html><title>Local WebGPU probe</title>');
});

await new Promise((resolve, reject) => {
  server.once('error', reject);
  server.listen(0, '127.0.0.1', resolve);
});

try {
  const url = 'http://127.0.0.1:' + server.address().port;
  for (const [high, atomic] of [
    [false, false],
    [true, false],
    [false, true],
  ]) {
    const args = process.platform === 'win32' ? ['--use-angle=d3d11'] : [];
    if (high) args.push('--force-high-performance-gpu');
    const options = { high, atomic };
    const run = { args, options, diagnostics: [] };
    result.runs.push(run);
    let browser;
    try {
      const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
      browser = await chromium.launch({
        ...(executablePath ? { executablePath } : { channel: 'chrome' }),
        headless: true,
        timeout: 15000,
        args,
      });
      run.chrome = browser.version();
      const page = await browser.newPage();
      page.on('pageerror', (e) => run.diagnostics.push(String(e)));
      page.on('console', (m) => {
        if (['error', 'warning'].includes(m.type())) run.diagnostics.push(m.text());
      });
      await page.goto(url, { timeout: 10000 });
      Object.assign(run, await deadline(page.evaluate(probe, options), 30000, 'WebGPU probe'));
    } catch (error) {
      run.error = String(error);
    } finally {
      if (browser) {
        await deadline(browser.close(), 5000, 'Closing Chrome').catch((e) => run.diagnostics.push(String(e)));
      }
    }
  }
} finally {
  server.close();
  server.closeAllConnections();
  mkdirSync(new URL('../../renderer/results/', import.meta.url), { recursive: true });
  writeFileSync(
    new URL('../../renderer/results/webgpu-probe.json', import.meta.url),
    JSON.stringify(result, null, 2) + '\n',
  );
  console.log(JSON.stringify(result, null, 2));
}
