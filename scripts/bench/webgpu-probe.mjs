// Optional capability probe only. No resources are bound, rendered or read back.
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

const code = readFileSync(new URL('../../renderer/gpu/src/oit.wgsl', import.meta.url), 'utf8');
const result = {
  scope: 'Unmodified WGSL compilation and pipeline creation only. No drawing or pixel comparison.',
  shaderSha256: createHash('sha256').update(code).digest('hex'),
  runs: [],
};

async function probe({ code, options }) {
  const report = { secureContext: isSecureContext, webgpu: Boolean(navigator.gpu), pipelines: {}, errors: [] };
  // WebIDL exposes limits and adapter information as prototype accessors.
  function fields(object) {
    const values = {};
    for (const key in object) {
      if (['number', 'boolean', 'string'].includes(typeof object[key])) values[key] = object[key];
    }
    return values;
  }
  let device;
  try {
    if (!navigator.gpu) throw new Error('navigator.gpu unavailable');
    const adapter = await navigator.gpu.requestAdapter(options);
    if (!adapter) throw new Error('No WebGPU adapter returned');
    report.adapter = fields(adapter.info ?? (await adapter.requestAdapterInfo()));
    report.adapterLimits = fields(adapter.limits);
    report.float32Blendable = adapter.features.has('float32-blendable');
    const requiredFeatures = report.float32Blendable ? ['float32-blendable'] : [];
    device = await adapter.requestDevice({ requiredFeatures });
    device.addEventListener('uncapturederror', (e) => report.errors.push(e.error.message));
    report.deviceLimits = fields(device.limits);
    report.deviceFeatures = [...device.features].sort();
    const module = device.createShaderModule({ label: 'oit.wgsl', code });
    const { messages } = await module.getCompilationInfo();
    report.shaderMessages = Array.from(messages, (message) => ({
      ...fields(message),
      message: message.message,
      type: message.type,
    }));
    report.shaderCompiled = !report.shaderMessages.some((m) => m.type === 'error');

    // Match src/pipeline.rs and src/gpu.rs, including unfilterable float
    // bindings, 24-byte vertices, RGBA32F MAX blending and four RGBA16F targets.
    const stages = [
      ['fs_opaque', [1], 'rgba8unorm', 1],
      ['fs_bounds', [1, 2], 'rgba32float', 1, 'max'],
      ['fs_bins', [1, 2, 3], 'rgba16float', 4, 'add'],
      ['fs_color', [1, 2, 3, 4, 5, 6, 7], 'rgba16float', 1, 'add'],
      ['fs_composite', [7, 8, 9], 'rgba8unorm', 1],
    ];
    const buffers = [
      {
        arrayStride: 24,
        attributes: [
          { shaderLocation: 0, offset: 0, format: 'uint16x4' },
          { shaderLocation: 1, offset: 8, format: 'unorm8x4' },
          { shaderLocation: 2, offset: 12, format: 'float32x2' },
          { shaderLocation: 4, offset: 20, format: 'unorm8x2' },
          { shaderLocation: 5, offset: 22, format: 'uint8x2' },
        ],
      },
      { arrayStride: 12, stepMode: 'instance', attributes: [{ shaderLocation: 3, offset: 0, format: 'float32x3' }] },
    ];
    const { VERTEX, FRAGMENT } = GPUShaderStage;
    for (const [entryPoint, inputs, format, count, operation] of stages) {
      const fullscreen = entryPoint === 'fs_composite';
      const status = (report.pipelines[entryPoint] = { format, count, operation, created: false });
      device.pushErrorScope('validation');
      try {
        const entries = inputs.map((binding) => ({
          binding,
          visibility: FRAGMENT,
          texture: { sampleType: binding === 2 ? 'depth' : 'unfilterable-float' },
        }));
        if (!fullscreen) {
          entries.push({ binding: 0, visibility: VERTEX | FRAGMENT, buffer: { type: 'uniform' } });
          entries.push({ binding: 10, visibility: VERTEX, buffer: { type: 'read-only-storage' } });
        }
        const bindGroupLayouts = [device.createBindGroupLayout({ entries })];
        const component = { srcFactor: 'one', dstFactor: 'one', operation };
        const blend = operation ? { color: component, alpha: component } : undefined;
        const targets = Array.from({ length: count }, () => ({ format, blend }));
        await device.createRenderPipelineAsync({
          label: entryPoint,
          layout: device.createPipelineLayout({ bindGroupLayouts }),
          vertex: { module, entryPoint: fullscreen ? 'vs_fullscreen' : 'vs_scene', buffers: fullscreen ? [] : buffers },
          fragment: { module, entryPoint, targets },
          primitive: { cullMode: fullscreen ? 'none' : 'back' },
          depthStencil:
            entryPoint === 'fs_opaque'
              ? { format: 'depth32float', depthWriteEnabled: true, depthCompare: 'less-equal' }
              : undefined,
        });
        status.created = true;
      } catch (error) {
        status.error = String(error);
      } finally {
        const error = await device.popErrorScope();
        if (error) {
          status.created = false;
          status.validationError = error.message;
        }
      }
    }
  } catch (error) {
    report.errors.push(String(error));
  } finally {
    device?.destroy();
  }
  return report;
}

const server = createServer((_, res) => {
  res.setHeader('Content-Type', 'text/html');
  res.end('<!doctype html><title>Local WebGPU probe</title>');
});

await new Promise((resolve, reject) => {
  server.once('error', reject);
  server.listen(0, '127.0.0.1', resolve);
});

try {
  const url = 'http://127.0.0.1:' + server.address().port;
  for (const high of [false, true]) {
    const args = process.platform === 'win32' ? ['--use-angle=d3d11'] : [];
    if (high) args.push('--force-high-performance-gpu');
    const options = high ? { powerPreference: 'high-performance' } : {};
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
      Object.assign(run, await deadline(page.evaluate(probe, { code, options }), 30000, 'WebGPU probe'));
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
