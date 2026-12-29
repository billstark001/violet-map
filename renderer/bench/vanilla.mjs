// Compare resident renderer builds with identical inputs and rotated request order.
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { existsSync, writeFileSync } from 'node:fs';
import { createInterface } from 'node:readline';
import { parseArgs } from 'node:util';

const help = [
  'Usage: node bench/vanilla.mjs --exe PATH [--exe PATH ...] [options] -- <renderer arguments>',
  '  --exe PATH       repeat for each build, baseline first',
  '  --warmup N       untimed rounds per mode (default 6)',
  '  --full N         full remesh rounds (default 60)',
  '  --view N         view-only rounds (default 100)',
  '  --starts N       extra fresh processes per build to time the first PNG (default 0)',
  '  --out PATH       save stats and raw timings to a new JSON file',
].join('\n');

function options(argv) {
  const split = argv.indexOf('--');
  const { values } = parseArgs({
    args: split < 0 ? argv : argv.slice(0, split),
    options: {
      help: { type: 'boolean', short: 'h' },
      exe: { type: 'string', multiple: true },
      out: { type: 'string' },
      warmup: { type: 'string', default: '6' },
      full: { type: 'string', default: '60' },
      view: { type: 'string', default: '100' },
      starts: { type: 'string', default: '0' },
    },
  });
  if (values.help) return values;
  if (!values.exe?.length || split < 0) throw new Error(help);
  for (const key of ['warmup', 'full', 'view', 'starts']) {
    const n = Number(values[key]);
    if (!/^\d+$/.test(values[key]) || !Number.isSafeInteger(n) || (n === 0 && (key === 'full' || key === 'view'))) {
      throw new Error('invalid sample count for --' + key);
    }
    values[key] = n;
  }
  const args = argv.slice(split + 1);
  if (args.some((arg) => ['--prepare', '--output', '--audit'].includes(arg))) {
    throw new Error('this benchmark needs the resident renderer protocol');
  }
  if (values.out && existsSync(values.out)) throw new Error('output file already exists');
  return { ...values, args };
}

async function launch(exe, args, env) {
  const child = spawn(exe, args, { env, stdio: ['pipe', 'pipe', 'inherit'], windowsHide: true });
  await once(child, 'spawn');
  const ended = once(child, 'close');
  // EOF also covers an early exit during a request. Report the process
  // status below, without letting EPIPE interrupt cleanup of other builds.
  child.stdin.on('error', () => child.stdout.destroy());
  const reader = createInterface({ input: child.stdout, crlfDelay: Infinity });
  const lines = reader[Symbol.asyncIterator]();
  return {
    async receive(request) {
      if (request) child.stdin.write(request);
      const line = await lines.next();
      if (line.done) {
        child.stdin.end();
        const [code, signal] = await ended;
        throw new Error(exe + ' exited with ' + (signal ?? code));
      }
      const reply = JSON.parse(line.value);
      if ('error' in reply) throw new Error(reply.error);
      return reply;
    },
    async close() {
      child.stdin.end();
      const [code, signal] = await ended;
      reader.close();
      if (code !== 0) throw new Error(exe + ' exited with ' + (signal ?? code));
    },
  };
}

function median(values) {
  const middle = (values.length - 1) / 2;
  return (values[Math.floor(middle)] + values[Math.ceil(middle)]) / 2;
}

function summarize(label, names, groups) {
  // Pair before sorting, otherwise the ratios no longer compare the same round.
  for (const [i, group] of groups.entries()) {
    const ratios = group.map((ms, j) => ms / groups[0][j]).sort((a, b) => a - b);
    const sorted = [...group].sort((a, b) => a - b);
    const p95 = sorted[Math.ceil(sorted.length * 0.95) - 1];
    console.log(
      label,
      names[i],
      ' P50',
      median(sorted).toFixed(3),
      'ms  P95',
      p95.toFixed(3),
      'ms  paired ratio',
      median(ratios).toFixed(3),
    );
  }
}

async function measure(servers, opts, mode) {
  const request = JSON.stringify({ mode, encode: false }) + '\n';
  const samples = servers.map(() => []);
  for (let i = -opts.warmup; i < opts[mode]; i++) {
    for (let j = 0; j < servers.length; j++) {
      // Match Euclidean modulo during negative-index warmup rounds.
      const k = (((i + j) % servers.length) + servers.length) % servers.length;
      const frame = await servers[k].receive(request);
      if (frame.mode !== mode || frame.output !== null) throw new Error('unexpected frame');
      if (i >= 0) samples[k].push(frame.times);
    }
  }
  for (const field of mode === 'full' ? ['mesh', 'total'] : ['total']) {
    summarize(
      mode + '.' + field,
      opts.exe,
      samples.map((frames) => frames.map((t) => t[field])),
    );
  }
  return samples;
}

async function main() {
  const opts = options(process.argv.slice(2));
  if (opts.help) return console.log(help);
  const env = { ...process.env, RAYON_NUM_THREADS: process.env.RAYON_NUM_THREADS ?? '4' };
  const results = { threads: env.RAYON_NUM_THREADS, builds: opts.exe, stats: [], warmup: opts.warmup };
  if (opts.starts) {
    results.starts = opts.exe.map(() => []);
    results.first = opts.exe.map(() => []);
    for (let i = 0; i < opts.starts; i++) {
      for (let j = 0; j < opts.exe.length; j++) {
        const k = (i + j) % opts.exe.length;
        // Include launch, PNG transfer and parsing. Preserve OS and driver caches.
        const begin = performance.now();
        const server = await launch(opts.exe[k], opts.args, env);
        try {
          const { first } = await server.receive();
          results.starts[k].push(performance.now() - begin);
          if (!first?.output) throw new Error('expected an encoded first frame');
          results.first[k].push(first.times);
        } finally {
          await server.close();
        }
      }
    }
    summarize('first.png', opts.exe, results.starts);
    summarize(
      'first.render',
      opts.exe,
      results.first.map((group) => group.map((t) => t.total)),
    );
  }
  const servers = [];
  try {
    for (const exe of opts.exe) {
      const server = await launch(exe, opts.args, env);
      servers.push(server);
      const { stats } = await server.receive();
      console.log(
        exe,
        stats.gpu,
        stats.blocks,
        'blocks,',
        stats.triangles,
        'triangles,',
        stats.sceneGpuBytes,
        'GPU bytes',
      );
      for (const field of ['gpu', 'backend', 'width', 'height', 'blocks', 'sections']) {
        if (results.stats.length && stats[field] !== results.stats[0][field]) {
          throw new Error('mismatched ' + field);
        }
      }
      results.stats.push(stats);
    }
    for (const mode of ['full', 'view']) results[mode] = await measure(servers, opts, mode);
  } finally {
    await Promise.all(servers.map((server) => server.close()));
  }
  if (opts.out) writeFileSync(opts.out, JSON.stringify(results), { flag: 'wx' });
}

main().catch((error) => {
  console.error(error.message);
  process.exitCode = 1;
});
