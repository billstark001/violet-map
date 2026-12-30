# Changelog

All notable changes to Violet Map are documented in this file. Entries follow the categories used by Keep a Changelog and use semantic version numbers.

## Version policy

- Versions use `MAJOR.MINOR.PATCH`. Release candidates may append `-rc.N`.
- The root workspace and `@violet-map/*` packages share a MAJOR version and, while MAJOR is `0`, a MINOR version. Each package can ship compatible patches independently. The Rust workspace and `@violet-renderer/*` packages have a separate release line.
- Once MAJOR is stable (at least `1`), package MINOR and PATCH versions may advance independently. Incompatible public API changes require a coordinated MAJOR increase; compatible functionality increases MINOR, and compatible fixes increase PATCH.
- Before `1.0.0`, compatibility is not guaranteed. Prefer a shared MINOR bump for incompatible changes. A targeted security correction may ship as a package PATCH, but its compatibility impact and migration must be explicit.
- A component's package metadata, default executable version, and default client user-agent version must agree where those representations exist. Release build metadata must identify the component version being released; the root package version identifies the shared workspace line, not every independently patched component.
- Published versions are immutable: do not reuse the same package version for different released code. Multiple development commits may retain a version before publication; record changes after a release under Unreleased until assigning their next version.

## Entry and date conventions

- Use `## [MAJOR.MINOR.PATCH] - YYYY-MM-DD` for a shared release line.
- Use `## @violet-map/package [MAJOR.MINOR.PATCH] - YYYY-MM-DD` for a package-specific release, using its exact package name.
- Keep Unreleased first, followed by entries in reverse chronological order. A package-specific entry does not imply that every package has that version.
- For a tagged release, use its publication date; for an untagged historical version, use the version-bump commit's committer date. The initial consolidated development baseline uses the date it is documented. These historical version entries do not assert that an untagged version was published.

---

## [Unreleased]

## [0.5.3] - 2026-12-30

### Upgrade notes

