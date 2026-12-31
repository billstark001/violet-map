import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { evaluate, referenceKeys } from './evaluate.mjs';
import { engines, rustProbe } from './rust.mjs';
import { gridKeys, predict, seedText, settingsSeed } from './grid.mjs';

const usage = `node scripts/seed-terrain/run.mjs <command> [--engine rust|wasm|chromium|java] [--client DIR] [--settings FILE] [--out FILE]
  predict    [--x=-32 --z=-32 --size 64 --step 8 --method slope|final]
  evaluate   --reference FILE
  compare    --client DIR [--reference FILE | --x=0 --z=0 --size 512] [--browser]
  benchmark  [--reference FILE | --x=0 --z=0 --size 512] [--step 8]
Read a signed 64-bit decimal seed from stdin unless --settings points to world_gen_settings.dat.
Build the Rust crate first. A client directory selects the optional Java 26.4.1 reference (JDK 25).
Output goes to stdout or a new file. See docs/seed-terrain-prediction.md.`;

async function readSeed(settings) {
  if (settings) {
    if (!existsSync(new URL('../../packages/core/dist/nbt.js', import.meta.url)))
      throw new Error(
        'Build @violet-map/core before reading generation settings. See docs/seed-terrain-prediction.md.',
      );
    const { parseNbt } = await import('../../packages/core/dist/nbt.js');
    return settingsSeed(parseNbt(readFileSync(settings)));
  }
  if (process.stdin.isTTY) throw new Error('Pipe a seed on stdin or supply --settings.');
  return seedText(readFileSync(0, 'utf8'));
}

