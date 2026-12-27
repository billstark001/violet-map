# Independent production deployment

[Back to README](../README.md)

The deployment profile controls access to the API. [Resource delivery](resources.md) independently determines whether browsers fetch objects from the API or a public origin. To update a map from a local save without redeploying the reader, configure both processes to use the same private publication store and follow the [world publication guide](world-storage.md).

Builds use the workspace. Running services need only their own artifacts. Server does not serve or depend on either frontend; web/admin can point to an external API and start while it is unavailable.

The map needs HTTPS or localhost and a device with WebGPU enabled. A plain HTTP LAN address may load the UI but cannot initialize the map. Serve both WASM files with `application/wasm` and allow their URLs under the configured static prefix. See [GPU requirements](transparency.md).

## Updating a public map

Deploy the matching viewer and API before publishing packed chunks. Give the publisher write access to the private control store and the public bucket. The reader needs read access to the control store. Keep credentials and private manifests out of the web build and the public bucket. The publisher switches the current publication atomically after the new objects are ready. Readers can then serve the updated map without a new image or a restart.

Each chunk in a pack occupies a separate gzip member. The viewer reads its byte range and verifies the decompressed chunk. Serve packs as `application/octet-stream`, preserve the stored bytes and allow the viewer origin through CORS. Disable automatic compression or transformation of pack objects. Check that a single HTTP `Range` request through the CDN returns `206 Partial Content` for the requested interval. A full-object `200` response fails the viewer's range check.

## Node artifacts

```bash
pnpm install --frozen-lockfile
pnpm build
pnpm --filter @violet-map/server deploy --legacy --prod /srv/violet-api
```

`deploy --legacy` selects pnpm's deploy implementation without injected workspace dependencies. The deployed directory contains package metadata, `dist`, bundled resources/migrations, core/storage and production dependencies. It has no application sources, render/web/admin, tsx or TypeScript. Move this entire directory, including its internal `node_modules` links, together. Runtime requires Node.js 24+ and is independent of the repository or working directory:

```bash
cd /srv/violet-api
DEPLOYMENT_PROFILE=public DATA_DIR=/srv/violet-data \
  WORLDS_DIR=/srv/violet-data/worlds ASSETS_DIRS=/srv/violet-data/assets \
  node dist/src/index.js
```

For `sync`, add `STATIC_API_TOKEN` from the environment. For `full`, supply the database target and run `node dist/src/db/maintenance.js migrate` before starting; migrations never run on startup. Bundled defaults and migrations resolve relative to module URLs; world, asset and writable data directories resolve through configuration.

Deliver `packages/web/dist` and `packages/admin/dist` independently. They have no runtime npm dependencies. Any static host can serve them, or use the bundled Node server:

```bash
API_BASE_URL=https://api.example.com/violet/ node /srv/violet-web/serve.mjs 3305
API_BASE_URL=https://api.example.com/violet/ node /srv/violet-admin/serve.mjs 3310
```

`API_BASE_URL` writes `{ "apiBaseUrl": "https://api.example/violet/" }` at startup. Read-only static hosts install that file before startup and serve it with no-store. Capabilities protocol 2 is required; incompatible or unavailable APIs show an error. Runtime configuration contains no transport choice or credentials. See [Unified resources](resources.md).

Workspace `pnpm start` and `start:full` pass `http://localhost:3300/` as the default API for their static frontend processes. Set `API_BASE_URL` to override it. Direct static hosting retains the runtime file/origin behavior above.

For frontend subpaths, build each base separately:

```bash
VITE_BASE_PATH=/map/ pnpm --filter @violet-map/web build
VITE_BASE_PATH=/console/ pnpm --filter @violet-map/admin build
STATIC_BASE_PATH=/map/ API_BASE_URL=https://api.example.com/violet/ node packages/web/dist/serve.mjs 3305
STATIC_BASE_PATH=/console/ API_BASE_URL=https://api.example.com/violet/ node packages/admin/dist/serve.mjs 3310
```

The built static base and hosting base must agree. API prefixes are independent: the reverse proxy forwards `/violet/api/...` as `/api/...`. No rebuild is needed to replace the API address. Tokens are saved by normalized API base, including its prefix, and old unbound tokens require explicit reentry. Configure `CORS_ORIGINS` with the frontend origins; methods, Bearer preflight and exposed ETag/Range/retry headers are provided by server. Fetch does not use cookies.

## Containers

`compose.yaml` remains a source-mounted development setup. Production uses `Dockerfile.server`, `Dockerfile.web`, `Dockerfile.admin` and `compose.production.yaml`:

```bash
docker compose -f compose.production.yaml up --build -d server web admin
# Or start only a frontend against an already deployed API:
API_BASE_URL=https://api.example.com/violet/ docker compose -f compose.production.yaml up --build -d web
```

No production service has `depends_on`. Server defaults explicitly to `public`, with a writable named `/data` volume. The frontend images contain only static output and Node's static server; the API image contains the deployed server production artifact. Runtime stages use the `node` user and do not install workspace tools. Build context excludes worlds, user databases, extracted assets, node_modules, dist, temporary files and Git history. Supply your own data/asset mounts and secret environment when deploying.

For a full user deployment, stop the API, set `DEPLOYMENT_PROFILE=full`, and run maintenance using the same volume/env as server:

```bash
DEPLOYMENT_PROFILE=full docker compose -f compose.production.yaml run --rm server node dist/src/db/maintenance.js migrate
DEPLOYMENT_PROFILE=full docker compose -f compose.production.yaml up -d server
```

Pass root or PostgreSQL settings explicitly as appropriate. Maintenance is independent of HTTP features and uses no admin Bearer token. PGlite requires the API to be stopped while using its directory. Public/sync do not create or inspect a user database even if database/root environment values exist.

For static prefixes with Docker, build with `--build-arg VITE_BASE_PATH=/map/` (or `/console/`) and run with the matching `STATIC_BASE_PATH`. `API_BASE_URL` must be reachable from the browser; a container-only service hostname is unsuitable.

## Acceptance

After building, run `pnpm boundary:check`, `pnpm test:production`, `pnpm --filter @violet-map/cli test:artifact`, `pnpm --filter @violet-map/server test:db:artifact` and `pnpm test:frontend`. The browser test needs Playwright Chromium (`pnpm exec playwright install chromium`); on macOS it defaults to installed Google Chrome, override with `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH`. CI builds `/map/` and `/console/` and verifies three origins, the `/violet/` API prefix, CORS Canvas/WebGPU, Bearer uploads/Range and token isolation.

With a local Docker engine, `pnpm test:containers` builds the three production images and tests independent frontend startup plus public/sync/full server containers.

See [external overlays and named storage mounts](overlays.md) for storage, content API/CLI and viewer contracts. The [release and recovery guide](overlay-release-acceptance.md) provides one-root/two-root examples, content snapshots and the old-binary/old-config rollback procedure.
