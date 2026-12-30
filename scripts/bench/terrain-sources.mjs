import sharp from 'sharp';

// Read a lossless capture from ?terrainDebug=source. These are projected
// pixels, unlike the mesh and column counts in the diagnosis snapshot.
// Mixed pixels include transparency, antialiasing and any visible UI.
const names = ['fog', 'background', 'full', 'lod2', 'lod8', 'topMap', 'lod4', 'mixed'];

const channel = (value) => (value < 8 ? 0 : value > 247 ? 1 : -1);

async function measure(path) {
  const { data, info } = await sharp(path)
    .removeAlpha()
    .toColourspace('srgb')
    .raw()
    .toBuffer({ resolveWithObject: true });
  const counts = Array(names.length).fill(0);
  for (let i = 0; i < data.length; i += 3) {
    const r = channel(data[i]),
      g = channel(data[i + 1]),
      b = channel(data[i + 2]);
    counts[r < 0 || g < 0 || b < 0 ? 7 : 4 * r + 2 * g + b]++;
  }
  const pixels = info.width * info.height;
  const byName = (denominator) => Object.fromEntries(names.map((name, i) => [name, counts[i] / denominator]));
  return { path, pixels, counts: byName(1), fractions: byName(pixels) };
}

const images = process.argv.slice(2);

if (!images.length) throw new Error('Pass one or more source-debug screenshots in PNG format');

for (const path of images) console.log(JSON.stringify(await measure(path)));
