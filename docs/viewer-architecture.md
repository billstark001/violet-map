# Viewer responsibility boundaries

[Back to README](../README.md) · [Touch navigation](viewer-and-assets.md#touch-navigation) · [Loading and recovery](loading-performance.md)

The viewer remains one package. Directory boundaries express ownership and are checked by `pnpm boundary:check`, including type-only imports, dynamic imports and browser globals in decision modules.

The map loads `@violet-renderer/wasm` in each mesh Worker. Rust owns NBT decoding, column residency, model baking, lighting, visibility, full-detail and LOD meshing. The main thread loads `@violet-renderer/wasm/display`. Its Rust module owns WebGPU presentation, resident meshes, sky, atlas sampling, overlay materials, transparency and culling. The native renderer and standalone viewer share the wgpu pipeline, attachment formats, culling math and transparency shaders. The streaming map adds its own vertex layout and materials for full-detail, LOD, top map and overlays.

A Worker keeps the existing world and dimension key and resolves its eight horizontal neighbors when preparing a column. The stream reads stored light channels and reconstructs missing channels per column. Cross-column relighting after edits is available in bounded scenes via the native `--relight` option and the standalone workbench. The map still uses the stored-light-first streaming policy. A stream can intern up to 65,536 distinct block states and 256 biomes before it must be recreated.

## Principles

1. **Scheduling owns decisions.** Camera demand, desired representation, quality guarantees, admission, priorities, dependency/repair promotion, dispatch, retry deadlines and residency victim selection belong in `packages/web/src/scheduling/`.
2. **Execution owns effects.** HTTP lifetimes, request generations, cache operations, Worker creation/messages/restarts, timers and applying decisions belong in `runtime/` and `resources/`. Device detection is an adapter; the resulting budget policy is pure.
3. **Display owns GPU objects.** A scene owns the GPU handles it creates and releases them exactly once. It applies supplied quality eligibility and visibility information; it does not invent distance/quality promises.
4. **Contracts contain data.** `view/` contains immutable camera snapshots, spatial definitions, representation capabilities and mesh/display records. Decision modules never receive mutable cameras, meshes, Workers, DOM objects or clocks.
5. **One owner per demand.** `ChunkScheduler` owns chunk demand records; `TopMapScheduler` owns tile demand records. Executors report actual resource/mesh state and never copy target quality, attention or priorities into their entries. A missing or expired demand cannot be recovered from executor metadata.
6. **One final Worker dispatcher.** Cache lookup and input preparation do not consume a Worker execution slot. Ready jobs return to `ChunkScheduler`, which rechecks current demand and entry identity, sorts current priorities and chooses Worker indices. Cache completion order and executor map iteration never determine execution order.
7. **Separate presentation, validity and residency.** Displayed geometry can remain visible during repair. Its presentation precision and content validity are different measurements. Releasing decoded Worker inputs does not discard completed geometry or create new demand.
8. **Share mechanisms without erasing strategy.** Chunk attention, tile distance/zoom and overlay layer order are different planners. They share explicit budgets and contracts while retaining their own quality and ordering rules. Network admission, decoded-input memory, cached bytes and GPU resources have separate lifetimes and limits.
9. **No compatibility paths or implicit recovery of old state.** Consumers import the owning module directly. Removed modules and exports have no forwarding files or aliases. Unknown LOD values fail explicitly; there is no fallback target derived from a stale displayed mesh or legacy entry fields.

Optional cache misses, transient transport retries, source lease renewal, absent source cells and Worker restart are explicit supported recovery operations. They preserve the selected source identity and current requested quality; they never switch delivery targets, render roots or old APIs.

Resource kinds and error codes each have one shared runtime/type definition in core. Browser clients validate complete error documents instead of casting arbitrary strings or inferring missing retry flags. Invalid error documents are reported explicitly as HTTP transport failures; they never select another resource or delivery target.

Shared downloads are owned by individual job records. Only a live, non-aborted job may accept another owner. A retiring canceled transfer continues to consume its byte/request budget until it settles, and cleanup removes that exact job. Active bytes are derived from those records; an old completion cannot remove a replacement or release its budget.

Resource-head requests and body downloads share the same per-caller cancellation mechanism. Canceling one waiter does not cancel another owner's transport; the last owner synchronously ends transport. World metadata has one selection lifetime, independent of global render-root preparation. Bootstrap follows the latest selected world, and switching context releases old terrain before awaiting new metadata. Obsolete world errors cannot affect the replacement context.

## Ownership

| Owner | Responsibilities |
| --- | --- |
| `state/terrainSettings.ts`, `view/terrainView.ts` | Resolve device defaults, world and dimension overrides, session parameters, effective terrain extent and fog limits |
| `diagnostics/terrainProfiler.ts` | Install and remove synchronous timing probes in a [profile build](loading-performance.md#recording-individual-operations) |
| `scheduling/chunkView.ts`, `cameraGridTracker.ts` | Camera attention, stable admission, promised full-detail disk, critical rays, desired full/LOD representation |
| `scheduling/chunkPrediction.ts` | Estimate time to first display and forecast disk centers from horizontal motion |
| `scheduling/viewportProjection.ts`, `viewportDetail.ts` | Estimate visible screen area and pixels per block, rank optional detail and retain recent upgrades during a turn |
| `scheduling/chunkScheduler.ts` | Authoritative demand, IO work admission, current-priority mesh preparation and final Worker dispatch/acceptance |
| `scheduling/chunkPolicy.ts`, `chunkRetention.ts`, `chunkResidency.ts` | Quality predicates, retry policy, tracked-entry eviction and decoded-input/display retention selection |
| `scheduling/topMapPlanner.ts`, `topMapScheduler.ts` | Distance/zoom demand, online coverage, tile load/cancel/evict plans and late-completion quality |
| `scheduling/overlayPlanner.ts`, `overlayPolicy.ts` | Source/layer/feature eligibility, ordered activation, suppression and adaptive curve budgets |
| `scheduling/resourceBudget.ts`, `profiles.ts` | Hardware budget policy and user-selected throughput/attention tuning |
| `runtime/chunkRuntime.ts`, `chunkIo.ts` | IO/cache/Worker execution, request leases, dependency pins, health/restart, actual operation state |
| `runtime/topMapRuntime.ts`, `view/topMapSurface.ts` | Manage tile requests, identity and display updates. Extract surface height and complexity hints from resident tiles. |
| `runtime/overlayRuntime.ts`, `overlayMediaLoader.ts` | Overlay source/ETag/refresh lifetime and pinned media byte loading |
| `runtime/viewerResources.ts`, `skyTextures.ts`, `resources/load.ts` | Complete render-root preparation, supported sky texture layouts, bounded admission retries and cancellation |
| `runtime/keyboardLock.ts`, `view/navigationKeys.ts` | User-initiated fullscreen/keyboard capture lifetime and the shared navigation key contract; no scheduling or GPU ownership |
| `runtime/capabilities.ts`, `state/settings.ts` | Detect the primary input profile and device limits. Store separate mobile and desktop graphics preferences. |
| `ui/TouchControls.tsx`, `ui/touchKeys.ts`, `render/touchGestures.ts`, `render/controls.ts` | Track flight button holds and canvas gestures independently and apply input to the selected camera |
| `render/framePacing.ts` | Choose the scene pixel ratio and frame deadlines, wake on input and collect separate active and resting frame statistics |
| `resources/` | Shared verified downloads, resource-view identity/renewal, mesh cache and reference-counted media resource pool |
| `render/chunkScene.ts`, `topMapScene.ts`, `overlayScene.ts` | GPU ownership, geometry replacement, clip/connectivity/frustum visibility and display feedback |
| `render/topMapMesh.ts`, `render/topMapScene.ts` | Build coverage-aware terrain patches and replace changed patches while retaining the tile texture |
| `render/viewSnapshot.ts` | Application camera to immutable view-state conversion |
| `render/display.ts` | Typed map handles, browser image pixels, WebGPU initialization, camera and lighting parameters |
| `renderer/gpu/src/map.rs`, `sky.rs`, `overlay.rs` | Streamed GPU resources, sky, GLB geometry and materials, projected masks and compositing |
| `render/overlayMedia.ts` | Decode supplied bytes into display resources; never select or download another URL |
| `render/viewerEngine.ts` | Composition root, camera/control/environment setup and frame wiring; no terrain work queue |
| `worker/meshWorker.ts` | Own a Rust/WASM column stream, dispatch full and LOD jobs, and transfer packed arrays to the display thread |
| `diagnostics/` | Observation and summaries; diagnostics do not affect demand, quality or dispatch |

The server's resource admission/publication budgets remain server-owned. A browser's camera demand cannot own another process's work queue or resource lifetime.

## Quality contracts

Every performance profile reserves enough tracked capacity for the entire configured full-detail disk. Completion, cache policy, low attention, neighbor satisfaction and resource pressure cannot downgrade that disk. Full and LOD dispatch use the same target predicate as result acceptance.

[Flight prediction](loading-performance.md#predictive-flight) competes for space after the current disk and sight line. At street level and at altitude, [screen coverage](loading-performance.md#terrain-detail-in-flight) also influences demand outside the disk. The scheduler uses spare capacity to refine existing meshes. Missing geometry, repairs and dependencies can still proceed when the refinement budget is exhausted.

Transparency retains sixteen depth bins and the 3,145,728-pixel target cap (192 MiB before driver overhead). A scheduling or resource-budget change must preserve that rendering precision.

The display keeps bounds with each uploaded mesh. Once per frame, Rust intersects camera-relative boxes with the WebGPU frustum and builds draw lists shared by the opaque and transparency passes. The high part of the eye position travels separately from the view matrix, which includes the residual translation for sub-block camera motion. The main thread retains camera control, overlay admission, curve sampling, ring triangulation and top-map mesh construction. On device loss it opens a fresh canvas using the verified resources for the current render root, restores the cameras and reschedules terrain. A newer resource generation supersedes any in-flight recovery.

Surface-only representations cannot display a height slice below their generated/baked surface. The view contract exposes that capability: chunk scheduling requests full models for such views, and tile scheduling does not load an unusable Top Map representation. Section clipping and actual GPU visibility remain display operations.

Source absence, transient errors, pending work and completed empty geometry are distinct states. Context changes revoke request generations. Old responses cannot update a replacement entry, and old cleanup cannot release a newer request.

Chunk source coverage requires an exact 128-byte mask for every region. Decoding rejects malformed coordinates, duplicate regions, missing masks and truncated masks as a whole projection. There is one region-to-mask map, with no unmasked-region compatibility mode. Invalid or unavailable coverage leaves source presence unknown, so normal per-chunk resolution must establish presence/absence; it cannot fabricate holes. Diagnostics distinguish loading, ready and failed coverage. The loading acceptance oracle independently validates the same wire contract before checking full-detail guarantees.

Top Map execution has one request-to-AbortController map and one region-to-artifact map. The manifest decoder requires an explicit availability state and complete current artifact references. Tile admission checks that exact artifact before downloading. Decoded payloads must match the requested dimension and region. The runtime marks a tile resident only after its initial upload succeeds. On a coverage change the scene stages replacement patches before releasing the old handles. If an upload fails, the scene releases the partial replacements and the runtime drops the tile so chunk geometry can remain visible while the tile awaits retry.

The main thread starts streaming display WASM during configuration IO. Adapter and device selection and pipeline validation overlap resource preparation. The loader fetches the sky alongside the model bundle, block data, biomes, dimensions and colormaps. After verifying the complete root, it serializes the Worker asset payload once for the pool. The mesh cache key uses a schema version and the verified server `renderRoot` digest. The digest includes the model bundle, game data, atlas and both colormaps. Changing the mesh encoding or the client interpretation of those inputs requires a schema bump in `resources/renderKey.ts`.

During initial startup the normal chunk scheduler can run against a camera snapshot while WebGPU is opening. `TerrainBuffers` keeps live layer handles and final visibility until it can upload them. At one eighth of the Worker byte budget, staging pauses new IO and mesh work. Jobs already in flight can still complete. A rejected upload discards its column and schedules a rebuild that bypasses its cached mesh. The first live view update takes over scheduling and ends the preload timer. World, dimension or resource changes dispose obsolete preparation. Recovery keeps the previous controls live until the new canvas takes over and does not start another speculative pool.

Explicit retryable resource failures use bounded backoff and a 30-second deadline per selected load. Cancellation ends both IO and retry waits. Malformed or unverified data fails explicitly. Supported Minecraft image layouts are selected only by explicit source absence. Missing sky images allocate no celestial geometry or textures. Diagnostics record the actual selected texture IDs.

The mesh cache requires one explicit LOD step: 1 means full geometry and 2/4/8 mean LOD geometry. It derives representation from that step instead of accepting an independent, possibly contradictory mode or default precision. Invalid steps and representation mismatches are contract errors even when caching is disabled; only valid cache reads may become optional storage misses.

A Worker send failure revokes the rest of the dispatch plan for that pool. Cleanup releases execution slots and dependency pins before a replacement pool can consume a newly ranked plan. Static Top Map materials use a static shader and own no placeholder animation textures.

Each mesh job owns its execution phase, cache identity, dirty token and, once dispatched, its Worker index. Worker loads and active-task counts are observations of those jobs, with no parallel version registry or mutable counters. The entry records only its current pending version and scheduling-visible work flags. Finishing an obsolete job cannot clear a replacement's flags, and an unresolved cache lookup loses ownership when its job is revoked. Replies must match the assigned Worker as well as the task's version, chunk, kind and LOD step before releasing ownership.

Eviction plans include pending work and dependency pins. Tracked-entry eviction and decoded-input release share the same active-work predicate. The executor validates that precondition when applying an eviction; a violated precondition is an explicit error.

Display feedback contains the actual representation, version, LOD step and geometry bytes. Available full/LOD geometry counts are derived observations, including retained geometry during repair; neither the scene nor executor stores parallel readiness flags. Empty completed geometry still satisfies demand, while error, retry and dirty state remain independent observations. Settled loading checks require every pending flag and dependency pin to be released.

Attention queries and cell snapshots never realize future importance into integration state. Rank-free updates skip ranking work; half-lives retain double precision instead of replacing an underflowed value with a default. Tracker grid history retains active chunks, their one-chunk neighbor halo and cells belonging to live chunk records, plus at most 64 inactive chunks ordered by camera activity. Observation cannot renew history. Releasing a history chunk refreshes adjacent cached neighbor penalties. This bounds movement history independently of travel distance while preserving active attention, live precision and the full-detail contract.

## Validation

Follow the [workspace checks](development.md#validation) to build the WASM bindings and web assets before running browser tests. Use `pnpm test:mobile` for touch and desktop navigation, `pnpm test:frontend` for site integration, `pnpm test:overlays` for external content and `pnpm test:transparency` for WebGPU rendering and Top Map patch ownership.

For real-world loading/recovery and retained full-detail geometry comparisons, follow [loading performance](loading-performance.md). External game installations and saves are read-only inputs: keep generated assets, runtime state, caches, baked maps, screenshots and reports in an explicit project test directory. Verification servers disable source mutation and publication and must be stopped after testing.
