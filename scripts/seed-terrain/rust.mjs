import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';

export const engines = ['rust', 'wasm', 'chromium', 'java'];

const generated = new URL('../../renderer/seed-terrain/generated/', import.meta.url);
const binary = join(
  process.env.CARGO_TARGET_DIR || resolve(import.meta.dirname, '../../renderer/target'),
  'release',
  'violet-seed-terrain' + (process.platform === 'win32' ? '.exe' : ''),
);

function native(args, seed, keys) {
  if (!existsSync(binary))
    throw new Error('Build violet-seed-terrain in release mode first. See docs/seed-terrain-prediction.md.');
  const proc = spawnSync(binary, args.map(String), {
    input: seed + '\n' + keys.join('\n') + '\n',
    encoding: 'utf8',
    windowsHide: true,
    maxBuffer: 128 * 1024 * 1024,
  });
  if (proc.error) throw proc.error;
  if (proc.status !== 0) throw new Error(proc.stderr.trim() || 'Native sampler failed');
  return { output: proc.stdout, initMs: Number(/initMs=([\d.]+)/.exec(proc.stderr)?.[1]) };
}

// This function runs unchanged in Node and in the isolated Chromium page.
// Transfer coordinates before timing. Each route consumes one complete batch.
async function wasm({ url, bytes, seed, args, keys }) {
  const module = await import(url);
  await module.default(bytes ? { module_or_path: bytes } : undefined);
  if (args.length > 1) {
    const [method, x, z, size, step] = args;
    return { output: module.predict_json(BigInt(seed), x, z, size, step, method) };
  }
  const points = Int32Array.from(keys.flatMap((k) => k.split(',').map(Number)));
  const start = performance.now();
  const probe = new module.Probe(BigInt(seed), points);
  try {
    const initMs = performance.now() - start;
    if (args[0] === 'evaluate') return { output: probe.evaluate(), initMs };
    let output = 'route,round,ms,samples\n';
    const routes = ['macro', 'slope', 'density', 'slopeBiome'];
    for (let round = 0; round < 10; round++)
      for (let j = 0; j < 4; j++) {
        const route = (round + j) % 4;
        const before = performance.now();
        probe.run(route);
        const ms = performance.now() - before;
        if (round >= 3) output += [routes[route], round, ms, keys.length].join(',') + '\n';
      }
    return { output, initMs };
  } finally {
    probe.free();
  }
}

async function chromium(input, js, binary) {
  const { launchTestBrowser } = await import('../helpers/browser.mjs');
  const browser = await launchTestBrowser({ quiet: true });
  try {
    const page = await browser.newPage();
    // No server, save paths or external requests. Only serve the built binding
    // and its WASM file to a fresh browser context.
    const origin = 'https://terrain.invalid/';
    await page.route('**/*', (route) => {
      const url = route.request().url();
      if (url === origin)
        return route.fulfill({ contentType: 'text/html', body: '<!doctype html><title>Offline terrain check</title>' });
      if (url === origin + 'seed_terrain.js')
        return route.fulfill({ contentType: 'application/javascript', body: readFileSync(js) });
      if (url === origin + 'seed_terrain_bg.wasm')
        return route.fulfill({ contentType: 'application/wasm', body: readFileSync(binary) });
      return route.abort();
    });
    await page.goto(origin);
    return await page.evaluate(wasm, { ...input, url: origin + 'seed_terrain.js' });
  } finally {
    await browser.close();
  }
}

export async function rustProbe(engine, seed, args, keys) {
  if (engine === 'rust') return native(args, seed, keys);
  const js = new URL('seed_terrain.js', generated);
  const binary = new URL('seed_terrain_bg.wasm', generated);
  if (!existsSync(js) || !existsSync(binary))
    throw new Error('Build the terrain WASM bindings first. See docs/seed-terrain-prediction.md.');
  const input = { seed, args, keys };
  if (engine === 'chromium') return chromium(input, js, binary);
  return wasm({ ...input, url: js.href, bytes: readFileSync(binary) });
}
