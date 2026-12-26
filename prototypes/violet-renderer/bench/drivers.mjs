import { join } from 'node:path';
import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

export async function deadline(task, ms, name) {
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

// Compile once, outside the cold timings. Resolve imports as in packages/web/test.
export async function browserDriver(timeout, highPerformance, scene, relight) {
  const { build } = await import('../../../packages/web/node_modules/vite/dist/node/index.js');
  const { chromium } = await import('playwright');
  const root = fileURLToPath(new URL('../../../packages/web/', import.meta.url)).replaceAll('\\', '/');
  const input = root + 'test/LOCAL_preview_probe.js';
  const result = await build({
    configFile: false,
    root,
    publicDir: false,
    logLevel: 'error',
    resolve: { conditions: ['development', 'browser', 'module'] },
    plugins: [
      {
        name: 'local-probe',
        resolveId(id) {
          if (id.endsWith('LOCAL_preview_probe.js')) return input;
        },
        load(id) {
          if (id === input) return readFileSync(new URL('scene.js', import.meta.url), 'utf8');
        },
      },
    ],
    build: { write: false, lib: { entry: input, name: 'Benchmark', formats: ['iife'] }, minify: true },
  });
  const js = [result].flatMap((o) => o.output ?? o[0].output).find((o) => o.type === 'chunk' && o.isEntry).code;
  const server = createServer((req, res) => {
    res.setHeader('Cache-Control', 'no-store');
    if (scene && ['/scene.json', '/cells.bin', '/atlas.png'].includes(req.url)) {
      try {
        res.setHeader(
          'Content-Type',
          req.url.endsWith('.png')
            ? 'image/png'
            : req.url.endsWith('.json')
              ? 'application/json'
              : 'application/octet-stream',
        );
        res.end(readFileSync(join(scene, req.url.slice(1))));
      } catch {
        res.writeHead(404).end();
      }
    } else if (req.url === '/app.js') {
      res.setHeader('Content-Type', 'application/javascript');
      res.end(js);
    } else {
      res.setHeader('Content-Type', 'text/html');
      res.end('<!doctype html><link rel="icon" href="data:,"><body><script src="/app.js"></script>');
    }
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const url = 'http://127.0.0.1:' + server.address().port + '/' + (scene ? '?scene' + (relight ? '&relight' : '') : '');
  const executablePath =
    process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH ||
    (process.platform === 'win32' ? 'C:/Program Files/Google/Chrome/Application/chrome.exe' : undefined);
  const args = process.platform === 'win32' ? ['--use-angle=d3d11'] : [];
  if (highPerformance) args.push('--force-high-performance-gpu');
  return {
    metadata: { jsBytes: Buffer.byteLength(js), args },
    dispose() {
      server.close();
      server.closeAllConnections();
    },
    session() {
      let browser, page, fault;
      return {
        async start(started) {
          browser = await chromium.launch({
            executablePath,
            headless: true,
            args,
            timeout,
          });
          const launched = performance.now();
          page = await browser.newPage({ viewport: { width: 960, height: 720 }, deviceScaleFactor: 1 });
          page.on('pageerror', (e) => (fault ??= e));
          page.on('console', (m) => {
            if (m.type() === 'error') fault ??= new Error(m.text());
          });
          page.on('crash', () => (fault ??= new Error('Chromium page crashed')));
          const ready = performance.now();
          await page.goto(url, { timeout });
          if (fault) throw fault;
          const data = await page.evaluate(async () => {
            await window.ready;
            return { first: window.probe.first, stats: window.probe.stats };
          });
          const done = performance.now();
          data.stats.browser = browser.version();
          data.stats.launch = launched - started;
          data.stats.page = ready - launched;
          data.stats.loadAndPng = done - ready;
          return data;
        },
        run(command) {
          if (fault) throw fault;
          return page.evaluate(
            ({ mode, angle, toggle, encode }) => window.probe.run(mode, angle, toggle, encode),
            command,
          );
        },
        async close() {
          if (browser) await deadline(browser.close(), 5000, 'Chromium shutdown');
          if (fault) throw fault;
        },
      };
    },
  };
}

export function nativeDriver(exe, gpu, backend, scene, relight, packs = []) {
  const args = ['--gpu', gpu];
  if (scene) args.push('--scene', scene);
  else args.push('--synthetic');
  for (const pack of packs) args.push('--pack', pack);
  if (relight) args.push('--column-light');
  if (backend) args.push('--backend', backend);
  return {
    metadata: { args },
    session() {
      let child, lines, stopped, fault;
      async function receive() {
        const { value, done } = await lines.next();
        if (fault) throw fault;
        if (done) throw new Error('Renderer closed stdout before replying');
        return JSON.parse(value);
      }
      return {
        start() {
          child = spawn(exe, args, { windowsHide: true, stdio: ['pipe', 'pipe', 'inherit'] });
          stopped = new Promise((resolve) => child.once('close', (code, signal) => resolve({ code, signal })));
          const reader = createInterface({ input: child.stdout, crlfDelay: Infinity });
          lines = reader[Symbol.asyncIterator]();
          const fail = (e) => {
            fault ??= e;
            reader.close();
          };
          child.on('error', fail);
          child.stdin.on('error', fail);
          reader.on('error', fail);
          return receive();
        },
        run(command) {
          if (fault) throw fault;
          child.stdin.write(JSON.stringify(command) + '\n');
          return receive();
        },
        async close(failed) {
          if (!child) return;
          child.stdin.end();
          if (failed) child.kill('SIGKILL');
          try {
            const { code, signal } = await deadline(stopped, 5000, 'Renderer shutdown');
            if (fault) throw fault;
            if (code !== 0) throw new Error('Renderer exited with ' + (signal ?? code));
          } catch (error) {
            child.kill('SIGKILL');
            throw error;
          }
        },
      };
    },
  };
}
