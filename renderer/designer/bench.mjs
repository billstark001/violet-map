// Native district generation and preview benchmark. Run from renderer/ after a release build.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { parseArgs } from 'node:util';

import { FRAME, ask, digest, ms, serve } from './client.mjs';

const CAPTURE = { ...FRAME, encode: true };
const STILL_FRAMES = 32;
const HELP = [
  'node designer/bench.mjs --jar CLIENT.jar --out NEW_DIR [options]',
  '  --site DIR     directory with original/ district snapshot (default results/district)',
  '  --gpu NAME     renderer adapter (default nvidia)',
  '  --runs N       timed edits after two verified frames (default 16)',
  '  --cold N       independent export processes (default 7)',
  '  --idle-ms N    also measure 10 history frames with this pause (default 0, disabled)',
].join('\n');

function options() {
  const { values } = parseArgs({
    options: {
      help: { type: 'boolean', short: 'h' },
      site: { type: 'string', default: 'results/district' },
      jar: { type: 'string' },
      gpu: { type: 'string', default: 'nvidia' },
      out: { type: 'string' },
      runs: { type: 'string', default: '16' },
      cold: { type: 'string', default: '7' },
      'idle-ms': { type: 'string', default: '0' },
    },
  });
  if (values.help) return values;
  if (!values.jar || !values.out) throw new Error(HELP);
  for (const key of ['cold', 'runs', 'idle-ms']) {
    const n = Number(values[key]);
    assert(
      /^\d+$/.test(values[key]) && Number.isSafeInteger(n) && (key !== 'runs' || n > 0),
      'invalid count for --' + key,
    );
    values[key] = n;
  }
  return values;
}

function readPlan(file) {
  const { changes } = JSON.parse(fs.readFileSync(file, 'utf8'));
  const plan = new Map(changes.map(([x, y, z, state]) => [[x, y, z].join(','), state]));
  assert.equal(plan.size, changes.length, 'duplicate plan position');
  return plan;
}

function difference(a, b) {
  let count = 0;
  for (const key of new Set([...a.keys(), ...b.keys()])) if (a.get(key) !== b.get(key)) count++;
  return count;
}

function show(title, rows) {
  if (!rows.length) return;
  const medians = {};
  for (const key of Object.keys(rows[0])) {
    const sorted = rows.map((row) => row[key]).sort((a, b) => a - b);
    const m = (rows.length - 1) / 2;
    medians[key] = Number(((sorted[Math.floor(m)] + sorted[Math.ceil(m)]) / 2).toFixed(3));
  }
  console.log(title, medians);
}

function png(frame, file) {
  const prefix = 'data:image/png;base64,';
  assert(frame.output.startsWith(prefix), 'expected an encoded frame');
  const bytes = Buffer.from(frame.output.slice(prefix.length), 'base64');
  if (file) fs.writeFileSync(file, bytes, { flag: 'wx' });
  return digest(bytes);
}

function cold([exe, ...args], work, count) {
  const rows = [];
  let previous;
  for (let i = 0; i < count; i++) {
    const file = path.join(work, 'plan' + i);
    const start = performance.now();
    const raw = execFileSync(exe, [...args, '--out', file + '.json', '--bundle'], { windowsHide: true });
    const starlark = ms(start);
    const meta = JSON.parse(raw);
    rows.push({
      starlark,
      snapshot: meta.snapshotMs,
      compile: meta.compileMs,
      eval: meta.init.evalMs,
      compose: meta.init.composeMs,
    });
    // Keep all bundle validation outside the measured interval.
    const output = readPlan(file + '.json');
    const reverse = readPlan(file + '.reverse.json');
    assert.equal(output.size, 29790);
    assert.equal(output.size, reverse.size);
    for (const key of output.keys()) assert(reverse.has(key), 'missing reverse state at ' + key);
    for (const suffix of ['.steps.csv', '.report.json']) assert(fs.statSync(file + suffix).size > 0);
    if (previous) {
      assert.equal(difference(output, previous.output), 0);
      assert.equal(difference(reverse, previous.reverse), 0);
    }
    previous = { output, reverse };
  }
  return rows;
}

