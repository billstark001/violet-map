# Predicting Overworld terrain from a seed

The [offline sampler](../scripts/seed-terrain/run.mjs) estimates ground height, a simplified water surface and biome samples for a square of the normal Java 26.4.1 Overworld. It takes a seed and coordinates. It never generates chunks, changes a save or publishes resources. The map viewer and server do not load it.

## Reproduce a prediction without a save

Use Node.js 24.19 or later, a JDK 25 with both `java` and `javac` on PATH, and curl for the initial download. Run from the repository root. The existing [client installer](../renderer/tools/client-libs.mjs) checks the pinned manifest and artifact digests. Use a dedicated directory for this trusted client and its libraries. The sampler executes code from those JARs. Do not point it at a server upload.

```sh
node renderer/tools/client-libs.mjs 26.4.1 LOCAL_seed_client
echo 0 | node scripts/seed-terrain/run.mjs predict --client LOCAL_seed_client --out LOCAL_seed_surface.json
```

The second command runs offline. It compiles the Java probe in a fresh temporary directory, reads a signed 64-bit decimal seed from stdin and writes a new JSON file. Omit `--out` for stdout. The example uses the public seed zero. For a private seed, use a private input stream or the settings file option below. The output omits the seed but reveals terrain and coordinates.

The default square starts at X = −32, Z = −32 and covers 64 × 64 blocks. Its 81 sample nodes include the far edges. Arrays use `[z - originZ][x - originX]`, with the origin stored in the top-level `x` and `z` fields. At (0, 0) the expected result is `ground[32][32] = 55`, `surface[32][32] = 62`, `water[32][32] = true` and a `river` node. The outer node at (32, 32) has ground Y = 64 and biome `forest`.

```sh
echo 0 | node scripts/seed-terrain/run.mjs predict --client LOCAL_seed_client --x=-512 --z=0 --size 512 --step 8 --method slope --out LOCAL_seed_tile.json
```

Choose a side length of 1–512 blocks, a horizontal step of 4, 8 or 16 and either `slope` (default) or `final`. Use the equals sign for negative coordinates. The `nodes` array gives exact sample coordinates, estimated ground and a climate biome at each node. The dense arrays contain block heights and water flags. They do not interpolate biome names.

## Which parts of world generation run?

[SurfaceProbe.java](../scripts/seed-terrain/SurfaceProbe.java) uses the installed client for vanilla registries, seeded noise and climate functions. It creates a `RandomState` from the Overworld settings and evaluates density functions directly with an uncached sampler context. The code in this branch supplies the surface search, horizontal interpolation, water model and comparison harness. Reproducing the noise functions independently would require another implementation.

1. **Find a starting height.** Round `preliminarySurfaceLevel`, add 24 blocks of headroom, round up to a multiple of eight and clamp to the search bounds [−64, 320]. This hint lets most columns skip a long scan from the top.
2. **Bracket the surface.** Evaluate `slopedCheese` at the chosen X and Z. Positive density represents solid terrain in this approximation. While the starting value is positive, step up by eight until it is non-positive. Descend by eight to the first positive sample. Fail if the search cannot bracket a crossing. The `final` option substitutes the router's `finalDensity` at exactly these same steps.
3. **Estimate the top block.** Let the positive lower sample at height `y` have value `b`, and the non-positive sample at `y + 8` have value `a`. Linear interpolation gives the zero crossing at `y + 8b/(b − a)`. The estimate is `y + min(7, floor(8b/(b − a)))`. The cap keeps the non-positive upper endpoint out of the solid column.
4. **Fill the horizontal grid.** [grid.mjs](../scripts/seed-terrain/grid.mjs) locates each cell with floor division in world coordinates, including at negative X and Z. Neighbors sample the same boundary nodes. Bilinearly interpolate the four bare heights and round to the nearest block, with ties toward positive infinity.
5. **Add water and sample climate.** Mark a block as wet only when the rounded ground is below Y = 62. Then use `max(ground, 62)` as the visible surface. Applying the clamp to the four corners first would bias shorelines upward. At each original node, convert X, visible Y and Z to four-block climate coordinates with floor division, then query the normal multi-noise biome source.

