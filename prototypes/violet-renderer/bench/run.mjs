import { createHash } from 'node:crypto';
import assert from 'node:assert/strict';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { browserDriver, deadline, nativeDriver } from './drivers.mjs';
import { compareImages, verifyImages } from './images.mjs';

const help = [
  'node prototypes/violet-renderer/bench/run.mjs js [--gpu intel|nvidia] [--smoke] [--out DIR]',
  'node prototypes/violet-renderer/bench/run.mjs native --exe PATH --gpu intel|nvidia [--backend vulkan|dx12] [--smoke] [--out DIR]',
  'node prototypes/violet-renderer/bench/run.mjs compare JS_DIR NATIVE_DIR [--out DIR]',
  '--scene DIR selects shared inputs. Add --relight to recompute both channels on edits.',
  'Environment: PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH, VIOLET_RENDERER_EXE, VIOLET_GPU, VIOLET_BACKEND',
  '--timeout-ms sets the deadline per launch or request (default 60000).',
].join('\n');

const defaults = fileURLToPath(new URL('../results/', import.meta.url));
const names = ['view', 'patch', 'column', 'brush', 'full', 'raw'];
const prefix = 'data:image/png;base64,';

function check(result, mode, encode) {
  assert.equal(result.mode, mode);
  for (const key of ['mesh', 'install', 'submit', 'readEncode', 'total']) {
    assert.ok(Number.isFinite(result.times[key]) && result.times[key] >= 0, 'Invalid timing ' + key);
  }
  if (encode) assert.ok(result.output.startsWith(prefix) && result.output.length > 5000, 'Expected PNG from ' + mode);
  else assert.equal(result.output, null);
}

function summarize(report) {
  const summary = {};
  for (const [name, list] of Object.entries({ cold: report.cold, ...report.warm })) {
    if (!list.length) continue;
    summary[name] = {};
    for (const key of [
      'wall',
      'mesh',
      'install',
      'submit',
      'readback',
      'png',
      'readEncode',
      'total',
      'initMs',
      'launch',
      'page',
      'loadAndPng',
      'loadMs',
    ]) {
      if (typeof list[0][key] !== 'number') continue;
      const sorted = list.map((item) => item[key]).sort((a, b) => a - b);
      summary[name][key] = [0.5, 0.95].map((p) => +sorted[Math.ceil(p * list.length) - 1].toFixed(3));
    }
  }
  return summary;
}

function save(dir, file, value) {
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, file), JSON.stringify(value, null, 2) + '\n');
  console.log(join(dir, file));
}

