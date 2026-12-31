# Predicting Overworld terrain from a seed

The [Rust sampler](../renderer/seed-terrain/src/lib.rs) estimates ground height, a simplified water surface and climate biomes in the normal Java Edition 26.4.1 Overworld. It takes a signed 64-bit seed and coordinates. Native and WebAssembly builds share the same generator. Neither needs a game installation, a JVM, a registry export or a save. The viewer, server and publication pipeline do not invoke it.

## Run with Rust alone

Use a recent stable Rust toolchain. From the repository root, run the public seed-zero example.

```sh
cd renderer
cargo test --locked -p violet-seed-terrain
echo 0 | cargo run --quiet --release --locked -p violet-seed-terrain -- slope -32 -32 64 8
cd ..
```

The executable takes `METHOD X Z SIZE STEP`. It reads one decimal seed from the first line of stdin and writes JSON to stdout. For a private seed, use a private stream or the settings option below. The output omits the seed but reveals terrain and coordinates. A Rust caller can reuse `Generator::new(seed)` across calls to `predict(x, z, size, step, Method::Slope)`.

The default square starts at X = −32, Z = −32 and covers 64 × 64 blocks. Its 81 sample nodes include the far edges. Arrays use `[z - originZ][x - originX]`, with the origin stored in the top-level `x` and `z` fields. At (0, 0) the expected result is `ground[32][32] = 55`, `surface[32][32] = 62`, `water[32][32] = true` and a `river` node. The outer node at (32, 32) has ground Y = 64 and biome `forest`.

## Run the comparison tools

The [Node.js runner](../scripts/seed-terrain/run.mjs) uses the release executable built above by default. Use Node.js 24.19 or later. Run the following commands from the repository root. The optional `--out` argument requires a new file.

```sh
echo 0 | node scripts/seed-terrain/run.mjs predict --x=-512 --z=0 --size 512 --step 8 --method slope --out LOCAL_seed_tile.json
```

Choose a side length of 1–512 blocks, a horizontal step of 4, 8 or 16 and either `slope` (default) or `final`. Use the equals sign for negative coordinates. The `nodes` array gives exact sample coordinates, estimated ground and a climate biome at each node. The dense arrays contain block heights and water flags. They do not interpolate biome names.

### WebAssembly

Install the target and the CLI matching the workspace's pinned `wasm-bindgen` version once. The web bindings live in a separate ignored directory.

```sh
cd renderer
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.131 --locked
cargo build --locked --profile wasm --target wasm32-unknown-unknown -p violet-seed-terrain --lib
wasm-bindgen target/wasm32-unknown-unknown/wasm/violet_seed_terrain.wasm --target web --out-dir seed-terrain/generated --out-name seed_terrain
cd ..
echo 0 | node scripts/seed-terrain/run.mjs predict --engine wasm
```