This produces one surface per column. A thin overhang can fall between vertical samples. A disconnected cap can lie above the starting search. The sampler skips structure placement, cave carving passes, aquifers, surface materials, snow, trees, buildings, lighting and block placement. The final density option still has these limits. Rivers, ice and local water levels can disagree with the flat water model.

## Evaluate against a local save

The optional [reference collector](../scripts/seed-terrain/collect.mjs) and `--settings` reader use the workspace's built core package. If needed, prepare it with `pnpm install --frozen-lockfile` and `pnpm --filter @violet-map/core build`. Use a closed, matching Overworld snapshot. Keep inputs and outputs separate.

```sh
node scripts/seed-terrain/collect.mjs --regions /path/to/dimensions/minecraft/overworld/region --out LOCAL_seed_reference.json
node scripts/seed-terrain/run.mjs evaluate --client LOCAL_seed_client --reference LOCAL_seed_reference.json --settings /path/to/data/minecraft/world_gen_settings.dat --out LOCAL_seed_metrics.json
```

- The first command works with a [filtered terrain export](world-storage.md#export-terrain-for-a-map). For World Mirror, append `--mirror-index /path/to/data/world_mirror.sqlite` to restrict the sample to live captures and replay imports. Use a closed database with no pending journal or WAL. Without the index, provenance is unverified and the sample can contain seed-generated chunks.
- For the second command, use the **original** settings file or omit `--settings` and pipe in the seed. The file reader requires DataVersion 5023 and normal vanilla Overworld settings. It joins the signed high word and unsigned low word without converting the seed to a floating-point number. Missing values fail. Verify that the seed and preset match the sampled chunks. An explicit zero in a repaired save can be a placeholder, and older terrain or custom data packs can differ even when the settings look normal.
- The sampler receives only the coordinates and seed. Measured heights enter [evaluation](../scripts/seed-terrain/evaluate.mjs) after prediction. Keep the reference, metrics and any private world data local.

### Sampling and accuracy

The collector selects one aligned, complete 4 × 4 chunk patch per eligible region by a deterministic coordinate hash. It reads every fourth block with a two-block offset along both axes. These test points lie between the nodes of all three prediction grids. It records the highest non-air block and a second surface after filtering common vegetation and thin snow by name. The filter can also remove timber or retain structures. Empty or unusable samples are skipped and counted.

Evaluation computes a shared four-block lattice with an outer row and column, then uses only the corresponding corners for each coarser method. `depth4` uses the depth at Y = 0 multiplied by 128 and rounded. `preliminary4` uses the search hint directly. The wrong-seed control flips the seed bits selected by `0x5a5a5a5a` and runs the same slope search. Heights in the table include the water clamp. MAE is mean absolute error in blocks. P95 uses the nearest rank.

A private mirrored world supplied 180 patches and 46,080 off-grid reference points. These results describe that snapshot. The seed-zero example above can be reproduced independently. Repeating these exact aggregate measurements requires the same save and capture index.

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

## Tests and timing

```sh
node --test scripts/test/seed-terrain.test.mjs
node --test scripts/seed-terrain/collect.test.mjs
echo 0 | node scripts/seed-terrain/run.mjs benchmark --client LOCAL_seed_client --out LOCAL_seed_timing.csv
```

Set `VIOLET_TERRAIN_CLIENT` to the prepared client directory before the first test command to include the real seed-zero check. Without it, the grid and evaluation tests run without Java. The collector tests use a synthetic region and the core build.

The benchmark rotates through depth, slope, final density and slope with biome lookup for three warm-up rounds and seven recorded rounds. The CSV reports milliseconds per batch. Initialization goes to stderr separately. The default batch covers 65 × 65 nodes on a 512-block square at step 8. Add `--reference LOCAL_seed_reference.json` to time the deduplicated nodes of the selected patches instead. Sampling time excludes compilation, file I/O, interpolation, rendering and network transfer.

## Future map integration

Keep prediction disabled by default. A publisher could bound the area and store immutable prediction tiles separately from [Top Map tiles](world-storage.md#maintain-top-map-tiles). A viewer should label estimates and show them only where the source confirms ungenerated terrain. Known empty columns, cropped exports, missing responses and pending requests do not establish that condition. Saved terrain always takes priority. Estimates must never supply measurements for editing, height queries or camera fog.
