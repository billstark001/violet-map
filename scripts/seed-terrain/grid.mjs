// The normal Java Overworld stores the top water block one below sea level.
export const WATER_Y = 62;
export const STEPS = [4, 8, 16];

export function seedText(input) {
  const value = input.trim();
  if (!/^[+-]?\d{1,20}$/.test(value) || BigInt.asIntN(64, BigInt(value)) !== BigInt(value))
    throw new Error('Supply exactly one signed 64-bit decimal seed on standard input.');
  return BigInt(value).toString();
}

export function settingsSeed(root) {
  const settings = root.data;
  const gen = settings?.dimensions?.['minecraft:overworld']?.generator;
  if (
    root.DataVersion !== 5023 ||
    gen?.type !== 'minecraft:noise' ||
    gen.settings !== 'minecraft:overworld' ||
    gen.biome_source?.type !== 'minecraft:multi_noise' ||
    gen.biome_source.preset !== 'minecraft:overworld'
  )
    throw new Error('Expected normal Java 26.4.1 Overworld settings (DataVersion 5023).');

  // prismarine-nbt represents TAG_Long as two signed 32-bit words.
  const words = settings.seed;
  if (!Array.isArray(words) || words.length !== 2 || !words.every((v) => Number.isInteger(v) && (v | 0) === v))
    throw new Error('Generation settings must contain a 64-bit seed.');
  return ((BigInt(words[0]) << 32n) | BigInt(words[1] >>> 0)).toString();
}

export function gridKeys(x, z, size, step) {
  if (
    ![x, z, size].every(Number.isSafeInteger) ||
    !STEPS.includes(step) ||
    size < 1 ||
    size > 512 ||
    Math.max(Math.abs(x), Math.abs(z), Math.abs(x + size), Math.abs(z + size)) > 30_000_000
  )
    throw new Error('Expected a 1–512 block square inside the world and a sampling step of 4, 8 or 16.');
  const keys = [];
  // Anchor the lattice to world zero, including the outer corner of the last cell.
  for (let i = Math.floor(x / step) * step; i <= Math.ceil((x + size) / step) * step; i += step)
    for (let j = Math.floor(z / step) * step; j <= Math.ceil((z + size) / step) * step; j += step)
      keys.push(i + ',' + j);
  return keys;
}

export function interpolate(samples, x, z, step, field) {
  const x0 = Math.floor(x / step) * step;
  const z0 = Math.floor(z / step) * step;
  const dx = (x - x0) / step;
  const dz = (z - z0) / step;
  function at(i, j) {
    const value = samples.get(i + ',' + j)?.[field];
    if (!Number.isFinite(value)) throw new Error('Missing ' + field + ' at grid point ' + i + ',' + j);
    return value;
  }
  function column(i) {
    return (1 - dz) * at(i, z0) + dz * at(i, z0 + step);
  }
  return Math.round((1 - dx) * column(x0) + dx * column(x0 + step));
}

export function predict(samples, { x, z, size, step, method }) {
  const ground = [];
  const surface = [];
  const water = [];
  for (let j = z; j < z + size; j++) {
    const row = Array.from({ length: size }, (_, i) => interpolate(samples, x + i, j, step, 'ground'));
    ground.push(row);
    surface.push(row.map((y) => Math.max(WATER_Y, y)));
    water.push(row.map((y) => y < WATER_Y));
  }
  return {
    version: '26.4.1',
    dimension: 'minecraft:overworld',
    method,
    x,
    z,
    size,
    step,
    waterY: WATER_Y,
    nodes: [...samples.values()],
    ground,
    surface,
    water,
  };
}