The `wasm` engine loads the local module in Node.js. For `--engine chromium`, run `pnpm install --frozen-lockfile` and use an installed Chrome or set `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to its executable. The [browser harness](../scripts/seed-terrain/rust.mjs) serves only the generated JS and WASM through an intercepted origin in a fresh Playwright page. It starts no web server. A browser module can call `predict_json(0n, -32, -32, 64, 8, 'slope')` after initialization. Pass a signed 64-bit `BigInt` to preserve seed precision.

### Optional Java reference

Only direct comparisons with [SurfaceProbe.java](../scripts/seed-terrain/SurfaceProbe.java) require a trusted 26.4.1 client, JDK 25 with `java` and `javac` on PATH, and curl for the initial download. The [client installer](../renderer/tools/client-libs.mjs) checks manifest and artifact digests. Use a dedicated directory. The reference executes code from those JARs.

```sh
node renderer/tools/client-libs.mjs 26.4.1 LOCAL_seed_client
echo 0 | node scripts/seed-terrain/run.mjs predict --client LOCAL_seed_client
echo 0 | node scripts/seed-terrain/run.mjs compare --client LOCAL_seed_client --x=-256 --z=-256 --browser
echo -9223372036854775808 | node scripts/seed-terrain/run.mjs compare --client LOCAL_seed_client --x=-30000000 --z=29999488 --browser
```

Passing `--client` alone selects Java for a single-engine command. The reference creates a vanilla `RandomState` from the Overworld registry and evaluates uncached density and climate functions. Compiled classes and sample files stay in a temporary directory.

`compare` runs Java, native Rust and Node WASM on the same four-block lattice. Add `--browser` for Chromium WASM. It counts differences in six outputs per node, writes the report and exits nonzero if any field differs. The fields are the depth baseline, search hint, slope ground, final-density ground, wrong-seed slope control and biome at the flooded slope height. The two public examples above each cover 16,641 nodes. Both returned zero differences in all three Rust builds. Separate tests below compare full tiles, including interpolated arrays and biomes for each method.

## How the generator subset works

1. **Seed the noise fields.** [noise.rs](../renderer/seed-terrain/src/noise.rs) expands the seed into a xoroshiro128++ stream and derives separate streams by resource and octave name. The fixed salts are the big-endian MD5 bytes of those names. Each active octave gets random offsets and a shuffled permutation for gradient noise. Two octave stacks with slightly different frequencies form each normal noise field. Coordinates use double precision. The interpolation, sums and terrain profiles use single precision to preserve the reference's rounding.
2. **Shape a column.** [terrain.rs](../renderer/seed-terrain/src/terrain.rs) shifts quarter-scale X and Z before sampling continentalness, erosion and ridges. Nested cubic Hermite [splines](../renderer/seed-terrain/src/spline.rs) turn those values and the folded ridge coordinate into offset, factor and jaggedness. Depth is `1 − y/128 + offset`. A coarse depth-and-factor scan supplies a starting height. The slope path combines depth, high-frequency relief and the factor with a separate 40-octave blended 3D field. Eight octaves select the blend between two 16-octave stacks.
3. **Choose a density.** The default `slope` path estimates the terrain envelope. The `final` path also evaluates [entrance, tunnel, cavern, pillar and noodle terms](../renderer/seed-terrain/src/caves.rs), vertical fades and the density squeeze. Its extra noise fields initialize on first use. Sampling stays on the 4 × 8 × 4 density lattice.
4. **Bracket the surface.** Start 24 blocks above the preliminary height, clamped to [−64, 320]. While density is positive, step up by eight. Descend by eight to the first positive sample. A failed bracket returns an error. For a lower positive sample `b` at Y = `y` and upper non-positive sample `a`, estimate the highest solid block as `y + min(7, floor(8b/(b − a)))`. The cap excludes the non-positive upper endpoint.
5. **Interpolate and flood.** Floor division anchors neighboring tiles to the same world grid, including negative coordinates. Bilinearly interpolate the four bare heights with integer weights, then round to the nearest block with ties toward positive infinity. Mark water only below Y = 62 and clamp the visible surface to at least 62. Clamping the corners earlier would bias shorelines upward.
6. **Classify the climate.** At each node, round the flooded height down to a multiple of four. [biome.rs](../renderer/seed-terrain/src/biome.rs) quantizes temperature, humidity, continentalness, erosion, depth and weirdness. It locates the surface region directly and compares its distance against five cave regions. Exact ties follow registration order. The Java spatial index can reuse its last match, so a tied result may depend on traversal order.

This produces one surface per column. A thin overhang can fall between vertical samples. A disconnected cap can lie above the starting search. The sampler skips structure placement, cave carving passes, aquifers, surface materials, snow, trees, buildings, lighting and block placement. The final density option still has these limits. Rivers, ice and local water levels can disagree with the flat water model.

## Evaluate against a local save

The optional [reference collector](../scripts/seed-terrain/collect.mjs) and `--settings` reader use the workspace's built core package. If needed, prepare it with `pnpm install --frozen-lockfile` and `pnpm --filter @violet-map/core build`. Use a closed, matching Overworld snapshot. Keep inputs and outputs separate.

```sh
node scripts/seed-terrain/collect.mjs --regions /path/to/dimensions/minecraft/overworld/region --out LOCAL_seed_reference.json
node scripts/seed-terrain/run.mjs evaluate --reference LOCAL_seed_reference.json --settings /path/to/data/minecraft/world_gen_settings.dat --out LOCAL_seed_metrics.json
```

- The first command works with a [filtered terrain export](world-storage.md#export-terrain-for-a-map). For World Mirror, append `--mirror-index /path/to/data/world_mirror.sqlite` to restrict the sample to live captures and replay imports. Use a closed database with no pending journal or WAL. Without the index, provenance is unverified and the sample can contain seed-generated chunks.
- For the second command, use the **original** settings file or omit `--settings` and pipe in the seed. The file reader requires DataVersion 5023 and normal vanilla Overworld settings. It joins the signed high word and unsigned low word without converting the seed to a floating-point number. Missing values fail. Verify that the seed and preset match the sampled chunks. An explicit zero in a repaired save can be a placeholder, and older terrain or custom data packs can differ even when the settings look normal.
- The sampler receives only the coordinates and seed. Measured heights enter [evaluation](../scripts/seed-terrain/evaluate.mjs) after prediction. Keep the reference, metrics and any private world data local.

### Sampling and accuracy

To compare all engines against the same save, replace `evaluate` with `compare --client LOCAL_seed_client --browser` and choose a new output file. Comparison uses the shared [JavaScript interpolation and scoring code](../scripts/seed-terrain/evaluate.mjs) for every engine. The standalone Rust tile path performs its own interpolation.

The collector selects one aligned, complete 4 × 4 chunk patch per eligible region by a deterministic coordinate hash. It reads every fourth block with a two-block offset along both axes. These test points lie between the nodes of all three prediction grids. It records the highest non-air block and a second surface after filtering common vegetation and thin snow by name. The filter can also remove timber or retain structures. Empty or unusable samples are skipped and counted.

Evaluation computes a shared four-block lattice with an outer row and column, then uses only the corresponding corners for each coarser method. `depth4` uses the depth at Y = 0 multiplied by 128 and rounded. `preliminary4` uses the search hint directly. The wrong-seed control flips the seed bits selected by `0x5a5a5a5a` and runs the same slope search. Heights in the table include the water clamp. MAE is mean absolute error in blocks. P95 uses the nearest rank.

A private mirrored world supplied 180 patches and 46,080 off-grid reference points. Native Rust, Node WASM and Chromium WASM each matched the Java probe on all six fields at all 51,982 unique lattice nodes. This checks agreement with the probe. The table measures error against the filtered save surface. These results describe that snapshot. Repeating these exact aggregate measurements requires the same save and capture index.

| Method                |   MAE | P95 | Within three blocks |
| --------------------- | ----: | --: | ------------------: |
| Sea level             | 12.40 |  65 |              53.50% |
| Wrong seed, step 4    | 13.67 |  57 |              37.19% |
| Slope, step 16        |  1.38 |   7 |              89.75% |
| Slope, step 8         |  1.07 |   6 |              92.62% |
| Slope, step 4         |  0.96 |   6 |              92.93% |
| Final density, step 8 |  0.99 |   5 |              93.29% |
| Final density, step 4 |  0.84 |   5 |              93.98% |

Step 8 keeps one quarter as many interior nodes as step 4. In this sample it cost 0.11 blocks of mean accuracy. On natural surfaces at Y ≥ 90, its P95 reached 15 blocks. Water at Y = 62 had 91.37% precision and 95.19% recall. The worst five patches are reported separately so open water cannot hide large local errors.

The step-4 biome check matched 44,823 of 46,080 stored biomes (97.27%). A saved sample at `(x + 2, z + 2)` uses the same horizontal four-block cell as its predicted node at `(x, z)`. The two lookups use their own surface heights, so a height error can change the biome cell along Y. The score describes stored biome cells before any client-side blending.

## Tests and timing

The grid tests run without builds. The collector tests require the core build. The engine tests require the native executable and web bindings. Set `VIOLET_TERRAIN_CLIENT` to the trusted client directory and `VIOLET_TERRAIN_BROWSER=1` to include both optional engines in the tile tests.

```sh
node --test scripts/test/seed-terrain.test.mjs
node --test scripts/seed-terrain/collect.test.mjs
node --test scripts/seed-terrain/engines.test.mjs
echo 0 | node scripts/seed-terrain/run.mjs benchmark --engine rust
echo 0 | node scripts/seed-terrain/run.mjs benchmark --engine wasm
echo 0 | node scripts/seed-terrain/run.mjs benchmark --engine chromium
echo 0 | node scripts/seed-terrain/run.mjs benchmark --client LOCAL_seed_client
```

The default timing batch covers 65 × 65 nodes on a 512-block square at step 8. To time a save, add `--reference LOCAL_seed_reference.json` and replace `echo 0 |` with a pipe from the matching seed source or pass `--settings` as above. The benchmark rotates through four routes for three warm-up rounds and seven recorded rounds. CSV times cover one complete single-threaded batch. They exclude setup, file I/O, dense interpolation, serialization, rendering and network transfer.

The table reports median milliseconds for 14,558 unique step-8 nodes from the mirrored snapshot. Runs used an i7-11800H on Windows, rustc 1.101.0 with the default x86-64 GNU release target, JDK 25.0.2, Node.js 26.8.1 and Chrome 159.0.8154.113. The WASM module was 87,025 bytes before compression. The result depends on the CPU, compiler target and browser.

| Engine         | Depth baseline |  Slope | Final density | Slope + biome |
| -------------- | -------------: | -----: | ------------: | ------------: |
| Java reference |          25.24 | 359.45 |        673.62 |        444.90 |
| Native Rust    |          19.74 |  59.51 |         91.76 |         64.19 |
| Node WASM      |          17.02 |  49.39 |         77.85 |         52.60 |
| Chromium WASM  |          17.20 |  48.80 |         76.90 |         52.20 |

The `initMs` diagnostic on stderr has different boundaries. Java includes client bootstrap and registry construction. Native Rust measures probe construction. WASM also copies the coordinate array but excludes module loading and compilation. Rust initializes cave noise during warm-up.

For a separate full-tile measurement in the same Chromium page setup, time `JSON.parse(predict_json(0n, 0, 0, 512, 8, method))` with `performance.now()` after module initialization. Discard three warm-ups and take the median of seven calls per method. A slope tile took 29.1 ms and a final-density tile took 36.1 ms. These calls include generator construction, 4,225 nodes with biomes, dense arrays, about 3.3 MB of JSON and parsing. They exclude transferring data to another thread and drawing the map.

## Future map integration

Keep prediction disabled by default. A publisher could bound the area and store immutable prediction tiles separately from [Top Map tiles](world-storage.md#maintain-top-map-tiles). A viewer should label estimates and show them only where the source confirms ungenerated terrain. Known empty columns, cropped exports, missing responses and pending requests do not establish that condition. Saved terrain always takes priority. Estimates must never supply measurements for editing, height queries or camera fog.
