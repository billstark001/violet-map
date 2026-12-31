import { gridKeys, interpolate, WATER_Y } from './grid.mjs';

// Only coordinates cross into the sampler. A step-4 lattice also contains the
// complete step-8 and step-16 lattices for every aligned reference patch.
export function referenceKeys(reference, step) {
  const { patches, points } = reference;
  if (!Array.isArray(patches) || !patches.length || !points || !Object.keys(points).length)
    throw new Error('Expected a nonempty reference from collect.mjs.');
  const keys = new Set();
  for (const { x, z } of patches) {
    if (x % 64 || z % 64) throw new Error('Reference patches must align to 64 blocks.');
    for (const key of gridKeys(x, z, 64, step)) keys.add(key);
  }
  for (const [key, point] of Object.entries(points)) {
    const [x, z] = key.split(',').map(Number);
    const p = patches[point.patch];
    if (
      !p ||
      key !== x + ',' + z ||
      !Number.isInteger(x) ||
      !Number.isInteger(z) ||
      x < p.x ||
      x >= p.x + 64 ||
      z < p.z ||
      z >= p.z + 64 ||
      (x - p.x) % 4 !== 2 ||
      (z - p.z) % 4 !== 2 ||
      !Number.isInteger(point.y) ||
      !Number.isInteger(point.raw)
    )
      throw new Error('Expected off-grid reference heights within their assigned patch.');
  }
  return [...keys];
}

const round = (n) => Math.round(n * 100) / 100;

const percent = (n, d) => (d ? round((100 * n) / d) : null);

function stats(rows, field, reference = 'y') {
  if (!rows.length) return null;
  const errors = rows.map((p) => Math.abs(p[field] - p[reference])).sort((a, b) => a - b);
  const percentile = (q) => errors[Math.ceil(q * errors.length) - 1];
  return {
    n: errors.length,
    mae: round(errors.reduce((sum, e) => sum + e, 0) / errors.length),
    p50: percentile(0.5),
    p90: percentile(0.9),
    p95: percentile(0.95),
    withinThreePercent: percent(errors.filter((e) => e <= 3).length, errors.length),
  };
}

export function evaluate(samples, reference) {
  const routes = {
    wrong4: ['wrong', 4],
    depth4: ['macro', 4],
    preliminary4: ['pre', 4],
    slope16: ['slope', 16],
    slope8: ['slope', 8],
    slope4: ['slope', 4],
    final8: ['density', 8],
    final4: ['density', 4],
  };
  const groups = reference.patches.map(() => []);
  let biomes = 0;
  let matches = 0;
  const rows = Object.entries(reference.points).map(([key, point]) => {
    const [x, z] = key.split(',').map(Number);
    const row = { ...point, sea: WATER_Y };
    // The collector samples the center of each 4x4 biome cell. Compare the
    // node in that cell at its own predicted Y. Never pass the saved Y in.
    if (point.biome) {
      const node = samples.get(x - 2 + ',' + (z - 2));
      biomes++;
      if (node.biome === point.biome) matches++;
    }
    for (const [name, [field, step]] of Object.entries(routes)) {
      const ground = interpolate(samples, x, z, step, field);
      if (name === 'slope8') row.wet = ground < WATER_Y;
      row[name] = Math.max(ground, WATER_Y);
    }
    groups[point.patch].push(row);
    return row;
  });
  const water = rows.filter((r) => r.y === WATER_Y && r.b === 'water');
  const hits = water.filter((r) => r.wet).length;
  const wet = rows.filter((r) => r.wet).length;
  const patches = groups.flatMap((group, i) =>
    group.length ? [{ ...reference.patches[i], ...stats(group, 'slope8') }] : [],
  );
  return {
    patches: patches.length,
    points: rows.length,
    slope4Biome: { n: biomes, matches, matchPercent: percent(matches, biomes) },
    heights: Object.fromEntries(['sea', ...Object.keys(routes)].map((field) => [field, stats(rows, field)])),
    slope8: {
      highestBlock: stats(rows, 'slope8', 'raw'),
      naturalLand: stats(
        rows.filter((r) => r.nat && r.y > WATER_Y),
        'slope8',
      ),
      highTerrain: stats(
        rows.filter((r) => r.nat && r.y >= 90),
        'slope8',
      ),
      captured: stats(
        rows.filter((r) => r.source === 'world_mirror'),
        'slope8',
      ),
      replayed: stats(
        rows.filter((r) => r.source === 'replay_import'),
        'slope8',
      ),
      water: {
        predicted: wet,
        observed: water.length,
        hits,
        precisionPercent: percent(hits, wet),
        recallPercent: percent(hits, water.length),
      },
      worstPatches: patches.sort((a, b) => b.mae - a.mae).slice(0, 5),
    },
  };
}
