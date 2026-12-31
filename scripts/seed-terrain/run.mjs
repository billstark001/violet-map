import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join, resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { evaluate, referenceKeys } from './evaluate.mjs';
import { gridKeys, predict, seedText, settingsSeed } from './grid.mjs';

const usage = `node scripts/seed-terrain/run.mjs <command> --client DIR [--settings FILE] [--out FILE]
  predict    [--x=-32 --z=-32 --size 64 --step 8 --method slope|final]
  evaluate   --reference FILE
  benchmark  [--reference FILE | --x=0 --z=0 --size 512] [--step 8]
Read a signed 64-bit decimal seed from stdin unless --settings points to world_gen_settings.dat.
Prepare DIR with node renderer/tools/client-libs.mjs 26.4.1 DIR. Requires JDK 25.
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

function probe(client, seed, mode, keys) {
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
    if (mode === 'benchmark') {
      const init = /initMs=[\d.]+/.exec(log);
      if (init) console.error(init[0]);
      return csv;
    }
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
  } finally {
    rmSync(cwd, { recursive: true, force: true });
  }
}

async function main() {
  const { positionals, values: v } = parseArgs({
    allowPositionals: true,
    options: {
      ...Object.fromEntries(
        ['client', 'out', 'reference', 'settings', 'x', 'z', 'size', 'step', 'method'].map((k) => [
          k,
          { type: 'string' },
        ]),
      ),
      help: { type: 'boolean', short: 'h' },
    },
  });
  if (v.help) {
    console.log(usage);
    return;
  }
  const [command] = positionals;
  if (positionals.length !== 1 || !['predict', 'evaluate', 'benchmark'].includes(command) || !v.client)
    throw new Error(usage);
  if (Object.values(v).some((arg) => typeof arg === 'string' && !arg.trim()))
    throw new Error('Options require nonempty values.');
  if (v.out && existsSync(v.out)) throw new Error('Choose a new output file.');
  if (command === 'evaluate' && !v.reference) throw new Error('Evaluation requires --reference.');
  if (command === 'predict' && v.reference) throw new Error('Only evaluation and benchmarking use a reference.');
  if (command !== 'predict' && v.method !== undefined) throw new Error('Only prediction selects one method.');
  if (v.reference && [v.x, v.z, v.size].some((x) => x !== undefined))
    throw new Error('Reference patches supply the bounds.');
  if (command === 'evaluate' && v.step !== undefined) throw new Error('Evaluation compares all sampling steps.');
  const method = v.method ?? 'slope';
  if (!['slope', 'final'].includes(method)) throw new Error('Expected --method slope or final.');
  const benchmark = command === 'benchmark';
  const x = Number(v.x ?? (benchmark ? 0 : -32)),
    z = Number(v.z ?? (benchmark ? 0 : -32));
  const size = Number(v.size ?? (benchmark ? 512 : 64)),
    step = Number(v.step ?? 8);
  const reference = v.reference ? JSON.parse(readFileSync(v.reference, 'utf8')) : null;
  if (v.reference && !reference) throw new Error('Expected a reference from collect.mjs.');
  const keys = reference ? referenceKeys(reference, benchmark ? step : 4) : gridKeys(x, z, size, step);
  const seed = await readSeed(v.settings);
  const samples = probe(v.client, seed, command === 'predict' ? method : command, keys);
  const result = benchmark
    ? samples
    : JSON.stringify(reference ? evaluate(samples, reference) : predict(samples, { x, z, size, step, method })) + '\n';
  if (v.out) writeFileSync(v.out, result, { flag: 'wx', mode: 0o600 });
  else process.stdout.write(result);
}

main().catch((error) => {
  console.error(error.message);
  process.exitCode = 1;
});