async function session(command, run) {
  const { editor, init, close } = await serve(command);
  try {
    const send = async (op, fields = {}) => (await ask(editor, { op, ...fields })).result;
    return await run(send, init);
  } finally {
    await close();
  }
}

const roof = (brick) => ({ values: { hall_roof: brick ? 'brick' : null } });

const snapshot = (send) => send('preview', { frame: CAPTURE });

// Submit a fresh draw for each comparison. Keep these captures outside the
// timed loops so an intermittent blend error cannot hide behind a single PNG.
async function checkStillFrames(send, verify, label, firstHash) {
  for (let i = 1; i < STILL_FRAMES; i++) {
    verify(label + ' still frame ' + (i + 1), png(await snapshot(send)), firstHash);
  }
}

async function frameSamples(command, count, idle = 0) {
  // Alternate two existing projections. Measure only the preview stage.
  const rows = [];
  await session(command, async (send) => {
    await send('preview', { frame: FRAME });
    await send('params', roof(true));
    await send('undo');
    for (let i = 0; i < count + 6; i++) {
      if (idle && i >= 6) await sleep(idle);
      await send(i % 2 ? 'undo' : 'redo');
      const data = await send('preview', { frame: FRAME });
      assert.equal(data.mode, 'incremental');
      assert.equal(data.changed, 181);
      assert.equal(data.dirty, 4);
      if (i >= 6) {
        const { mesh, install, submit, readback } = data.times;
        rows.push({ total: data.totalMs, mesh, install, submit, readback });
      }
    }
  });
  show('frames (idle ' + idle + 'ms)', rows);
  return rows;
}

// Compare a material registered on demand with one preloaded at startup.
async function paletteCheck(command, work, images, verify) {
  const file = path.join(work, 'palette.json');
  const result = {};
  for (const preload of [false, true]) {
    const mode = preload ? 'preloaded' : 'registration';
    await session(preload ? [...command, '--palette', file] : command, async (send) => {
      const original = png(await snapshot(send));
      if (!preload) verify('registration start', original, images.default);
      const start = performance.now();
      await send('begin');
      await send('params', roof(true));
      await send('layer', { name: 'test', group: 'trial' });
      await send('set', { layer: 'test', at: [194, 100, 350], state: 'acacia_button' });
      const shot = await snapshot(send);
      const wallMs = ms(start);
      assert(shot.mode === 'incremental' && shot.dirty < shot.sections);
      assert.equal(shot.registered, preload ? 0 : 1);
      result[mode] = {
        ms: shot.totalMs,
        wallMs,
        dirty: shot.dirty,
        registered: shot.registered,
        atlasChanged: shot.atlasChanged,
        materialMs: shot.materialMs,
        hash: png(shot),
      };
      if (!preload) await send('export', { path: file, layer: 'test' });
      const rollback = performance.now();
      await send('rollback');
      const restored = await snapshot(send);
      result[mode].rollbackWallMs = ms(rollback);
      verify(mode + ' rollback', png(restored), original);
      result[mode].rollbackMs = restored.totalMs;
    });
  }
  verify('registration vs preload', result.registration.hash, result.preloaded.hash);
  return result;
}