function javaProbe(client, seed, mode, keys) {
  const jar = resolve(client, '26.4.1.jar');
  const libs = resolve(client, 'libs26.4.1');
  if (!existsSync(jar) || !existsSync(libs)) throw new Error('Missing 26.4.1 client or libraries. See --help.');
  const cwd = mkdtempSync(join(tmpdir(), 'violet-seed-terrain-'));
  try {
    // Isolate the client's bootstrap logs, compiled classes and sample files.
    const cp = [jar, join(libs, '*'), cwd].join(delimiter);
    const run = (tool, args, input) => {
      const proc = spawnSync(tool, args, { cwd, input, encoding: 'utf8', windowsHide: true });
      if (proc.error) throw new Error('Could not start ' + tool + ' (' + proc.error.code + '). Check JDK 25 on PATH.');
      if (proc.status !== 0) {
        if (tool === 'javac') process.stderr.write(proc.stderr);
        const failure =
          /java\.lang\.IllegalStateException: (No positive density|No non-positive density|Non-finite density|Unexpected Overworld|Expected Minecraft)[^\r\n]*/.exec(
            proc.stderr,
          );
        if (failure) throw new Error(failure[0]);
        throw new Error(tool + ' failed. Check the pinned client, JDK 25 and input coordinates.');
      }
      return proc.stderr;
    };
    run('javac', [
      '-proc:none',
      '-encoding',
      'UTF-8',
      '-cp',
      cp,
      '-d',
      cwd,
      join(import.meta.dirname, 'SurfaceProbe.java'),
    ]);
    writeFileSync(join(cwd, 'coordinates.csv'), keys.join('\n') + '\n');
    const log = run(
      'java',
      [
        '-Xmx1300m',
        '-Djava.awt.headless=true',
        '-Djava.io.tmpdir=' + cwd,
        '-cp',
        cp,
        'SurfaceProbe',
        mode,
        'coordinates.csv',
        'samples.csv',
      ],
      seed + '\n',
    );
    const csv = readFileSync(join(cwd, 'samples.csv'), 'utf8');
    return { output: csv, initMs: Number(/initMs=([\d.]+)/.exec(log)?.[1]) };
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

function samplesFromCsv(csv, keys) {
  const [header, ...rows] = csv.trimEnd().split(/\r?\n/);
  const fields = header.split(',');
  if (rows.length !== keys.length) throw new Error('Incomplete sampler output.');
  const samples = new Map();
  for (const [i, row] of rows.entries()) {
    const values = row.split(',');
    const point = Object.fromEntries(
      fields.map((field, j) => [field, field === 'biome' ? values[j] : Number(values[j])]),
    );
    if (point.x + ',' + point.z !== keys[i] || values.length !== fields.length)
      throw new Error('Unexpected sampler output.');
    samples.set(keys[i], point);
  }
  return samples;
}

function comparison(expected, actual) {
  const mismatches = { macro: 0, pre: 0, slope: 0, density: 0, wrong: 0, biome: 0 };
  for (const [k, a] of expected) {
    const b = actual.get(k);
    for (const f of Object.keys(mismatches)) if (a[f] !== b[f]) mismatches[f]++;
  }
  return mismatches;
}

async function main() {
  const { positionals, values: v } = parseArgs({
    allowPositionals: true,
    options: {
      ...Object.fromEntries(
        ['engine', 'client', 'out', 'reference', 'settings', 'x', 'z', 'size', 'step', 'method'].map((k) => [
          k,
          { type: 'string' },
        ]),
      ),
      help: { type: 'boolean', short: 'h' },
      browser: { type: 'boolean' },
    },
  });
  if (v.help) {
    console.log(usage);
    return;
  }
  const [command] = positionals;
  if (positionals.length !== 1 || !['predict', 'evaluate', 'benchmark', 'compare'].includes(command))
    throw new Error(usage);
  if (Object.values(v).some((arg) => typeof arg === 'string' && !arg.trim()))
    throw new Error('Options require nonempty values.');
  const engine = v.engine ?? (v.client ? 'java' : 'rust');
  const compare = command === 'compare';
  if (!engines.includes(engine) || (compare && v.engine) || (!compare && v.browser)) throw new Error(usage);
  if ((engine === 'java' || compare) && !v.client) throw new Error('The Java reference needs --client DIR.');
  if (engine !== 'java' && v.client) throw new Error('Only the Java reference uses --client.');
  if (v.out && existsSync(v.out)) throw new Error('Choose a new output file.');
  if (command === 'evaluate' && !v.reference) throw new Error('Evaluation requires --reference.');
  if (command === 'predict' && v.reference) throw new Error('Prediction does not use a reference.');
  if (command !== 'predict' && v.method !== undefined) throw new Error('Only prediction selects one method.');
  if (v.reference && [v.x, v.z, v.size].some((x) => x !== undefined))
    throw new Error('Reference patches supply the bounds.');
  if ((command === 'evaluate' || compare) && v.step !== undefined)
    throw new Error('Evaluation compares all sampling steps.');
  const method = v.method ?? 'slope';
  if (!['slope', 'final'].includes(method)) throw new Error('Expected --method slope or final.');
  const benchmark = command === 'benchmark';
  const x = Number(v.x ?? (benchmark || compare ? 0 : -32)),
    z = Number(v.z ?? (benchmark || compare ? 0 : -32));
  const size = Number(v.size ?? (benchmark || compare ? 512 : 64)),
    step = compare ? 4 : Number(v.step ?? 8);
  const reference = v.reference ? JSON.parse(readFileSync(v.reference, 'utf8')) : null;
  if (v.reference && !reference) throw new Error('Expected a reference from collect.mjs.');
  const keys = reference ? referenceKeys(reference, benchmark ? step : 4) : gridKeys(x, z, size, step);
  const seed = await readSeed(v.settings);
  let result;
  if (compare) {
    const base = samplesFromCsv(javaProbe(v.client, seed, 'evaluate', keys).output, keys);
    const report = {
      nodes: keys.length,
      mismatches: {},
      accuracy: reference ? { java: evaluate(base, reference) } : undefined,
    };
    for (const name of v.browser ? ['rust', 'wasm', 'chromium'] : ['rust', 'wasm']) {
      const data = await rustProbe(name, seed, ['evaluate'], keys);
      const samples = samplesFromCsv(data.output, keys);
      report.mismatches[name] = comparison(base, samples);
      if (Object.values(report.mismatches[name]).some((n) => n > 0)) process.exitCode = 1;
      if (reference) report.accuracy[name] = evaluate(samples, reference);
    }
    result = JSON.stringify(report) + '\n';
  } else {
    const area = { x, z, size, step, method };
    const prediction = command === 'predict';
    const args = prediction ? [method, x, z, size, step] : [command];
    const { output, initMs } =
      engine === 'java'
        ? javaProbe(v.client, seed, args[0], keys)
        : await rustProbe(engine, seed, args, prediction ? [] : keys);
    if (benchmark) {
      if (Number.isFinite(initMs)) console.error('initMs=' + initMs.toFixed(3));
      result = output;
    } else if (prediction && engine !== 'java') {
      result = output.trimEnd() + '\n';
    } else {
      const samples = samplesFromCsv(output, keys);
      result = JSON.stringify(prediction ? predict(samples, area) : evaluate(samples, reference)) + '\n';
    }
  }
  if (v.out) writeFileSync(v.out, result, { flag: 'wx', mode: 0o600 });
  else process.stdout.write(result);
}

main().catch((error) => {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
});