- Existing viewer profiles and links keep their previous distances, vanilla fog and terrain extension off. To extend an existing view, enable **Extend terrain with Top Map tiles** and choose **Distant** fog in [View](docs/viewer-and-assets.md#view-distance-and-fog).
- Top Map v6 remains the default. Upgrade the reader and viewer before enabling [`--wall-colors`](docs/world-storage.md#maintain-top-map-tiles) to bake v7 tiles. Older filtered worlds gain biome generation markers on the next publish from the original save.
- The viewer rebuilds cached meshes as needed. Existing published maps can stay online during the application upgrade.

### Added

- The web viewer saves terrain and fog controls per device, world and dimension. It displays the effective sight limit, tile coverage, fog curves and a 24-hour clock alongside the daylight slider.
- Publishers can sample exposed walls for Top Map tiles. The viewer uses surface colors where a wall sample is unavailable.
- [Flight benchmarks](docs/loading-performance.md#profiling-a-flight) record frame intervals and coverage. An optional profile build records scheduling, uploads and detail changes.
- Violet Designer can render several views in one request. Inspection tools measure spans and gaps, check routes and stair clearance, and detect enclosure leaks.

### Changed

- Perspective views assign online detail using projected size and surface complexity. A verified resident tile can take over coarse surface detail. The viewer prioritizes visible tiles and keeps full models close to the camera.
- The scheduler reuses column data within a planning pass. The viewer rebuilds fewer Top Map patches and avoids copying unchanged coverage masks.

### Fixed

- Camera fog fills confirmed biome gaps using nearby measurements while preserving supplied biome IDs, including on empty terrain.
- Late coverage updates and cancelled movement predictions preserve neighbor dependencies needed to finish full models.
- Native previews and surface picking agree at section seams.

## [0.5.2] - 2026-12-30

### Upgrade notes

- In Violet Designer, replace `frame.angle` with `view.orbit` in degrees. The [spatial workflow](renderer/designer/spatial.md) explains how to convert existing views. The standalone renderer still accepts `angle`.

### Added

- The web viewer supports touch flight, anchored pinch zoom and one-handed view switching. Phones and desktops keep separate graphics preferences. Frame diagnostics report active and idle intervals separately.
- During flight the web viewer prepares the next full-detail chunks using camera velocity and measured load latency. It briefly keeps recently passed models for turns and cancels downloads when the entire batch is obsolete.
- [Violet Designer](renderer/designer/README.md) can move and bookmark cameras, pick visible surfaces or whole voxels, and project blocks back onto a preview. Anchors, local coordinates, slices, measurements and annotated comparisons connect a picked pixel to an edit. The [Designer skill](.agents/skills/violet-designer/SKILL.md) covers the workflow.
- Native previews support external WGSL and cached sun shadows. Site inspections check clearance and corridors from the CLI and Starlark. The volume exporter writes dense voxel data to Java worlds and verifies the result.

### Changed

- The viewer chooses terrain detail using screen coverage, camera motion and surface complexity. Mobile profiles limit cache residency and spread background work across frames.
- Site planning and design fixtures now use Starlark. Node.js drives renderer comparisons and fetches client libraries. The native model audit runs in Rust.

### Fixed

- Native previews render translucent geometry more reliably on Intel integrated graphics.
- The native renderer, standalone viewer and Designer picker now agree on exact section boundaries. A narrow gap between adjacent meshes could show sky through a solid roof or cause a ray to miss both blocks.
- Camera controls switch with the selected view, including input between draws. Leaving the page stops inertial flight. Two-finger panning at a zoom limit keeps the map scale stable.
- Moving to a distant location releases old chunks without rebuilding them at lower detail. The viewer skips unchanged LOD calculations, shares its column budget across Workers and releases evicted WebGPU buffers and textures explicitly.
- Mobile flight limits distant Top Map downloads to the render distance plus a coarse margin. Top Map prioritizes visible tiles, skips fully covered tiles before applying its limit and hides the surface immediately when entering a height slice. Orthographic maps preserve per-block colors outside the full-detail disk when detailed tiles are available.
- Top Map rebuilds only changed patches and their seams as chunks arrive. Distant tiles keep a single draw until coverage changes. Local download contention now gets a short retry, and a failed patch upload no longer stops the render loop.

## [0.5.1] - 2026-12-27

### Upgrade notes

- Upgrade the viewer, API, publisher and WebAssembly modules together. [Re-import the Java client](docs/viewer-and-assets.md#assets-and-local-worlds) and republish the resources and any enabled Top Map layers. The new viewer requires an RGBA atlas (schema 2) and dimension lighting data. Unchanged terrain packs can be reused. Cached meshes rebuild on first use.

### Added

- The renderer builds static models for blocks such as beds, banners, bells and signs from block states. Conduit poses reflect surrounding water and frame blocks. Terrain-only publications still omit block entity content such as sign text.
- Camera fog follows nearby biomes and water levels. Sky color, lighting and fog change with the dimension and time of day.

### Fixed

- Water surfaces, flowing edges and submerged faces now account for adjacent shapes, waterlogged blocks and biome boundaries. Distant terrain and Top Map preserve exposed water and partially covered surfaces.
- Corrected ambient occlusion, emissive lighting and shading on partial faces. Sunlit surfaces remain visible along dark section boundaries.
- Restored camera data on mesh cache hits and prevented stale reads from replacing newer terrain. The importer and reader validate dimension timelines and atlas entries before rendering.

### Changed

- The publisher packs animated textures more tightly. The renderer shares compiled block rules, skips unnecessary work on hidden surfaces and avoids sending duplicate climate data from secondary workers. See the [WebAssembly measurements](renderer/bench/wasm-size.md).

## [0.5.0] - 2026-12-27

### Upgrade notes

- Update the viewer, API and publisher together before using packed terrain. The map now requires WebGPU over HTTPS or localhost. Serve the two WASM modules with `application/wasm`. See [build requirements](README.md#quick-start) and [deployment](docs/deployment.md).
- Use a private publication store and a public CDN that preserves byte ranges. A reader can follow the current publication without a writable source archive or a restart. Keep world backups and publication credentials private.

### Added

- [`world publish`](docs/world-storage.md) exports terrain from a Java save and publishes the first snapshot and subsequent changes with the same command. It filters unrelated mod data, player data, entities and block entities. Signs and containers can lose visual detail.
- `world publish --top-map` can enable surface tiles on the first upload or an existing map. It tracks empty regions, reuses verified tiles and updates terrain and tiles together. Open viewers refresh Top Map availability when the publication changes.
- [`assets import-client`](docs/viewer-and-assets.md#assets-and-local-worlds) reads a local Java client and prepares matching assets, biome colors and dimension lighting. The publisher includes block metadata for Java 26.4.1.
- Public terrain uses persistent region indexes and immutable packs of individually gzipped chunks. A viewer can request a single chunk with HTTP `Range` and verify its content digest. The publisher can reuse unchanged regions and chunks, then atomically switch the private publication head.
- The viewer stores verified downloads in IndexedDB across reloads, world changes and restarts in both delivery modes. [Cache controls](docs/loading-performance.md#returning-to-a-map) let users disable or clear resource and mesh storage independently.
- The [renderer workspace](renderer/README.md) includes native previews, a WebGPU workbench and editing tools with brushes, undo history, layers and Starlark generators.

### Changed

- Rust and WebAssembly handle terrain meshing and offline analysis. The Rust WebGPU display replaces the Three.js and WebGL viewer. Worker preparation overlaps GPU initialization, and the viewer restores the scene after a device loss.
- Public startup batches resource requests. Server projections support conditional reads across compressed responses. Public readers can use cacheable object paths on R2.

### Fixed

- Flight controls limit pitch spikes during turns and keep movement responsive across keyboard layouts. The viewer requests confirmation when browser shortcuts may close the map. [Navigation controls](docs/viewer-and-assets.md#viewer-and-asset-tooling) describe platform limits.
- Switching worlds releases stale view owners and canceled requests. Newly available neighbor data triggers repairs to provisional terrain edges.

## [0.4.0] - 2026-10-23

### Changed

- All workspace packages are synchronized at 0.4.0, with capabilities protocol 2 and overlay display manifest 2. Viewer, admin, CLI and server must be updated together; old resource protocols/configuration are rejected.
- Chunks, atlases/textures/colormaps, top-map tiles and overlay media share deterministic action keys, SHA-256 objects, bounded caching, publication and integrity downloads. Every optional cache permits zero bytes; local files, workspaces and SQLite require explicit selection.
- Delivery is explicitly `server` or `public`, with one resource URL. Remove old media delivery configuration, `url`/`publicUrl` dual references, public-to-proxy fallback, temporary atlas image URLs and atlas-to-individual-texture fallback.
- Baking includes effective override terrain and complete pack/data/light dependencies. Existing v6 payloads remain supported; old freshness records require an explicit rebake.
- Browser scheduling, resource/Worker execution and GPU ownership have explicit module boundaries. One demand record owns requested chunk quality, and one final dispatcher ranks all Worker starts, including prepared cache misses. The render package contains CPU rendering algorithms; browser scheduling and graphics owners live in the web package without forwarding aliases.
- Top Map GPU resources and tile planning have separate owners. Overlay admission, ordering, suppression and curve budgets use pure planners independently of source refresh and GPU execution.
- Static terrain is culled once per frame across transparency passes, with world bounds reused until their matrix or geometry changes. Attention queries remain observational, and inactive attention history has a bounded lifetime. Sixteen transparency bins and the original 192 MiB attachment budget are preserved.

### Added

- The resources package, source-free public reader, separate publisher, durable prepared/retained/backup roots and conditional head commits. Source synchronization requires an explicit completed snapshot/publication; content commits report publication pending/failed separately.
- Resources CLI management uses the online writer by default. Offline operations require `--via local`, explicit configuration and quiescence. See [resource operations](docs/resources.md) and [implementation acceptance](docs/resource-implementation-acceptance.md).
- Optional user-initiated fullscreen keyboard lock captures navigation shortcuts in supporting browsers. Ctrl and R both accelerate all camera modes; Escape remains available to exit. R provides acceleration without relying on browser-reserved modifier combinations.
- Real-world loading acceptance checks complete full-detail coverage, stationary convergence, cache-policy geometry comparisons, transport/lease failures, Worker restart/send/watchdog recovery, WebGL restoration and view/height-slice transitions. Architecture and validation evidence are documented in [viewer architecture](docs/viewer-architecture.md) and [loading performance](docs/loading-performance.md).

### Fixed

- Every scheduling profile preserves the configured full-detail disk regardless of attention, completion or resource pressure. Height slices require complete block models instead of unusable surface-only LOD or Top Map representations; perspective Top Map demand includes camera zoom.
- Mesh jobs own cache/execution state and dependency pins. Obsolete cache callbacks and malformed or misassigned Worker replies cannot clear replacement jobs, consume execution slots indefinitely or strand terrain after recovery.
- Shared resource requests cancel per caller; only the last owner cancels transport. Retiring canceled downloads retain admission budgets until settlement and cannot remove replacement requests. World switches during bootstrap use the latest selection and reject obsolete completions.
- Malformed source coverage cannot fabricate missing chunks. Top Map manifests, artifact identity, resource errors and cache precision are validated explicitly. Verified sky resources retry bounded transient failures before terrain admission instead of retaining substitute celestial images.
- Clicking terrain transfers keyboard focus from forms, and navigation consumes delivered shortcuts in the capture phase across Control/Command modifiers. Native editing and input-method composition remain available; Command release clears potentially stuck movement keys.
- Native Windows paths, portable save names, empty region files, bounded region reads, asynchronous process supervision and graceful Windows shutdown work consistently with explicit storage/resource identities.

### Preserved business contracts

- World/archive identity, override precedence, entity sidecars, asset pack precedence, fixed media versions, retained originals/tombstones, authorization, If-Match and protected world management remain intact. A standalone static runtime configuration may still use the documented 404 behavior.

## @violet-map/web [0.3.1] - 2026-10-18

### Changed

- Web renders terrain, special transparent models and depth-tested overlay walls, curves, images and GLB through a shared sixteen-bin order-independent transparency pipeline. Intersecting glass/water/overlays no longer depend on mesh or triangle submission order. The previous sorted-transparency path is removed; ordered terrain masks and explicitly depth-disabled annotations retain their semantics.
- Transparency uses bounded, aspect-preserving render targets (192 MiB attachment limit), shared live material uniforms, explicit GPU capability/allocation errors and deterministic resource disposal. The viewer requires WebGL2 float render targets, float blending and four color attachments, without a legacy fallback. Finite depth bins remain an approximation and can mix colors at nearby depths.
- Background point sprites retain their screen size when the bounded scene buffer is upscaled, including perspective size attenuation.

### Added

- Production-browser OIT acceptance and CI coverage for alpha/occlusion/cutout behavior, real GLTFLoader alpha-blended materials, perspective/orthographic order invariance, resolution limits, failure-state restoration and resource lifetimes. A four-chunk synthetic world exercises the actual mesher with cross-chunk glass, water and special models; reproduction steps, GPU requirements and memory accounting are documented in `docs/transparency.md`.

## [0.3.0] - 2026-10-18

### Added

- Opt-in public media URLs alongside API proxies via `MEDIA_PUBLIC_BASE_URL` and `delivery=public`, with pinned size/digest verification and automatic proxy fallback. Existing manifest responses remain unchanged; runtime `mediaDelivery: proxy` forces proxy delivery.
- Shared weighted LRU caching, targeted performance benchmarks, and broader storage, rendering, browser and lifecycle regression coverage.

### Changed

- Web uses native Preact/signals without React compat, split panels and CSS Modules. The canvas and viewer controller live outside the UI tree; loading, settings and diagnostics use signals. Admin retains React.
- Admin uses shared session/async controls, verified account menus, logout/revocation and retryable confirmation dialogs; stale requests and duplicate submissions no longer overwrite current state.
- Server caches have bounded retention, oversized-buffer bypass and reusable chunk/entity results. Region-only batches avoid redundant override probes; native asynchronous zlib, packed-index decoding and bulk lighting writeback reduce chunk-processing overhead.
- Full/LOD meshes reuse a bounded CPU cache before IndexedDB. Entity models share baked variants, and mesh packing uses native typed-array conversion. Cache budgets count complete retained allocations and invalidate obsolete results.
- Storage reads, hashing, uploads and binary HTTP responses avoid redundant whole-buffer copies while preserving view boundaries and shared-buffer safety. S3 deletion uses bounded batches and reports per-object failures.
- Overlay triangulation uses Earcut with local coordinates and area checks; contour validation skips disjoint edge pairs. Server/viewer share static GLB policy parsing, and optional media decoders load on first import.
- Shared resource/path validation and block metadata replace duplicated implementations. OXC enforces top-level spacing and type-only imports; benchmark scripts participate in lint/type checks with scoped spacing allowances.

### Fixed

- Flying consumes browser selection shortcuts, including Windows Ctrl+A, while editable controls retain normal selection. Left/right modifiers, pointer-lock failures, lost capture and disposal now have consistent behavior.
- Glass/ice cull touching internal faces while leaves and different glass colors retain theirs. Model coverage, disconnected-tunnel visibility, far-coordinate lookups, texture-variable inheritance and biome-color dictionaries render correctly; affected mesh caches rebuild.
- Stored `Heightmaps.WORLD_SURFACE` data and entity sidecars are read correctly, with packing/offset validation and safe height-scan fallback. Malformed section coordinates, palettes and region filenames fail before unbounded work.
- IndexedDB failures or blocked upgrades fall back to meshing and recover when available. Resource identities include biome/dimension rules and fallback-atlas layout/colors; world switches and disposal cancel pending loads and release resources.
- Partial camera URLs preserve unspecified coordinates; restricted storage/history, background-tab resumes and stalled manifest requests no longer interrupt viewer operation.
- Media HTTP handling supports HEAD, conditional requests, Range/If-Range and CORS without unnecessary blob reads. Errors use consistent response headers; bounded downloads and remote/S3 range reads handle overflow and ignored Range responses correctly.
- Content imports and metadata writes reserve bounded capacity before buffering bodies. Published metadata must match its storage identity/revision; reference reads are reused within each mutation and checked afresh on later operations.
- World/path validation and complete batch checks prevent malformed sync/deletion requests from causing partial changes. Storage roots and cache keys normalize consistently; failed mutations invalidate metadata, and local game-data publication is atomic with validated biome edits.
- Public CLI `overlay manifest` works without login and omits credentials. Relocated maintenance/CLI artifacts retain isolated dependencies; acceptance startup handles colored/fragmented output, bounded diagnostics and timeouts.

### Removed

- Deprecated `WorldReader`/`WorldStorage`, world-named local/S3/cache/scope aliases, `createWorldStorage` and `AppServices.storage`. Use object-storage names and `services.mounts.worlds`; the distinct remote `ServerWorldStorage` protocol and existing HTTP world/sync behavior remain supported.

## [0.2.0] - 2026-10-17

### Added

- External map registrations, immutable overlay revisions and media versions, conditional content APIs and CLI management, named local/S3 storage mounts and independent diagnostics credentials.
- Adaptive Bezier curves, terrain-fragment region masks, finite double-sided walls, PNG/JPEG/WebP/SVG placement and static GLB instances with label/scene lighting, lazy loading, shared pinned resources and bounded disposal.
- Production WebGL acceptance with fixed camera paths, pressure/cancellation/heap checks, isolated real-S3 restore and actual pre-overlay binary/config rollback tests.
- Private quiesced content/blob snapshots and verified empty-target recovery; Railway incremental/full deployment now snapshots external content before world updates.

- Independent render/storage packages, core contracts/formats/default data, AST dependency checks and isolated CLI capability loading.
- Server configuration/service/application factories, public/sync/full capability presets and static Bearer authentication without a user database.
- Frontend runtime API configuration, API/static prefixes, CORS resources and credentials bound to the API URL.
- Built standalone server artifacts, three production Dockerfiles, production Compose, publication checks and three-origin browser acceptance.

- Named CLI profiles, platform configuration/state/cache paths, `--cli-home` and explicit configuration-file overrides, with setting-source inspection.
- Shared server login, identity, logout/revocation, and credential references for API administration and remote world synchronization. Secrets use an optional OS credential-store binding or an explicitly selected private file backend; CI can inject environment variables or files.
- A side-effect-free optional `@violet-map/server/admin` library for direct user/credential operations on already-migrated PGlite or PostgreSQL databases. Database generation/status/migration/baseline remain exclusively in the server deployment tooling.
- PGlite/PostgreSQL management and authorization integration tests, saved-login/world-sync tests, configuration and credential tests, and relocated CLI artifact checks without server, TypeScript execution, or native credential storage.
- An explicit real-system credential-store integration test covering write/read/update/delete, application credential replacement, and verified cleanup in an isolated temporary namespace.

### Changed

- Core mesher/model/colors/light/storage implementations and server/contracts exports are removed; import algorithms from render, adapters from storage, and shared HTTP DTOs from core/contracts. No transitional compatibility exports or legacy symbol aliases are provided. CLI requires only core and declares render/storage/server as optional peers. Existing HTTP paths, data schemas, sync identity checks, authentication and documented deployment settings remain supported.

- The sole CLI executable is `violet-map`, using Commander for every command; user administration now belongs to the CLI package. Former executable names, the server admin CLI, and old command/flag aliases are removed.
- CLI administration defaults to authenticated HTTP APIs; direct access requires `--via database` and an explicit target. Explicit database-directory selection takes precedence over ambient PostgreSQL connection settings.
- Remote APIs distinguish unauthenticated requests (401) from authenticated users lacking permission (403). User roles are checked from current account state; logout and per-user revocation invalidate stored server credentials.
- S3 supports refreshable AWS credential providers and temporary session tokens, while profiles contain only non-secret settings and credential references. Programmatic S3 storage options now take a `credentials` identity/provider instead of separate key fields.
- Core and the optional server library provide built JavaScript exports; workspace development uses an explicit `development` condition. The CLI requires Node.js 24 or newer.

### Deprecated

- Published world-storage interfaces/classes/factory and `AppServices.storage` remain available with deprecation annotations; object-storage names and logical mounts are authoritative. HTTP world paths, CLI synchronization and identity rules remain supported. New internal compatibility aliases are not introduced.

## [0.1.0] - 2026-10-14

Initial consolidated development baseline, including work since the first commit on 2026-07-05. All five packages (`@violet-map/core`, `@violet-map/cli`, `@violet-map/server`, `@violet-map/web`, and `@violet-map/admin`) and the root workspace are versioned at `0.1.0`.

### Added

- Browser-based Minecraft Java world exploration with a Three.js viewer, Hono API, optional admin console, and offline CLI tooling.
- Shared NBT and region parsing, chunk lighting, block-model meshing, biome colors, fluid surfaces, animated textures, and resource-defined block-entity/entity renderers.
- Standard overworld, Nether, End, and custom dimension layouts, with rendering focused on modern Java 1.18+ chunk data.
- Full-detail and level-of-detail meshes, worker-based mesh compilation, camera-aware chunk scheduling, configurable performance presets, and viewer diagnostics.
- Top-map rendering with offline tile baking, stored-light or rebaked-light modes, height data, and online chunk coverage masks.
- Persistent viewer settings and camera state, plus an optional IndexedDB mesh cache.
- Local, S3-compatible, and authenticated remote-server world-storage adapters. CLI synchronization includes identity checks, same-size content verification, dry runs, optional deletion, and explicit force overrides.
- CLI commands for Minecraft asset listing/extraction, biome and dimension data generation, region profiling, and top-map baking.
- Administration for worlds, region uploads, biome data, users, and temporary credentials; guest/viewer/CI/admin/root roles with an optional environment-managed root account.
- Drizzle-backed persistent PGlite and PostgreSQL user databases, password login, and user-bound bearer credentials.
- YAML and environment configuration, development and production scripts, Docker Compose light/full profiles, and a manually dispatched world-sync workflow.
- Violet Map branding, viewer/admin icons, and a script to export branding variants.
- Package metadata as the version source, metadata-derived CLI `--version` output, coordinated and package-specific version updates with policy validation before writes, and CI validation of the shared release-line policy.
- pnpm 12, oxlint, and oxfmt tooling with lint, formatting, type checks, regression tests, and package builds in CI.
- Critical-cell ranking, bounded asynchronous work, server I/O limits, mesh-compilation optimizations, and efficient top-map height scanning.
- NBT/chunk/region validation, checked storage ranges and paths, missing-object detection, and cache invalidation after world-file writes.
- Atomic user changes, retryable database initialization, and bounded request bodies and chunk reads.
- Asset-extraction failure recovery and top-map bake/cache invalidation.
- Tile-scheduling and mesh-worker recovery, texture-atlas dimension preservation, and stale cache/mesh result protection.
