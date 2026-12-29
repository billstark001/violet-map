// Compare two native designer builds on the same GPU. Every timed preview
// writes its own PNG, including the first frame after an idle interval.
import {
  closeSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  realpathSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { CAMERA, FRAME, ask, digest, ms, serve } from './client.mjs';

const SCRIPT = fileURLToPath(new URL('./examples/district.star', import.meta.url));
const CAMERAS = [CAMERA, { eye: [176, 93, 382], target: [193, 84, 350], fov: 47 }];
// Visible south roof spans. The three materials introduce new textures. The
// existing copper stair texture can be reused for the state-only edit.
const MATERIALS = ['acacia_planks', 'diamond_block', 'blue_glazed_terracotta[facing=south]'];
const STATE_ONLY = 'waxed_oxidized_cut_copper_stairs[facing=south,half=top]';
const COUNTS = {
  runs: [20, 2],
  idle_runs: [12, 2],
  long_runs: [5, 1],
  expired_runs: [3, 1],
  cold_runs: [3, 1],
  material_runs: [3, 1],
};
const HELP = [
  'node designer/compare.mjs --gpu NAME --jar CLIENT.jar --out NEW_DIR [options]',
  '  --before EXE       Collect a baseline, optionally in the same run as --after',
  '  --after EXE        Check incremental previews, material registration and rollback',
  '  --reference DIR    Reuse a prior --before run with --after',
  '  --site DIR         Snapshot parent (default results/district)',
  '  --script FILE      Use the same district program with both builds',
  '  --pairs N          Alternate the two builds for warm and 310 ms idle measurements only',
  '  --quick            Use small sample counts',
  ...Object.entries(COUNTS).map(
    ([key, [regular, quick]]) =>
      '  --' + key.replaceAll('_', '-') + ' N  (default ' + regular + ', quick ' + quick + ')',
  ),
].join('\n');

function span(index) {
  const x = 190 + 3 * index;
  return [
    [x, 86, 357],
    [x + 2, 86, 357],
  ];
}

function paint(index, state = MATERIALS[index]) {
  const [from, to] = span(index);
  return { op: 'brush', group: 'trial', layer: 'fascia', command: { op: 'fill', from, to, pattern: state } };
}

function roof(brick) {
  return { op: 'params', values: { hall_roof: brick ? 'brick' : null } };
}

function stats(values) {
  const sorted = values.sort((a, b) => a - b);
  const n = sorted.length;
  const middle = Math.floor(n / 2);
  return {
    p50: n % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2,
    p95: sorted[Math.ceil(0.95 * n) - 1],
    max: sorted[n - 1],
    over100: sorted.filter((v) => v > 100).length,
  };
}

export function summarize(rows) {
  const fields = [
    'throughReadbackMs',
    'totalMs',
    'actionMs',
    'wallMs',
    'endToReadbackMs',
    'materialMs',
    'prepareMs',
    'relightMs',
    'launchToPngMs',
    'gapMs',
    'dirty',
    'registered',
  ];
  const summary = {};
  for (const key of new Set(rows.map((row) => row.case))) {
    const group = rows.filter((row) => row.case === key);
    const item = { n: group.length };
    for (const field of fields) {
      if (group.every((row) => field in row)) item[field] = stats(group.map((row) => row[field]));
    }
    for (const field of ['submit', 'readback', 'mesh', 'install', 'png']) {
      item[field] = stats(group.map((row) => row.times[field]));
    }
    summary[key] = item;
  }
  return summary;
}

class Run {
  constructor(args, side, scratch) {
    this.args = args;
    this.side = side;
    this.command = [
      resolve(args[side]),
      '--scene',
      join(args.site, 'original'),
      '--script',
      args.script,
      '--jar',
      args.jar,
      '--gpu',
      args.gpu,
      '--serve',
    ];
    this.scratch = scratch;
    this.shot = join(scratch, 'frame.png');
    this.rows = [];
    this.launches = [];
  }

  async server(preload, work) {
    const command = [...this.command];
    if (preload) {
      const file = join(this.scratch, 'palette.json');
      const changes = MATERIALS.slice(0, preload).map((material, i) => [...span(i)[0], material]);
      writeFileSync(file, JSON.stringify({ changes }));
      command.push('--palette', file);
    }
    this.start = performance.now();
    const { editor, init, close } = await serve(command);
    try {
      this.last = this.start;
      this.editor = editor;
      this.launches.push({ preload, startupMs: ms(this.start), init });
      await this.capture(preload ? 'preload' + preload + '.first' : 'first', [], { palette: preload, first: true });
      if (work) await work();
    } finally {
      await close();
    }
  }

  async capture(
    name,
    commands = [],
    { camera = 0, brick = false, palette = 0, added = 0, pause = 0, first = false, full = false } = {},
  ) {
    // Include hashing and logging of the previous sample in the idle gap.
    const remaining = pause - ms(this.last);
    if (remaining > 0) await sleep(Math.ceil(remaining));
    const begin = performance.now();
    const gapMs = begin - this.last;
    const actions = [];
    for (const command of commands) {
      const { result, elapsedMs } = await ask(this.editor, command);
      actions.push({ command, result, elapsedMs });
    }
    const actionMs = ms(begin);
    const frame = { ...FRAME, camera: CAMERAS[camera], encode: true };
    const { result, state } = await ask(this.editor, { op: 'preview', frame, path: this.shot, full });
    this.last = performance.now();
    const png = readFileSync(this.shot);
    const sha256 = digest(png);
    const image = 'frames/' + sha256 + '.png';
    const target = join(this.args.out, image);
    if (!existsSync(target)) writeFileSync(target, png, { flag: 'wx' });
    // UV placement can differ across atlas sizes. Compare only images with
    // the same palette, fascia, roof and camera, including forced remeshes.
    const key = 'p' + palette + '-fascia' + added + '-' + (brick ? 'brick' : 'copper') + '-camera' + camera;
    const wallMs = this.last - begin;
    const row = {
      ...result,
      case: name,
      key,
      sha256,
      image,
      actions,
      pauseMs: pause,
      actionMs,
      gapMs,
      wallMs,
      endToReadbackMs: wallMs - result.times.png,
      throughReadbackMs: result.totalMs - result.times.png,
      state,
      launch: this.launches.length - 1,
    };
    if (first) row.launchToPngMs = this.last - this.start;
    // Keep every sample, even if a later check finds a pixel difference.
    writeFileSync(this.log, JSON.stringify(row) + '\n');
    this.rows.push(row);
  }

  async resident() {
    await this.capture('roof.first', [roof(true)], { brick: true });
    await this.capture('roof.restore', [roof(false)]);
    for (let i = 0; i < this.args.runs; i++) {
      const brick = i % 2 === 0;
      await this.capture('roof.warm', [roof(brick)], { brick });
    }
    if (this.args.runs % 2) await this.capture('roof.restore', [roof(false)]);
    const delays = [[310, this.args.idle_runs]];
    if (!this.args.pairs) delays.push([1000, this.args.long_runs]);
    for (const [pause, count] of delays) {
      console.log(this.side + ': ' + count + ' views and edits after ' + pause + ' ms idle');
      for (let i = 0; i < count; i++) await this.capture('view.idle' + pause, [], { camera: (i + 1) % 2, pause });
      if (count % 2) await this.capture('view.restore');
      for (let i = 0; i < count; i++) {
        const brick = i % 2 === 0;
        await this.capture('roof.idle' + pause, [roof(brick)], { brick, pause });
      }
      if (count % 2) await this.capture('roof.restore', [roof(false)]);
    }
    if (this.args.pairs) return;
    console.log(this.side + ': ' + this.args.expired_runs + ' views after the default window expires');
    for (let i = 0; i < this.args.expired_runs; i++) {
      await this.capture('view.idle3100', [], { camera: (i + 1) % 2, pause: 3100 });
    }
    if (this.args.expired_runs % 2) await this.capture('view.restore');
    for (let i = 0; i < this.args.material_runs; i++) {
      await this.capture('stateOnly', [{ op: 'begin' }, paint(0, STATE_ONLY)], { added: 'stairs' });
      await this.capture('stateOnly.full', [], { added: 'stairs', full: true });
      await this.capture('stateOnly.rollback', [{ op: 'rollback' }]);
      for (let index = 0; index < MATERIALS.length; index++) {
        const actions = index === 0 ? [{ op: 'begin' }, roof(true)] : [];
        await this.capture('append' + (index + 1), [...actions, paint(index)], {
          brick: true,
          palette: index + 1,
          added: index + 1,
        });
      }
      await this.capture('rollback', [{ op: 'rollback' }]);
    }
  }

  async preloaded(size) {
    await this.server(size, async () => {
      const previous = Array.from({ length: size - 1 }, (_, i) => paint(i));
      const prefix = 'preload' + size + '.';
      const options = { palette: size, brick: true, added: size };
      await this.capture(prefix + 'prior', [{ op: 'begin' }, roof(true), ...previous], { ...options, added: size - 1 });
      await this.capture(prefix + 'edit', [paint(size - 1)], options);
      await this.capture(prefix + 'full', [], { ...options, full: true });
      await this.capture(prefix + 'rollback', [{ op: 'rollback' }], { palette: size });
    });
  }

  async run() {
    console.log(this.side + ': ' + this.command[0]);
    for (let i = 1; i < this.args.cold_runs; i++) await this.server(0);
    await this.server(0, () => this.resident());
    for (let size = 1; size <= MATERIALS.length; size++) await this.preloaded(size);
  }

  result() {
    console.log(this.side + ': ' + this.rows.length + ' frames on ' + this.rows[0].adapter);
    return { executable: this.command[0], launches: this.launches, samples: this.rows, summary: summarize(this.rows) };
  }
}

async function measure(args, scratch) {
  const tests = ['before', 'after'].filter((side) => args[side]).map((side) => new Run(args, side, scratch));
  try {
    for (const run of tests) run.log = openSync(join(args.out, run.side + '.jsonl'), 'wx');
    if (args.pairs) {
      // Alternate launch order to reduce thermal and background drift.
      for (let i = 0; i < args.pairs; i++) {
        for (const run of i % 2 ? [...tests].reverse() : tests) await run.server(0, () => run.resident());
      }
    } else {
      for (const run of tests) await run.run();
    }
    return Object.fromEntries(tests.map((run) => [run.side, run.result()]));
  } finally {
    for (const run of tests) if (run.log !== undefined) closeSync(run.log);
  }
}

export function verify(runs, pairedOnly = false) {
  const images = new Map();
  const errors = [];
  const adapters = new Set();
  for (const [side, run] of Object.entries(runs)) {
    for (const [i, row] of run.samples.entries()) {
      const label = side + '[' + i + '] ' + row.case + ': ';
      const { key, sha256 } = row;
      adapters.add(row.adapter);
      if (!images.has(key)) images.set(key, sha256);
      if (!/^[\da-f]{64}$/.test(sha256)) errors.push(label + 'missing or invalid frame hash');
      if (images.get(key) !== sha256) errors.push(label + key + ' has ' + sha256 + ', expected ' + images.get(key));
      if (row.case.startsWith('roof.') && row.changed !== 181) errors.push(label + 'expected 181 changed blocks');
      if (row.case.startsWith('view.') && row.dirty !== 0)
        errors.push(label + 'camera change unexpectedly remeshed sections');
      if (['first', 'rollback'].includes(row.case) && row.state.changes !== 29790)
        errors.push(label + 'wrong original design');
      if (side === 'after') {
        const append = row.case.startsWith('append');
        if (row.case === 'stateOnly' || append) {
          if (row.mode !== 'incremental' || !(row.dirty < row.sections))
            errors.push(label + 'registration rebuilt the scene');
          if (row.registered !== 1) errors.push(label + 'expected one new state, got ' + row.registered);
          if (row.atlasChanged !== append) errors.push(label + 'unexpected atlas change flag');
        }
        if (row.case.endsWith('.edit') && row.registered !== 0)
          errors.push(label + 'preloaded material registered twice');
        if (
          row.case === 'rollback' &&
          (row.mode !== 'incremental' || row.atlasChanged !== true || row.registered !== 0)
        ) {
          errors.push(label + 'rollback did not restore the resident atlas');
        }
      }
    }
  }
  if (adapters.size !== 1 || adapters.has(undefined)) errors.push('adapter mismatch ' + [...adapters].join(', '));
  if (runs.before && runs.after) {
    const keys = (run) => new Set(run.samples.map((row) => row.key));
    const before = keys(runs.before),
      after = keys(runs.after);
    if (before.size !== after.size || ![...before].every((key) => after.has(key))) {
      errors.push('not all camera, palette and design combinations were compared');
    }
  }
  function visible(a, b, label) {
    if (!images.has(a) || !images.has(b)) errors.push('missing frames for ' + label);
    else if (images.get(a) === images.get(b)) errors.push(label + ' was invisible');
  }
  visible('p0-fascia0-brick-camera0', 'p0-fascia0-copper-camera0', 'roof edit');
  if (!pairedOnly) {
    visible('p0-fasciastairs-copper-camera0', 'p0-fascia0-copper-camera0', 'state-only edit');
    for (let size = 1; size <= MATERIALS.length; size++) {
      const prefix = 'p' + size + '-fascia';
      visible(prefix + (size - 1) + '-brick-camera0', prefix + size + '-brick-camera0', 'material ' + size);
    }
  }
  return { ok: errors.length === 0, errors, hashes: Object.fromEntries(images) };
}

function parse(argv) {
  const text = { type: 'string' };
  const flags = Object.fromEntries(Object.keys(COUNTS).map((k) => [k.replaceAll('_', '-'), text]));
  const { values } = parseArgs({
    args: argv,
    options: {
      before: text,
      after: text,
      reference: text,
      gpu: text,
      site: text,
      script: text,
      jar: text,
      out: text,
      pairs: text,
      quick: { type: 'boolean' },
      help: { type: 'boolean', short: 'h' },
      ...flags,
    },
  });
  if (values.help) return null;
  for (const key of ['gpu', 'jar', 'out']) if (!values[key]) throw new Error('missing --' + key);
  const args = {
    before: values.before ?? null,
    after: values.after ?? null,
    reference: values.reference ?? null,
    gpu: values.gpu,
    site: values.site ?? 'results/district',
    script: realpathSync(values.script ?? SCRIPT),
    jar: values.jar,
    out: values.out,
    pairs: 0,
    quick: values.quick ?? false,
  };
  function integer(key, fallback) {
    const raw = values[key];
    if (raw === undefined) return fallback;
    const number = Number(raw);
    if (!/^[+-]?\d+$/.test(raw) || !Number.isSafeInteger(number)) throw new Error('--' + key + ' expects an integer');
    return number;
  }
  args.pairs = integer('pairs', 0);
  if (args.pairs < 0 || (args.pairs && !(args.before && args.after)))
    throw new Error('--pairs needs a positive count and both executables');
  if (!args.before && !args.after) throw new Error('supply --before and/or --after');
  if (args.reference && args.before) throw new Error('use --reference in place of --before');
  for (const [key, counts] of Object.entries(COUNTS)) {
    args[key] = integer(key.replaceAll('_', '-'), counts[args.quick ? 1 : 0]);
    if (args[key] < 1) throw new Error(key + ' must be positive');
  }
  return args;
}

// Canonicalize existing ancestors, including directory links and junctions,
// before creating anything in the requested output tree.
function canonical(path) {
  let ancestor = resolve(path);
  const rest = [];
  while (!existsSync(ancestor)) {
    if (dirname(ancestor) === ancestor) throw new Error('no accessible parent for ' + path);
    rest.push(basename(ancestor));
    ancestor = dirname(ancestor);
  }
  return join(realpathSync(ancestor), ...rest.reverse());
}

function destination(args) {
  const out = canonical(args.out);
  for (const dir of ['original', 'built']) {
    const rel = relative(canonical(join(args.site, dir)), out);
    if (!isAbsolute(rel) && rel !== '..' && !rel.startsWith('..' + sep)) {
      throw new Error('output may not be inside either snapshot');
    }
  }
  for (let p = dirname(out); ; p = dirname(p)) {
    if (statSync(join(p, 'level.dat'), { throwIfNoEntry: false })?.isFile()) {
      throw new Error('output may not be inside a Minecraft world');
    }
    if (dirname(p) === p) break;
  }
  return out;
}

function show(runs) {
  const cases = [
    'first',
    'roof.warm',
    'view.idle310',
    'roof.idle310',
    'view.idle1000',
    'roof.idle1000',
    'view.idle3100',
    'stateOnly',
    'append1',
    'append2',
    'append3',
    'rollback',
  ];
  for (const name of cases) {
    if (!Object.values(runs).every((run) => run.summary[name])) continue;
    const field = name === 'first' || name.startsWith('view.') ? 'throughReadbackMs' : 'endToReadbackMs';
    let line = name + ' ' + field + ' (P50 / P95)';
    for (const [side, run] of Object.entries(runs)) {
      const s = run.summary[name][field];
      line += '  ' + side + ' ' + s.p50.toFixed(3) + ' / ' + s.p95.toFixed(3);
      if (name.includes('idle')) line += ', max ' + s.max.toFixed(3) + ', >100ms ' + s.over100;
    }
    console.log(line);
  }
}

async function main(argv) {
  let args, out;
  try {
    args = parse(argv);
    if (!args) {
      console.log(HELP);
      return;
    }
    out = destination(args);
  } catch (error) {
    console.error(error.message + '\n' + HELP);
    process.exitCode = 2;
    return;
  }
  const runs = {};
  if (args.reference) {
    const prior = JSON.parse(readFileSync(join(args.reference, 'samples.json'), 'utf8'));
    if (!prior.runs?.before) throw new Error('--reference requires a previous --before report');
    runs.before = prior.runs.before;
  }
  mkdirSync(dirname(out), { recursive: true });
  mkdirSync(out);
  mkdirSync(join(out, 'frames'));
  const scratch = mkdtempSync(join(out, 'preview-'));
  try {
    Object.assign(runs, await measure({ ...args, out }, scratch));
  } finally {
    // Only the private temporary directory created above contains transient files.
    rmSync(scratch, { recursive: true, force: true });
  }
  const checks = verify(runs, Boolean(args.pairs));
  const report = { options: args, materials: MATERIALS, stateOnly: STATE_ONLY, cameras: CAMERAS, runs, checks };
  writeFileSync(join(out, 'samples.json'), JSON.stringify(report, null, 2), { flag: 'wx' });
  show(runs);
  if (!checks.ok) throw new Error(checks.errors.join('\n'));
  console.log('Verified ' + Object.keys(checks.hashes).length + ' distinct states. Samples in ' + out);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    await main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