async function measure(args, common, work, verify) {
  const command = [...common, '--jar', args.jar, '--serve', '--gpu', args.gpu];
  const samples = [];
  const images = {};
  const brickPath = path.join(work, 'brick.json');
  const defaultPath = path.join(work, 'default.json');
  const freshPath = path.join(work, 'fresh.json');
  const { first, init } = await session(command, async (send, init) => {
    const first = await snapshot(send);
    images.default = png(first, path.join(args.out, 'copper.png'));
    delete first.output;
    console.log(first.adapter);
    await checkStillFrames(send, verify, 'default', images.default);
    // Warm up in both directions, then disable encoding for timed changes.
    for (let i = 0; i < args.runs + 2; i++) {
      const brick = i % 2 === 0;
      const frame = i < 2 ? CAPTURE : FRAME;
      const start = performance.now();
      const change = await send('params', roof(brick));
      const starReady = ms(start);
      const result = await send('preview', { frame });
      const starTotal = ms(start);
      assert.equal(result.mode, 'incremental');
      assert.equal(result.changed, 181);
      assert.equal(change.componentHits, 18);
      if (i >= 2) {
        samples.push({
          starReady,
          starTotal,
          starFrame: result.totalMs,
          starEval: change.evalMs,
          starCompose: change.composeMs,
          starDirty: result.dirty,
          starSubmit: result.times.submit,
        });
      } else if (brick) {
        images.brick = png(result, path.join(args.out, 'brick.png'));
        await send('export', { path: brickPath });
      } else {
        images.restored = png(result);
        await send('export', { path: defaultPath });
      }
    }
    return { first, init };
  });
  const reference = readPlan(defaultPath);
  const target = readPlan(brickPath);
  assert.equal(reference.size, 29790);
  assert.equal(difference(reference, target), 181);
  if (args.cold) assert.equal(difference(reference, readPlan(path.join(work, 'plan0.json'))), 0);
  await session([...command, '--params', JSON.stringify(roof(true).values)], async (send) => {
    images.freshBrick = png(await snapshot(send));
    await checkStillFrames(send, verify, 'brick', images.freshBrick);
    await send('export', { path: freshPath });
    assert.equal(difference(target, readPlan(freshPath)), 0);
  });
  verify('incremental vs fresh', images.brick, images.freshBrick);
  verify('restore', images.restored, images.default);
  assert.notEqual(images.default, images.brick, 'roof change was invisible');
  show('hot', samples);
  console.log('PNG', images);
  const frames = await frameSamples(command, Math.max(40, 2 * args.runs));
  const idleMs = args['idle-ms'];
  const idle = idleMs ? await frameSamples(command, 10, idleMs) : [];
  const palette = await paletteCheck(command, work, images, verify);
  return { first, samples, images, init, frames, palette, idleMs, idle };
}

async function main() {
  const args = options();
  if (args.help) return console.log(HELP);
  const scene = fs.realpathSync(path.join(args.site, 'original'));
  const out = path.resolve(args.out);
  // Resolve existing parents to reject an output path inside the input scene,
  // including paths reached through a link.
  let parent = path.dirname(out);
  while (!fs.existsSync(parent)) {
    const next = path.dirname(parent);
    if (next === parent) throw new Error('output root is inaccessible: ' + parent);
    parent = next;
  }
  const dest = path.join(fs.realpathSync(parent), path.relative(parent, out));
  const rel = path.relative(scene, dest);
  if (!path.isAbsolute(rel) && rel.split(path.sep)[0] !== '..') throw new Error('output inside a snapshot');
  fs.mkdirSync(path.dirname(out), { recursive: true });
  fs.mkdirSync(out);
  const command = ['target/release/violet-designer', '--scene', scene, '--script', 'designer/examples/district.star'];
  const work = fs.mkdtempSync(path.join(out, 'scratch-'));
  // A different PNG is a failed check, even on drivers with inconsistent
  // rounding. Preserve the timing samples and both hashes for diagnosis.
  const failures = [];
  const verify = (label, actual, expected) => {
    if (actual !== expected) failures.push({ label, actual, expected });
  };
  try {
    const data = { node: process.version, cold: cold(command, work, args.cold) };
    show('cold', data.cold);
    Object.assign(data, await measure(args, command, work, verify));
    data.checks = { ok: failures.length === 0, stillFramesPerState: STILL_FRAMES, failures };
    fs.writeFileSync(path.join(out, 'samples.json'), JSON.stringify(data, null, 2), { flag: 'wx' });
    assert(data.checks.ok, 'PNG mismatch: ' + failures.map((f) => f.label).join(', ') + ' (see samples.json)');
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}

main().catch((error) => {
  console.error(error.message);
  process.exitCode = 1;
});
