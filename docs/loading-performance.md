# Chunk loading performance and recovery

[Back to README](../README.md) · [Terrain detail in flight](#terrain-detail-in-flight) · [Mobile diagnostics](#mobile-rendering-and-diagnostics) · [Flight prediction](#predictive-flight) · [Profiling](#profiling-a-flight) · [Real-world checks](#repeatable-real-world-check)

The viewer keeps a bounded set of chunks selected by camera importance. Completed terrain remains eligible for admission. The configured view distance guarantees complete block models in a direction-independent disk, including special models. All scheduling profiles reserve enough capacity for that disk. Outside it, the scheduler can prepare chunks ahead of the camera and add detail to visible terrain. Different thresholds for upgrading and downgrading help prevent repeated rebuilds near a boundary.

Mesh jobs have separate cache lookup, waiting and Worker execution stages. Only dispatched Worker jobs occupy execution slots. A cache hit uses known content digests without requiring decoded NBT residency. Jobs pin their neighboring columns until completion. The viewer releases unpinned, satisfied columns according to count and estimated byte budgets. A repeated decode of identical content leaves surrounding terrain unchanged. The default tracking targets are 256 chunks on mobile and 384 on desktop. The tracking ceiling grows to fit the complete disk plus at least 64 (potato and low), 128 (medium) or 192 (high and extreme) optional columns. Prefetches share this space. The effective online radius never exceeds the requested radius. Desktop Worker memory targets are 128, 256 or 384 MiB according to reported device memory. In-flight dependencies can temporarily exceed those targets.

The browser has one `getCachedMesh`/`putCachedMesh` API for full and LOD geometry. Disposable IndexedDB schema 10 separates geometry from small usage records. Desktop memory retention is 32 MiB/64 entries and disk retention is 192 MiB/1,000 entries. Desktop writes have a 32 MiB/32-operation admission bound. Opening and reading have 150 ms deadlines, and write transactions have a 1-second deadline. Storage failures become cache misses or discarded writes. Both request and transaction failures are observed, including deadline aborts. Cache work never holds a Worker slot.

Transient resolve/body failures retry with exponential backoff from 250 ms to 30 seconds, preserving displayed meshes. Absent chunks and integrity errors remain distinct. Queued reads stay retryable until a request actually starts. Worker errors, message decode errors and 30-second execution/decode stalls rebuild the pool, settle outstanding jobs and restore missing inputs. Disposal cancels requests and timers. Diagnostics expose retries, terminal errors, cache waits, estimated resident bytes, actual Worker loads, restart count and cumulative dispatch/application counts.

## Terrain detail in flight

The [view settings](viewer-and-assets.md#view-distance-and-fog) control three distances. The full disk remains guaranteed even in dense fog. Outside the disk, columns completely obscured at their nearest point can yield their slots. Unknown heights use the camera's own altitude for this test. Screen-space refinement in flight uses a separate aerial allowance above 56 blocks of local clearance, returning to the street-level allowance below 48 blocks. The scheduler projects chunk bounds into the drawing buffer and ranks visible terrain by screen area, position, fog and pixels per block. When a verified Top Map tile is already resident, its height range and color edges help distinguish detailed surfaces such as roofs and narrow roads from flat ground.

Near the surface, up to 10/24 visible columns receive optional step 2 refinements and 24/64 receive step 4 on mobile/desktop. Existing attention-based targets can already be finer. Ordinary step 8 remains available where a verified tile cannot take over. Replacement requires a current visible top-surface tile at step 2 or 4, per-block colors, a complete height grid in the column and an eye at or above the sampled surface. A slice needs volumetric geometry.

Optional targets use a quarter of the device's Worker byte budget as a separate mesh estimate. The accounting charges 512, 96, 48 and 24 KiB per requested Full, 2, 4 and 8 column respectively. The admission estimate stays stable during loading. Measured geometry can differ, especially during a turn or while older meshes await replacement. Use `chunkRuntime.terrain.outerMeshBytes` to see actual resident bytes outside the disk.

At altitude, the scheduler favors filling visible gaps while the camera moves. After 260 ms of little movement it can request more fine LOD meshes. After 850 ms it can also request full geometry for up to 32 additional columns on mobile or 28 on desktop. These requests use the existing tracking budget. The viewer starts up to two optional mesh replacements between draws on mobile and four on desktop. A brief turn can retain a refined mesh for 1.25 seconds. If its inputs have been evicted, the scheduler avoids downloading them again just to lower the detail.

To check this behavior, pause at altitude in perspective view, then turn away and return. The full-mesh count can rise after stopping even at a fixed view distance. Check the individual coordinates in the full-detail disk when diagnosing a hole. The [projection](../packages/web/test/viewportProjection.test.ts), [detail](../packages/web/test/viewportDetail.test.ts) and [replacement](../packages/web/test/meshRefinement.test.ts) tests run with `pnpm test`.

### Interpreting a diagnosis snapshot

Download a snapshot in Settings. `terrainView` reports the resolved fog bands, same-height limit, limiting factor and planned coverage. `biomeSamples` counts original climate samples by provenance before repair. `topMap.coverage` separates missing manifest regions, budget exclusions and requested tiles still waiting. Counts describe conservative tile intersections. They cannot detect holes inside a region.

Compare `chunkRuntime.scheduling.targets` with `chunkRuntime.terrain` for requested, resident and scene-visible geometry. Scene visibility precedes rasterization. Check `fullGaps` for individual coordinates and `chunks` for upgrades and downgrades during each residency. `activity` includes discarded work and cumulative main-thread installation time. The existing worker profiles report metadata, body, parse and build costs separately.

- Use `?terrainDebug=source` to inspect visible pixels. Green marks Full, cyan step 2, yellow step 4, red step 8 and magenta Top Map. Blue is the clear background, black is opaque fog. Transparent layers can mix colors. Sky and uncovered terrain both expose the background, so inspect the coverage data before classifying a hole. Run `node scripts/bench/terrain-sources.mjs capture.png` on a lossless screenshot to count source colors and fractions of the entire image. Keep the panels closed and compare the same drawing-buffer size.
- Use `?terrainDebug=timings` separately to sample GPU queue completion at most four times per second. Divide `gpuTiming.submitMs` and `completionMs` by `samples` for mean elapsed times from the start of a draw. Completion includes submission, queueing and event-loop latency. Normal viewing does no readback or fence sampling.
- For controlled comparisons use `?lodPolicy=budget` for the original street-level selection with the new budget, `project` for projection, or `surface` (default) to also allow verified tiles to take over step 8. The URL only affects the current session.

## Profiling a flight

Use a viewer URL that opens populated terrain in perspective. Set the camera angles in radians. The bench primes one browser context, reloads the URL before each run, and flies forward for 1.4 seconds and backward for 0.9 seconds with acceleration. It fixes the viewport at 1280 × 720, requests native pacing and disables idle throttling. It records the final position because a stall can change the distance covered.

```sh
node scripts/bench/flight.mjs --url 'http://127.0.0.1:3300/?world=demo&x=49&y=104&z=59&yaw=0.44&pitch=-0.16&timeOfDay=0' --runs 5 --out LOCAL_flight
```

You can also set `VIOLET_MAP_BENCH_URL` and run `pnpm bench:flight`. This avoids passing ampersands through a package script on Windows. Use a separate output directory for each comparison. The report includes per-run WebGPU canvas acquisition intervals, P50, P95, maximum, and counts above 33 ms. Startup and post-flight samples are excluded from these intervals. Check the start and end snapshots for coverage, the graphics adapter and the actual settings. The initial wait allows 60 seconds for a full model and the download control. After that, the benchmark checks for an idle sample with full coverage. If the check times out after 45 seconds it saves the last snapshot for inspection. Later refinements can still arrive after an idle sample. Keep these local if they contain private map data.

### Recording individual operations

Use ordinary production builds for timings. To investigate the cause of a spike, build the viewer separately with `pnpm --filter @violet-map/web exec vite build --mode profile` and serve its `dist` directory with the same API as the ordinary build. If you use the workspace server, run `node scripts/build-static.mjs web` from the repository root after the Vite build to recreate `serve.mjs`, then run `pnpm --filter @violet-map/web start`. Add `--profile` to the flight command for a timeline, or `--cpu` for a Chrome CPU profile. The CPU sampler also works on a normal build. Both probes can perturb timing. Rebuild normally before publishing.

For a manual capture, open the profile build and run these commands in DevTools.

```js
window.__violetMapProfile.start();
// Fly, stop, then allow the final LOD changes to finish.
const trace = window.__violetMapProfile.stop();
console.table(trace.spans.filter((s) => s.name === 'frame' && s.ms > 16));
```

The profile build starts with the probes off. `start()` clears the previous recording, `snapshot()` reads the current timeline, and `stop()` restores the original methods. The ring retains the last 65,536 completed spans and reports overwritten records as `dropped`. Ordinary builds omit the module and the global.

- `start` and `ms` use the browser's performance clock in milliseconds. A `frame` ends at submission. Its nested spans include `chunks`, `schedule`, `plan`, `visibility`, `coverage`, `tiles`, `tilePlan`, `patches` and `draw`. Adding inclusive durations double-counts work.
- `dispatch` and `install` also run between frames. An installation records chunk coordinates, the previous and new step (0 for no prior display, 1 for Full), the invalidation flag and mesh bytes. The upload spans include CPU packing. Use `terrainDebug=timings` separately to inspect GPU queue completion.
- With `--profile`, the trace continues for two seconds after key release. `postFlightInstalls` counts installations during this window and `lastInstallMs` measures the time to the last one. `lastFullMs` measures the last Full installation during that window, including any prefetch. `lastDowngradeMs` measures the last reduction in detail. Zero means none observed. Check `chunkRuntime.terrain.fullGaps` and the queue state separately before concluding that the near disk has settled.

## Mobile rendering and diagnostics

The [mobile profile](viewer-and-assets.md#touch-navigation) uses one mesh Worker by default. Each Worker keeps a separate copy of decoded columns. The pool shares a target of 96 MiB and 192 copies on devices reporting up to 4 GiB or no memory value, and 160 MiB and 384 copies elsewhere. Satisfied, unpinned columns become eligible for eviction after 650 ms. The viewer pauses admission of new mesh jobs until the next draw after eight mesh applications or a burst of 1 MiB of geometry on the smaller tier and 2 MiB on the larger tier. Dispatched jobs can finish. The full-detail disk and special models follow the same rules as on desktop.

Phone and desktop flight use the planned horizon clipped by both fog layers. The planner ranks visible regions ahead of a narrow margin, allows for lateral motion and keeps up to six additional recent tiles within the device cap. Removal of online coverage restores the tile mask on the same draw. Both overhead views use the projected viewport and prioritize visible tiles over the panning margin. In orthographic mode, verified per-block surface tiles can hide coarse LOD colors while the full-detail disk stays visible. A diagnostic reading such as `LOD 0/207` can therefore mean all 207 meshes are ready for a view switch. A height slice disables both surface representations immediately.

The mobile in-memory mesh cache and pending writes each have a 12 MiB budget. Downloaded bodies use a 16 MiB memory cache. Disk cache limits stay the same.

The mobile diagnostics drawer and detailed desktop diagnostics show FPS and P95 frame interval. The downloaded snapshot includes `frames.active` and `frames.resting`, each holding statistics for up to 180 drawn intervals. They exclude time in the background and the first interval across a mode transition. `cpuSubmitMsAvg` measures work on the main thread through draw submission. It excludes any remaining GPU execution. The idle limit takes effect after 1.2 seconds without input or active terrain work. At 15 FPS, intervals longer than 50 ms are expected.

Run `pnpm test:mobile` after building the viewer to check touch and desktop controls on a small synthetic world. For a local performance comparison, serve both production builds against the same world and pass identical starting views. Choose populated terrain with distant LOD and a complete near disk.

```sh
node scripts/bench/mobile-viewer.mjs --before 'http://127.0.0.1:3300/?world=demo&x=49&y=104&z=59' \
  --after 'http://127.0.0.1:3301/?world=demo&x=49&y=104&z=59' --runs 2
```

Each round alternates build order, with a fresh browser context for each sample. The report in `LOCAL_mobile_bench/results.json` records first surface acquisition, the first full-mesh count reaching the configured disk size, queue drain, HTTP errors and intervals between WebGPU canvas acquisitions at rest, while holding the speed modifier and during forward flight. Counts alone cannot prove per-chunk coverage. Use the real-world check below for that. Touch emulation runs on the host CPU and GPU. Repeat on the target phone to assess heat, power and sustained speed.

### Sample village comparison against 0.5.1

On 27 December 2026, Chrome 159 on Windows loaded a local sample village at (49, 104, 59) facing (26, 68, 22). Two rounds alternated the 0.5.1 and mobile viewer builds. Both used the same local API, with `RESOURCES_CACHE_METADATA_BYTES=33554432` for the comparison. All eight samples completed without HTTP failures. The table gives arithmetic means of each pair of runs, including the mean of their individual P95 intervals.

| Metric                           | 0.5.1 touch | Mobile profile | 0.5.1 desktop | Desktop after |
| -------------------------------- | ----------: | -------------: | ------------: | ------------: |
| Scene pixels                     |  585 × 1266 |      390 × 844 |    1360 × 800 |    1360 × 800 |
| First full-mesh count target (s) |        3.39 |           1.26 |          2.78 |          2.84 |
| Queue drain (s)                  |        5.55 |           2.95 |          5.18 |          5.19 |
| Displayed meshes (MiB)           |         106 |             20 |           106 |           106 |
| Settled Worker estimate (MiB)    |         384 |            160 |           384 |           384 |
| Active fixed view (FPS)          |       124.8 |           29.9 |         100.7 |         103.5 |
| Forward flight (FPS)             |       124.8 |           30.0 |         100.3 |          98.3 |
| Forward flight P95 (ms)          |        14.6 |           44.0 |          19.1 |          18.6 |
| Idle (FPS)                       |       127.7 |           15.0 |          99.4 |         103.5 |

The touch viewport was 390 × 844 CSS pixels at device pixel ratio 2.75. The reduced full-detail radius and additional LOD distance account for much of the mobile savings. These measurements characterize a lighter workload on the same host GPU. They cannot predict frame rate on a phone. Desktop render settings stayed constant. One desktop flight interval exceeded 50 ms in the new build and none did in the baseline. Two rounds give limited evidence about small timing differences.

In an earlier run with the local sync server's default 8 MiB metadata cache, the mobile queue took about 18 seconds to drain. A follow-up snapshot showed four distant chunks waiting for retries after HTTP 503 responses, with all 52 full meshes visible. Only the local test server's metadata cache was enlarged for the table. Check for retries before attributing long queue times to the renderer.

### Top Map coverage and local updates

On 29 December 2026, two local production builds read the same published map at the village camera above in fresh Chrome touch contexts. The mobile perspective limit reduced resident tiles from 93 to 16 and the sum of `topMap.residentTiles[].meshBytes` from 147.2 MiB to 37.4 MiB. Both snapshots had all 49 full-detail disk coordinates, 52 full meshes including the sight line, 204 LOD meshes and 256 chunk range responses. The tile counter measures packed mesh data. Textures, the GPU vertex layout, shared indices and frame buffers have separate costs. Load times varied with retries and host activity.

A second flight test exposed a larger cost. As full and LOD columns arrived, the same 16 tiles needed 88 geometry builds. Rebuilding 72 existing meshes at unchanged resolution took 3.20 seconds of main-thread time in that cold load.

The viewer now splits detailed 512-block tiles into 64-block patches. Coarser tiles stay in one draw until coverage needs to change, then use 128-block patches. Patches keep the original texture and tile coordinates. The XOR of two occupancy masks locates changed chunks. A two-cell margin covers wall, shading and boundary dependencies. The builder reads one extra row and column on each side, adds skirts only on outer edges and stages all replacements before releasing old handles. Initial construction and resolution changes can still take a long frame. Local download contention backs off for 250–1,000 ms with a single probe. Failed network or integrity checks keep the normal 12-second tile cooldown.

### Predictive flight

The scheduler samples horizontal motion independently of camera heading. It estimates P90 time from hash dispatch to first mesh display over up to 48 completed entries and adds one scheduling interval. It projects 240–800 ms ahead, capped at three chunks. Stopping, switching to an overhead view or jumping resets extrapolation. The full disk and sight line still take priority. Predictions compete for existing slots and are limited to the smallest of the available capacity, one twelfth of the tracked limit and 40 columns.

On reversal the viewer can reuse clean full meshes for another 520 ms. The return set is capped at one twelfth of the tracked limit and cannot renew itself at rest. A jump beyond the active radius retires obsolete demands immediately. Only the last departing member can cancel a batch. Mixed batches still deliver live members, with identity checks for entries that left and re-entered.

Run `pnpm exec tsx --conditions=development scripts/bench/chunk-flight.ts` on both revisions with the same script. It drives the real scheduler with a fixed 80 ms tick, flat terrain, deterministic I/O and Worker completion times, and a speed of 48 blocks/s. The movement rows cover forward motion, strafing and reversal. A separate 4,096-block jump on both axes tests recovery, followed by four seconds of rest. The simulated path excludes mesh cache hits, neighbor repairs and GPU work.

| Movement metric                                    | Phone before | Phone after | Desktop before | Desktop after |
| -------------------------------------------------- | -----------: | ----------: | -------------: | ------------: |
| Full mesh ready on disk entry                      |       43/234 |     230/234 |          7/442 |       407/442 |
| Visible samples missing a full mesh                |       58/731 |       0/731 |      490/7,093 |       5/7,093 |
| Body reads                                         |          341 |         299 |            401 |           393 |
| Repeated reads                                     |           91 |          78 |            135 |           116 |
| Mesh applications                                  |          838 |         743 |            850 |           777 |
| Evictions before first display after fetch started |            4 |           1 |             17 |            13 |

Both profiles reached complete coverage after the jump with no additional reads, evictions or mesh applications during rest. Pinned jobs can briefly exceed the tracked target. In the desktop run the peak was 385 entries against a 384 target on both revisions.

### Browser comparison against `8e58c78`

On 29 December 2026, two runs per version used fresh Chrome contexts, the published village from the earlier comparison, and the same perspective camera and settings. The second run reversed the build and device order. The production builds used the live API and CDN. Each flight held fast movement for 3.5 seconds forward and 3.5 seconds backward. Intervals were measured between WebGPU surface acquisitions. The loading window ended when the full disk count was reached and chunk queues drained. The separate screenshot check also waited for all wanted tiles. Slow frames can change the distance covered, so the fixed path above is the more useful comparison for cache reuse.

| P95 frame interval in ms, both runs |        Before |       After |
| ----------------------------------- | ------------: | ----------: |
| Phone viewport, loading             | 155.4 / 204.2 | 45.8 / 48.1 |
| Phone viewport, forward             | 216.8 / 207.8 | 49.1 / 51.6 |
| Phone viewport, reverse             | 464.4 / 232.9 | 50.9 / 49.5 |
| Desktop, loading                    |  160.9 / 87.9 | 35.4 / 35.0 |
| Desktop, forward                    |  166.7 / 94.5 | 42.7 / 44.0 |
| Desktop, reverse                    | 259.8 / 173.1 | 63.9 / 53.0 |

The intermediate build with patching alone recorded forward P95 intervals of 53.4 ms and 38.4 ms on the phone and desktop viewports respectively. The prediction test measures earlier detail delivery. These samples cannot establish an additional frame rate improvement from prediction alone. Network latency and retries varied. Cold loads still included isolated long frames, with a phone viewport P99 as high as 395 ms. These tests used desktop hardware, including for the 390 × 844 touch viewport.

Full disk coverage remained 49/49 on the phone viewport and 197/197 on desktop in perspective and orthographic views. Separate checks froze the animated texture tick and excluded UI controls. After all 256 or 384 meshes settled, both phone samples matched at every one of 231,660 pixels. Of 552,000 desktop pixels, six differed in perspective and one in orthographic view. No seam was visible. Unit tests compare the packed attributes and winding of every quad across patch boundaries. WebGPU tests verify handle ownership through mask, resolution and visibility changes.

Next, measure whether scheduling initial patch construction across frames can reduce cold-load spikes without delaying the first visible surface. Compare actual GPU vertex and texture bytes alongside Worker memory. In orthographic views, investigate deferring coarse meshes hidden behind detailed tiles while keeping neighbor inputs and fast fallback on camera switches.

## Returning to a map

Settings offers independent controls for downloaded resources (`resourceCacheEnabled`) and generated terrain meshes (`idbCacheEnabled`). Both default to on. Disabling either preserves its saved entries. Each has its own clear button. The URL parameters override saved preferences for the current visit. To test without either persistent cache, use `?resourceCacheEnabled=false&idbCacheEnabled=false`. The browser's HTTP cache and the viewer's in-memory download cache remain independent. The latter holds up to 16 MiB on mobile and 32 MiB on desktop.

The viewer still checks the active view and obtains current references. Given a reference, the shared downloader checks memory, then IndexedDB, then the selected server or public URL. Model bundles, game data, atlas manifests and images, sky textures, colormaps, raw chunks, Top Map tiles and overlay media use this path. A changed URL can reuse identical bytes. The key includes SHA-256, size, MIME type and format. Each disk hit must pass size and SHA-256 checks. Corrupt entries are discarded and only verified downloads are saved. View heads and delivery leases stay outside this store. A reload still needs the service to identify the current resources.

The per-origin `violet-map-resource-cache` database holds up to 256 MiB of payloads and 16,384 entries. Eviction uses an access-time index with five-minute touch intervals. Entry and byte counts update in the same transaction as each write, so the settings panel can read usage without scanning payloads. Background writes allow up to 32 pending operations and 64 MiB of pending bytes. Opens and reads each have 150 ms deadlines. Write transactions have a one-second deadline. A quota failure pauses new writes for a minute while reads continue. Browser storage restrictions and eviction can reduce reuse.

Mesh reuse also depends on the source scope, world, dimension, coordinates, render root, precision and all nine neighborhood digests or explicit absences. An exact hit can skip the source body entirely for that mesh. A neighbor rebuilding a different mesh may still need that column's NBT. The downloaded resource cache can serve those bytes even after the Worker has released the column.

## Measuring repeated visits

The [revisit benchmark](../scripts/bench/resource-revisits.md) compares cold loads, reloads, browser restarts, switching worlds and returning after a server restart. It can isolate raw resource reuse from mesh reuse. See the [two-world sample](../scripts/bench/resource-revisits-sample.md) for measurements on small filtered selections. Compare encoded HTTP payloads separately from the decoded NBT and GPU memory counters.

For packed public chunks, one CDN object can contain many independent gzip members. The viewer requests only the bytes for the selected chunk and checks its decompressed size and digest. A cache hit can survive a change in the object's URL or the member's byte offset.

See [viewer architecture](viewer-architecture.md) for scheduling, cache admission and GPU ownership.

## Repeatable real-world check

Build and start a server with the intended source world and assets. The benchmark never writes the source world. Use the same world, position, browser GPU and viewport for comparisons:

```sh
pnpm build
pnpm bench:loading --url http://127.0.0.1:3300 --world WORLD --seconds 600 --faults --views --out LOCAL_loading_acceptance
pnpm bench:loading --url http://127.0.0.1:3300 --world WORLD --seconds 120 --cache off --faults --views --compare LOCAL_loading_acceptance/stationary-final.json --out LOCAL_loading_no_cache
```

The isolated browser retains the default perspective, full radius 8, online radius 20 and medium scheduler profile. It waits up to 150 seconds for initial convergence, including pending network/retry work, then observes the full requested stationary duration. Coordinates default to `-28.3,79.4,-25.1`, yaw `155.7` and pitch `-9.8` degrees; override with `--x`, `--y`, `--z`, `--yaw`, `--pitch`. Windows defaults to ANGLE D3D11. `--gpu default` and `--gpu software` select other test environments explicitly.

With `--faults`, it injects resolve HTTP 503, short delivery leases, delayed downloads, body HTTP 409/503, a Worker error, a missing Worker response after moving, a synchronous Worker send failure and WebGPU device destruction and recovery. It rotates the view by 180 degrees, moves 96 and 192 blocks and returns to the original position after Worker recovery. These are browser-side injections; they do not restart the source server or simulate a real S3 provider outage.

With `--views`, it also switches through orthographic top view, a height slice ending at Y=48, perspective top view and the original perspective. Every transition must settle. A height slice must use full geometry, with zero surface-only LOD meshes or Top Map demands. Diagnostic exports and comparison inputs use schema 2 and the `chunkRuntime` owner; the benchmark rejects older schemas rather than inferring missing state.

Success requires full-model terrain throughout the default eight-chunk full-detail disk (or explicit source absence), visible terrain, no terminal errors, no pending retries/cache waits/Worker work or active resolve/body batches, bounded tracking, and no growth in chunk dispatches, mesh requests, mesh applications or retries during the stationary interval. Worker faults must rebuild the pool and settle again. Injected failures and retryable resource admission/lease rejections may recover; other HTTP failures, browser errors or console errors fail the run. The script closes its isolated browser even on failure; the operator remains responsible for stopping the test server.

`report.json`, live samples, diagnostic snapshots and before/after screenshots are written beneath `--out`. Keep these ignored local artifacts when diagnosing a failure. Check device-restored screenshots as well as the counters. The [workspace validation guide](development.md#validation) lists the matching automated checks, including `pnpm test:mobile` and `pnpm test:transparency`. Synthetic scenes check correctness and resource ownership. Assess large-world throughput on the target hardware with representative terrain.

Network totals count encoded HTTP response bodies separately from the viewer's decoded NBT counter. Artifact totals recognize the server resource and public CAS URL layouts; custom CDN layouts remain included in overall totals. `--profile` saves a Chromium CPU profile, performance metrics and animation-frame intervals (FPS and median/P95/P99) for the stationary interval. Profiling adds measurement overhead; CPU samples are not GPU timings, and animation-frame intervals measure browser presentation cadence rather than individual GPU pass time. Compare sequential runs with the same complete resources and no competing validation workloads.

Use `--compare PATH/TO/stationary-final.json` on the opposite cache policy to compare the full-detail chunk set and geometry byte counts at the same position and render identity. A complete neighborhood cache key requires all known inputs to be resident before generation; partial first-display geometry cannot enter that cache.

For historical WebGL measurements, run `git show 13dd506:docs/loading-performance.md` in a checkout with the 0.4.0 release history. Current [display measurements](../renderer/bench/display.md) use WebGPU.