async function measure(session, report, last, captures, timeout) {
  const start = performance.now();
  const { first, stats } = await deadline(session.start(start), timeout, 'First frame');
  const wall = performance.now() - start;
  check(first, 'full', true);
  if (report.expectedGpu) {
    assert.ok(stats.gpu.toLowerCase().includes(report.expectedGpu), 'Unexpected GPU: ' + stats.gpu);
  }
  if (report.cold.length) assert.equal(stats.gpu, report.cold[0].gpu, 'GPU changed during run');
  assert.equal(first.dirty, stats.sections);
  if (!report.fixture) {
    assert.equal(stats.blocks, 41079);
    assert.equal(stats.triangles, 66808);
  } else {
    assert.ok(stats.blocks > 0 && stats.triangles > 0);
    if (report.cold.length) assert.equal(stats.triangles, report.cold[0].triangles);
  }
  if (report.kind === 'js') assert.ok(stats.oit.transparentDraws > 0);
  else {
    assert.equal(stats.bins, 16);
    assert.ok(stats.glassSections > 0);
  }
  report.cold.push({ ...stats, ...first.times, wall });
  console.log('cold', report.cold.length, stats.gpu, wall.toFixed(2), 'ms');
  if (!last) return;

  const invoke = async (name, angle = 0.6, toggle = true, record = false) => {
    const mode = name === 'raw' ? 'view' : name;
    const encode = name !== 'raw';
    const command = { mode, angle, toggle, encode };
    const t0 = performance.now();
    const result = await deadline(session.run(command), timeout, name);
    const elapsed = performance.now() - t0;
    check(result, mode, encode);
    if (!report.fixture) {
      assert.equal(result.dirty, { view: 0, patch: 1, column: 3, brush: 4, full: 48 }[mode]);
    }
    report.dirty[mode] ??= result.dirty;
    assert.equal(result.dirty, report.dirty[mode]);
    assert.ok(mode === 'view' ? result.dirty === 0 : result.dirty > 0 && result.dirty <= stats.sections);
    if (record) report.warm[name].push({ ...result.times, wall: elapsed });
    return result.output;
  };

  captures.first = first.output;
  for (const mode of ['patch', 'brush']) {
    captures[mode] = await invoke(mode);
    captures[mode + 'Full'] = await invoke('full', 0.6, false);
    captures[mode + 'Undo'] = await invoke(mode);
  }
  // Keep the original interleaving, angles and toggle parity. Every pair of rounds restores the building.
  for (let i = -report.warmup; i < report.measured; i++) {
    for (let j = 0; j < names.length; j++) {
      const mode = names[(j + i + 6) % names.length];
      // A separate raw angle makes the following view request a real camera change.
      await invoke(mode, 0.6 + 0.18 * Math.sin(i * 2.5 + (mode === 'raw' ? 1.25 : 0)), true, i >= 0);
    }
  }
  if (report.smoke) {
    await invoke('column');
    await invoke('column');
    await invoke('raw');
  }
  captures.view = await invoke('view', 0.78);
  captures.viewUndo = await invoke('view');
}

async function benchmark(kind, opts) {
  const gpu = opts.gpu ?? process.env.VIOLET_GPU ?? 'intel';
  const backend = opts.backend ?? process.env.VIOLET_BACKEND;
  const exe = opts.exe ?? process.env.VIOLET_RENDERER_EXE;
  const timeout = Number(opts['timeout-ms'] ?? 60000);
  assert.ok(Number.isSafeInteger(timeout) && timeout > 0 && timeout <= 2147483647, 'Invalid --timeout-ms');
  if (kind === 'native') {
    assert.ok(exe, 'Pass --exe PATH or set VIOLET_RENDERER_EXE');
    assert.ok(['intel', 'nvidia'].includes(gpu), 'Expected intel or nvidia');
    assert.ok(!backend || ['dx12', 'vulkan'].includes(backend), 'Expected dx12 or vulkan');
  }
  const smoke = Boolean(opts.smoke);
  const highPerformance = kind === 'js' && opts.gpu === 'nvidia';
  const relight = Boolean(opts.relight);
  const label =
    (opts.scene ? 'scene-' + (relight ? 'relit-' : '') : '') +
    (kind === 'js' ? (highPerformance ? 'js-nvidia' : 'js') : ['native', gpu, backend].filter(Boolean).join('-')) +
    (smoke ? '-smoke' : '');
  const dir = resolve(opts.out ?? join(defaults, label));
  const scene = opts.scene && resolve(opts.scene);
  assert.ok(!relight || scene, '--relight requires --scene');
  const hash = createHash('sha256');
  if (scene) for (const name of ['scene.json', 'cells.bin', 'atlas.png']) hash.update(readFileSync(join(scene, name)));
  const driver =
    kind === 'js'
      ? await browserDriver(timeout, highPerformance, scene, relight)
      : nativeDriver(resolve(exe), gpu, backend, scene, relight);
  const report = {
    kind,
    label,
    fixture: scene ? hash.digest('hex') : null,
    relight,
    dirty: {},
    expectedGpu: kind === 'js' ? opts.gpu : gpu,
    smoke,
    node: process.version,
    platform: process.platform,
    date: new Date().toISOString(),
    warmup: smoke ? 0 : 6,
    measured: smoke ? 0 : 30,
    cold: [],
    warm: Object.fromEntries(names.map((name) => [name, []])),
    ...driver.metadata,
  };
  const captures = {};
  const count = smoke ? 1 : 7;
  try {
    for (let round = 0; round < count; round++) {
      const session = driver.session();
      let failed = true;
      try {
        await measure(session, report, round === count - 1, captures, timeout);
        failed = false;
      } finally {
        await session.close(failed).catch((e) => {
          if (!failed) throw e;
        });
      }
    }
  } finally {
    driver.dispose?.();
  }
  mkdirSync(dir, { recursive: true });
  report.verify = await verifyImages(captures, dir);
  report.summary = summarize(report);
  save(dir, 'results.json', report);
  console.log(JSON.stringify(report.verify));
  if (!smoke) console.log(report.summary);
  assert.ok(
    report.verify.every((v) => v.pass),
    'Self-check failed, see results.json',
  );
}

