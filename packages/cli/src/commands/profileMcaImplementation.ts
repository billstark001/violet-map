import { profileOptions, type ProfileInput, type ProfileOptions } from './profileMcaInput.js';
import fs from 'node:fs/promises';
import path from 'node:path';
import { performance } from 'node:perf_hooks';
import { getRegionChunkRecord } from '@violet-map/core/region';
import { loadCapability } from '../capabilities.js';
import { loadAssetBundleFromDirs, loadBlockInfo } from './assetInput.js';
import { printSummaryTable, summarize, timed, type TimedMeshStats } from './report.js';
import { resolvePath } from './paths.js';

const { createAnalysis } = await loadCapability('@violet-renderer/wasm/analysis');

export async function runProfileMca(input: ProfileInput) {
  const opts = profileOptions(input);
  const setupStart = performance.now();
  const [blockInfo, bundle] = await Promise.all([
    loadBlockInfo(opts.blockInfo),
    opts.assetDirs.length ? loadAssetBundleFromDirs(opts.assetDirs) : Promise.resolve({ blockstates: {}, models: {} }),
  ]);
  const analysis = createAnalysis({ bundle, blockInfo });
  try {
    await profile(opts, analysis, setupStart);
  } finally {
    analysis.free();
  }
}

async function profile(opts: ProfileOptions, analysis: ReturnType<typeof createAnalysis>, setupStart: number) {
  const parseStart = performance.now();
  const bytes = await fs.readFile(opts.region);
  const entries = new Map<string, { x: number; z: number; occupied: number }>();
  for (let i = 0; i < 1024; i++) {
    const record = getRegionChunkRecord(bytes, i % 32, i >> 5);
    if (!record) continue;
    const [x, z, occupied] = analysis.stage(record.payload);
    entries.set(`${x},${z}`, { x, z, occupied });
  }
  const parseMs = performance.now() - parseStart;
  const distance = ({ x, z }: { x: number; z: number }) => (x - opts.centerX) ** 2 + (z - opts.centerZ) ** 2;
  const columns = [...entries.values()]
    .filter(({ occupied }) => occupied)
    .sort((a, b) => distance(a) - distance(b))
    .slice(0, opts.limit);
  const lightStart = performance.now();
  analysis.prepare(Int32Array.from(columns.flatMap(({ x, z }) => [x, z])), opts.hasSkyLight);
  const lightMs = performance.now() - lightStart;
  const setupMs = performance.now() - setupStart;

  console.log(`region: ${opts.region}`);
  console.log(`columns parsed: ${entries.size}, selected: ${columns.length}, rounds: ${opts.rounds}`);
  console.log('WASM: light includes selected columns and neighbors, height reads cached values in batches of 256');
  console.log(`setup: ${setupMs.toFixed(2)}ms (parse ${parseMs.toFixed(2)}ms, light ${lightMs.toFixed(2)}ms)`);
  if (!opts.assetDirs.length) console.log('assets: none supplied; full mesh uses missing-cube fallback models');

  const samples = new Map<string, TimedMeshStats[]>();
  const addSample = (label: string, sample: TimedMeshStats) => {
    const list = samples.get(label) ?? [];
    list.push(sample);
    samples.set(label, list);
  };

  for (let round = 0; round < opts.rounds; round++) {
    for (const { x, z } of columns) {
      for (const step of [0, 1, 2, 4, 8]) {
        const {
          value: [vertices, indices, sections],
          ms,
        } = timed(() => analysis.mesh(x, z, step));
        addSample(step === 0 ? 'full' : `lod${step}`, { vertices, indices, sections, ms });
        if (step === 0) {
          const height = timed(() => analysis.heights(x, z));
          addSample('height', { vertices: height.value.length, indices: 0, sections: 0, ms: height.ms });
        }
      }
    }
  }

  const summaries = [...samples.entries()].map(([label, values]) => summarize(label, values));
  printSummaryTable(summaries);

  if (opts.out) {
    const out = resolvePath(opts.out);
    await fs.mkdir(path.dirname(out), { recursive: true });
    await fs.writeFile(
      out,
      `${JSON.stringify(
        {
          region: opts.region,
          engine: '@violet-renderer/wasm',
          measurements: { light: 'prepare selected columns and neighbors', height: 'read 256 cached heights' },
          options: opts,
          setup: { totalMs: setupMs, parseMs, lightMs, columns: entries.size, selected: columns.length },
          summaries,
        },
        null,
        2,
      )}\n`,
    );
    console.log(`\nwrote ${out}`);
  }
}
