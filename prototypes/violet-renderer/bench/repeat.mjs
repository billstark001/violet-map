// Isolate redraw noise on a fixed camera from true incremental editing differences.
// Usage: node bench/repeat.mjs target/release/violet-renderer.exe intel vulkan
import assert from 'node:assert/strict';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { deadline, nativeDriver } from './drivers.mjs';
import { rgba, difference } from './images.mjs';

const [exe, gpu, backend] = process.argv.slice(2);

assert.ok(exe && gpu && backend, 'Expected EXE, GPU, BACKEND');

const session = nativeDriver(resolve(exe), gpu, backend).session();
const timeout = 60000;

const frame = async (command = { mode: 'view' }) => {
  const { dirty, output } = await deadline(session.run(command), timeout, 'Render');
  const pixels = await rgba(Buffer.from(output.split(',')[1], 'base64'));
  return { dirty, pixels };
};

let failed = true;

try {
  const { first, stats } = await deadline(session.start(), timeout, 'Launch');
  const reference = await rgba(Buffer.from(first.output.split(',')[1], 'base64'));
  const redraws = [];
  for (let n = 0; n < 60; n++) {
    const { pixels, dirty } = await frame();
    assert.equal(dirty, 0);
    const delta = difference(reference, pixels);
    if (delta.changed) redraws.push({ frame: n + 1, ...delta });
  }
  const set = {
    mode: 'set',
    changes: [
      [42, 28, 60, 0],
      [32, 16, 60, 0],
      [0, 0, 0, 2],
      [63, 47, 63, 1],
    ],
  };
  const edited = await frame(set);
  assert.equal(edited.dirty, 6);
  assert.ok(difference(reference, edited.pixels).changed > 0);
  const rebuilt = await frame({ mode: 'full', toggle: false });
  assert.equal(rebuilt.dirty, 48);
  const repeated = await frame(set);
  assert.equal(repeated.dirty, 0);
  const report = {
    gpu: stats.gpu,
    backend: stats.backend,
    fixedView: { frames: 60, changedFrames: redraws.length, max: Math.max(0, ...redraws.map((d) => d.max)), redraws },
    edit: {
      dirty: edited.dirty,
      rebuild: difference(edited.pixels, rebuilt.pixels),
      noOpDirty: repeated.dirty,
      noOp: difference(repeated.pixels, rebuilt.pixels),
    },
  };
  const dir = fileURLToPath(new URL('../results/', import.meta.url));
  mkdirSync(dir, { recursive: true });
  const file = join(dir, `repeat-${gpu}-${backend}.json`);
  writeFileSync(file, JSON.stringify(report, null, 2) + '\n');
  console.log(
    file,
    redraws.length,
    '/60 redraws differ. Max channel difference',
    report.fixedView.max,
    'rebuild',
    report.edit.rebuild.max,
    'no-op',
    report.edit.noOp.max,
  );
  failed = false;
  // Keep exact equality for all renderers, even if the maximum error is one step.
  if (redraws.length || report.edit.rebuild.changed || report.edit.noOp.changed) process.exitCode = 1;
} finally {
  await session.close(failed);
}
