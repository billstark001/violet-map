# Violet Map

Violet Map is a browser-first Minecraft Java world explorer. It combines a Hono API, a Rust/wgpu WebGPU viewer with Rust/WASM terrain workers, offline asset/top-map tooling, and an optional admin console. It reads standard Java region layouts (`region`, `DIM-1`, `DIM1`, and modern `dimensions/…`) without requiring the Minecraft client to run.

The map needs a WebGPU adapter in a secure context (HTTPS or localhost). See [GPU requirements and memory use](docs/transparency.md) and the [dual-GPU browser benchmark](renderer/bench/display.md).

On a phone, drag to look around and use the flight buttons to move. In either overhead view, pinch to zoom around your fingers. The [touch guide](docs/viewer-and-assets.md#touch-navigation) explains camera switching, graphics settings and frame limits. Desktop users can use the [keyboard and mouse controls](docs/viewer-and-assets.md#keyboard-and-mouse).

## Quick start

Requires Node.js 24+ and pnpm 12.x. Any minor or patch release within pnpm 12 is accepted; the project does not pin or automatically switch pnpm versions.

Building the map viewer and the offline analysis tools also requires stable Rust and wasm-bindgen. The native [renderer and command-line designer](renderer/README.md) build with Cargo alone. For a server-only deployment, see [deployment](docs/deployment.md).

```bash
pnpm install
cd renderer
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.131 --locked
cd ..
pnpm --filter @violet-renderer/wasm build
pnpm --filter @violet-map/server... build
pnpm --filter @violet-map/server db:migrate
pnpm dev:full
```

| Service | URL                     |
| ------- | ----------------------- |
| API     | <http://localhost:3300> |
| Viewer  | <http://localhost:3305> |
| Admin   | <http://localhost:3310> |

`pnpm dev` and `pnpm start` run the server plus viewer. Use `pnpm dev:full` / `pnpm start:full` when the admin UI is also needed.

Docker equivalents are `docker compose --profile light up` and `docker compose --profile full up`. Follow the [database operations guide](docs/database.md#database-operations) to initialize or upgrade the database manually before starting these services; Compose does not run migrations.

## Publish a Java world

Set up a [publisher and public reader](docs/resources.md) with private publication storage and a public resource bucket. Close the world in Minecraft or use a stable copy of the save. Run the same command for the first publication and after each play session.

```sh
pnpm violet-map world publish --from /saves/village --world village --top-map --server-config publisher.yaml
```

The optional `--top-map` flag enables surface tiles for this world. The publisher keeps them up to date on subsequent runs. In **View**, you can use these tiles to extend the horizon in flight and [adjust view distance and fog for each dimension](docs/viewer-and-assets.md#view-distance-and-fog). [Import matching client assets](docs/viewer-and-assets.md#assets-and-local-worlds) once per Minecraft version.

The [terrain export](docs/world-storage.md) keeps block states, biomes and lighting. It omits player data, inventories, entities and unrelated mod files. Coordinates and custom block IDs remain visible. Keep the original save and private control data out of the public bucket. For a complete archive copy, use `world sync` with a private destination.

## Documentation

| Guide | Topics |
| --- | --- |
| [Viewer, assets, and local worlds](docs/viewer-and-assets.md) | Asset extraction, world layout, viewer settings, CLI tools, resource renderers, and limits. |
| [Authentication and users](docs/authentication.md) | Roles, administrator bootstrap, login, user management, and API permissions. |
| [CLI configuration and credentials](docs/cli-configuration.md) | Profiles, settings, state locations, credential storage, and secret references. |
| [Database administration](docs/database.md) | Database drivers, migrations, maintenance, and the optional server library. |
| [World storage and publication](docs/world-storage.md) | Filtered terrain updates, local and remote archives, identity checks and synchronization. |
| [Resource delivery](docs/resources.md) | Server and public modes, private publication state, verification and recovery. |
| [Loading and cache behavior](docs/loading-performance.md) | Mobile diagnostics, terrain detail during flight, browser storage, repeated visits and device recovery. |
| [Native world designer](renderer/designer/README.md) | Build on a read-only snapshot, [locate blocks in a preview](renderer/designer/spatial.md), edit layers and [check a plan](renderer/cli/inspect.md) before exporting a copy. |
| [Server configuration](docs/server-configuration.md) | Deployment YAML, environment variables, and defaults. |
| [Independent deployment](docs/deployment.md) | Production artifacts, Docker services, static API configuration and subpaths. |
| [Viewer architecture](docs/viewer-architecture.md) | Scheduling, runtime, resource and GPU ownership; quality contracts and enforced module boundaries. |
| [Development and releases](docs/development.md) | Workspace packages, validation, version policy, and CI/CD. |
| [Depth-binned transparency](docs/transparency.md) | OIT pipeline, GPU requirements, memory bounds and synthetic-world rendering validation. |

The default server profile is `full`; `light`/`full` scripts select local processes. For a public map without a user database, use `DEPLOYMENT_PROFILE=public`. After `pnpm build`, server runs built Node ESM and web/admin serve their static artifacts without Vite. Production services can run independently; see [deployment](docs/deployment.md).

External map overlays support API/CLI management, versioned external content, media imports and named storage mounts. The viewer renders curves, terrain-aligned regions, images/SVG and static GLB with versioned resource sharing. See [the overlay guide](docs/overlays.md).