async function compare(left, right, out) {
  const load = (dir) => JSON.parse(readFileSync(join(dir, 'results.json'), 'utf8'));
  const a = load(left),
    b = load(right);
  assert.equal(a.fixture, b.fixture, 'Scene inputs differ');
  assert.equal(a.relight, b.relight, 'Lighting modes differ');
  assert.deepEqual(a.dirty, b.dirty, 'Dirty sections differ');
  for (const key of ['blocks', 'sections', 'objects', 'triangles', 'visibilitySum'])
    assert.equal(a.cold[0][key], b.cold[0][key], key);
  assert.equal(a.smoke, b.smoke, 'Cannot compare a smoke check to a benchmark');
  assert.equal(a.measured, b.measured);
  assert.equal(a.cold.length, b.cold.length);
  const describe = (r) => ({
    label: r.label,
    samples: [r.cold.length, r.measured],
    gpu: r.cold[0].gpu,
    backend: r.cold[0].backend,
    blocks: r.cold[0].blocks,
    triangles: r.cold[0].triangles,
    verified: r.verify.every((v) => v.pass),
    coldRange: [Math.min(...r.cold.map((s) => s.wall)), Math.max(...r.cold.map((s) => s.wall))],
  });
  const timings = {};
  if (!a.smoke) {
    for (const name of ['cold', ...names]) {
      const l = a.summary[name],
        r = b.summary[name];
      timings[name] = {
        left: l.wall,
        right: r.wall,
        speedup: +(l.wall[0] / r.wall[0]).toFixed(3),
        mesh: [l.mesh[0], r.mesh[0]],
        readEncode: [l.readEncode[0], r.readEncode[0]],
      };
    }
  }
  const diff = { left: describe(a), right: describe(b), timings, ...(await compareImages(left, right)) };
  const folder = resolve(out ?? join(defaults, 'compare-' + a.label + '-' + b.label));
  save(folder, 'comparison.json', diff);
  const { writeViewer } = await import('./view.mjs');
  await writeViewer(left, right, folder, diff);
  console.log(JSON.stringify(diff, null, 2));
  assert.ok(diff.left.verified && diff.right.verified, 'A renderer failed self-check');
}

async function main() {
  const { values, positionals } = parseArgs({
    allowPositionals: true,
    options: {
      help: { type: 'boolean' },
      smoke: { type: 'boolean' },
      scene: { type: 'string' },
      relight: { type: 'boolean' },
      out: { type: 'string' },
      gpu: { type: 'string' },
      backend: { type: 'string' },
      exe: { type: 'string' },
      'timeout-ms': { type: 'string' },
    },
  });
  const [kind, left, right] = positionals;
  if (values.help) console.log(help);
  else if (kind === 'compare' && positionals.length === 3) await compare(left, right, values.out);
  else if (['js', 'native'].includes(kind) && positionals.length === 1) await benchmark(kind, values);
  else throw new Error(help);
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
  // A broken browser transport must not keep a failed test alive indefinitely.
  setTimeout(() => process.exit(1), 1000).unref();
});
