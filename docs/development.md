# Development and releases

[Back to README](../README.md)

## Packages

| Package | Purpose |
| --- | --- |
| `@violet-map/core` | Neutral world data, NBT/region codecs, top-map formats, HTTP contracts, storage interfaces and concurrency utilities. |
| `@violet-renderer/data` | One set of block overrides, biome definitions, dimensions, registered models and mesh contracts for Rust and TypeScript. |
| `@violet-renderer/wasm` | Browser and Node bindings for the standalone Rust rendering workspace. |
| `@violet-map/storage` | Local/S3/HTTP adapters, caching, prefixes and synchronization; depends only on core. |
| `@violet-map/resources` | Resource generators, bounded object/action repositories, views, publication and optional persistence; depends on core/storage. |
| `@violet-map/cli` | The `violet-map` CLI: assets, maps, profiles, credentials, and API/direct user administration. |
| `@violet-map/server` | Hono API, world service, database/user services, and a side-effect-free optional `server/admin` library. |
| `@violet-map/web` | Browser viewer with separate scheduling, execution, resource, display and diagnostic owners; see [viewer architecture](viewer-architecture.md). |
| `@violet-map/admin` | Admin UI for worlds, uploads, biome data, users, and temporary credentials. |

## Building the renderer

Follow the [quick start](../README.md#quick-start) before typechecking or testing a clean checkout. Rebuild `@violet-renderer/wasm` after changing Rust. Its default browser entry initializes the CPU module in a dedicated Worker. Node analysis reads the same binary from disk. The map loads a separate WebGPU module through `@violet-renderer/wasm/display`. The production application and the independent viewer share the Rust GPU crate. The production server does not depend on the WASM package. Both renderer packages have a separate release line from the map applications. See [the Cargo workspace](../renderer/README.md) for native previews, WebGPU and the brush protocol.

Use `pnpm build:viewer` and `pnpm test:viewer` for the separate WebGPU workbench on a compatible GPU host. Run the test with `VIOLET_VIEWER_SNAPSHOT` pointing to a prepared scene for local file import coverage.

For the [native designer](../renderer/designer/README.md), run `cargo build --release --locked -p violet-designer` in `renderer/`. The workspace tests exercise camera movement, projection, anchors and editing offline. The [hall preview test](../renderer/bench/hall-view.md) uses a full snapshot, the matching Java client JAR and a GPU to compare picked pixels with rendered changes.

For the standalone [seed-based terrain experiment](seed-terrain-prediction.md), run the seed-zero example with Rust alone. The guide also covers WebAssembly, the optional Java reference and comparison with a local save. The viewer and server do not use this sampler.

## Validation

Oxlint loads the maintained `@stylistic/padding-line-between-statements` rule through its JS plugin support. Top-level functions (including assigned arrow functions), classes and module sections require a blank line. Consecutive imports, reexports and ordinary variable declarations may remain grouped; function bodies are unaffected. Run `pnpm exec oxlint --fix packages`, then `pnpm format` to apply spacing and formatting together. `pnpm lint` checks this in CI, and a fixture test verifies both the required and exempt cases.

Run the following checks from the workspace root after installing the [build prerequisites](../README.md#quick-start). Build the web packages before checking types and running browser tests so the generated WASM bindings and production assets are current.

```bash
pnpm version:check
pnpm boundary:check
pnpm lint
pnpm format:check
cd renderer
cargo fmt --all --check
cd ..
pnpm build
pnpm build:viewer
cd renderer
cargo test --workspace --locked
cd ..
pnpm typecheck
pnpm test
pnpm --filter @violet-map/cli test:artifact
pnpm --filter @violet-map/server test:db:artifact
pnpm test:production
pnpm test:release
# Browser acceptance also supports /map/ and /console/ builds.
pnpm exec playwright install chromium
pnpm test:viewer
pnpm test:mobile
pnpm test:frontend
pnpm test:overlays
pnpm test:transparency
# Requires Docker Compose.
pnpm test:containers
```

`pnpm test:mobile` runs the production map in Chromium with a touch viewport and a desktop viewport. It checks flight and map gestures, keyboard controls, resolution, saved preferences and active and idle diagnostics. For frame timings, follow the [mobile benchmark](loading-performance.md#mobile-rendering-and-diagnostics) and record the device, viewport, pixel ratio and frame limits.

These commands run on Windows, macOS and Linux without Unix shell environment assignments. Asset extraction reads JARs in Node and does not require `unzip`. Artifact and benchmark subprocesses reuse the active pnpm executable. Run their checks through the documented pnpm scripts. Local browser checks prefer installed Chrome on macOS and Windows when available, then Playwright Chromium. Set `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to explicitly select another executable. The rendering tests require a functioning WebGPU adapter.

Git keeps text files as LF on every platform through `.gitattributes`, so `format:check` also works with Windows `core.autocrlf=true`.

CI includes native Windows and macOS jobs for unit tests, builds, relocated artifacts and frontend acceptance, alongside Linux verification with PostgreSQL and containers.

To exercise the real OS credential store on a machine with an unlocked keychain, run `pnpm --filter @violet-map/cli test:keychain` explicitly. This integration test uses a temporary CLI home and its isolated random keychain namespace, checks native write/read/update/delete and the application's replacement lifecycle, and verifies cleanup of every test entry and the temporary directory. It never reads or changes existing CLI credentials. It is excluded from `pnpm test` and CI because those environments may not have an accessible credential store.

## Versions and changelog

Follow the [changelog and version policy](../CHANGELOG.md). Run `pnpm version:set <version>` for the root and all `@violet-map/*` manifests, or `pnpm version:set <version> --package @violet-map/cli` for a compatible CLI patch. Both commands validate the proposed versions before writing. The renderer, Minecraft data and file formats advance independently.

Run `pnpm version:check` and `pnpm violet-map --version`, update the [standalone publisher example](cli-configuration.md#optional-command-capabilities) to match the package versions, and complete the production checks before publishing. Keep the changelog's Unreleased section first and date a tagged release with its publication date. The version commands update or validate local metadata only.

## CI/CD

[`ci.yml`](../.github/workflows/ci.yml) checks Linux, Windows and macOS on pushes and pull requests. Source checks run before compilation. Each runner builds the workspace and standalone viewer, runs the Rust and Node tests, checks relocated artifacts and drives Chrome with Playwright. All three platforms run mobile acceptance. WebGPU tests select SwiftShader for isolated CI fixtures. Use ordinary browser defaults for hardware benchmarks.

All three platforms exercise PGlite. Linux also checks PostgreSQL 17, database migrations and prefixed web and admin sites. Windows and macOS run the resource smoke benchmark. A separate Linux job builds and tests the production containers from a fresh checkout. Relocated CLI tests run built JavaScript without server, TypeScript sources, tsx, or a native keyring, then exercise optional direct access after adding server.

[`world-sync.yml`](../.github/workflows/world-sync.yml) runs on manual dispatch. Configure repository secrets for the selected destination.

- Server: `VIOLET_SERVER_URL`, `VIOLET_SERVER_TOKEN`
- S3: `S3_BUCKET`, `S3_ENDPOINT` (optional), `S3_REGION`, `S3_PREFIX` (optional), `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY`, `S3_SESSION_TOKEN` (optional)

The workflow accepts the checked-in archive directory, target world name, destination type, and explicit `delete`/`force` switches. Use an issued CI credential with the least privilege necessary.

Production artifacts and independent Docker services are described in [deployment](deployment.md). CI also runs AST package-boundary checks, relocated production server tests, package publication checks and three-origin browser acceptance with static/API prefixes.

Overlay validation, the isolated S3 option, resource budgets and paired binary/config rollback are described in [overlay release acceptance](overlay-release-acceptance.md). `test:release` builds the pre-overlay Git revision to exercise actual old binaries and uses temporary directories. `VIOLET_ACCEPTANCE_ENV_FILE` opts into an existing S3/R2 bucket under a random isolated prefix; no extra hosted service is required. Without it only that S3 case is skipped. Use local PostgreSQL with `TEST_DATABASE_URL` to include all database cases.

## Performance measurements

Use the [revisit benchmark](../scripts/bench/resource-revisits.md) for browser download totals, the [loading check](loading-performance.md#repeatable-real-world-check) for convergence and fault recovery, the [flight benchmark](loading-performance.md#predictive-flight) for full-detail readiness during movement, and the [WebGPU benchmark](../renderer/bench/display.md) for frame latency. Keep browser, GPU, camera, world and assets fixed between runs.

The following tools measure individual operations. Run them from the workspace root with `pnpm exec tsx --conditions=development` followed by the script and arguments. Use read-only inputs and compare results on the same hardware.

| Script and arguments | Measurement |
| --- | --- |
| `scripts/bench/mesh-cache.ts 500` | Cold IndexedDB reads and warm buffer reuse in an isolated browser. |
| `scripts/bench/chunk-decode.ts r.0.0.mca r.-1.-1.mca` | Codec agreement, batch latency and event-loop delay on large records. |
| `scripts/bench/chunk-height.ts r.0.0.mca r.-1.-1.mca` | Stored heights checked against column scans. |
| `scripts/bench/packed-array.ts r.0.0.mca r.-1.-1.mca` | Block and biome palette decoding compared with BigInt extraction. |
| `scripts/bench/object-compare.ts r.0.0.mca` | Content comparisons with resident source bytes. |
| `scripts/bench/triangulation.ts` | Convex and concave overlay triangulation with geometry checks. |

For the read-only server-cache soak, use `pnpm exec tsx --conditions=development --expose-gc scripts/bench/server-cache.ts /path/to/world 1200`. The world must contain overworld regions `r.0.0.mca` and `r.-1.-1.mca`. The final argument sets the duration in seconds. Compare retained bytes, post-GC heap and RSS separately.
