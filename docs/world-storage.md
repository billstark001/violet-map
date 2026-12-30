# World storage and safe synchronization

See [Unified resources](resources.md) for delivery modes, persistence, publication and recovery.

[Back to README](../README.md)

World names are single portable directory segments, including Unicode, spaces and URL characters such as `#` and `%`. HTTP callers encode the complete name as one URL component. Empty names, path separators, control characters, Windows-invalid filename characters, reserved device names and trailing dots/spaces are rejected; names are at most 255 UTF-16 code units. This is shared by server operations, CLI world synchronization and overlay registrations so a world cannot escape or alias its mount. Creation validates level names and every dimension before any write; malformed JSON/metadata returns HTTP 400 without leaving a partial world.

## Publish all generated terrain

Use the same command for a first upload and after each play session. Exit the world first or take a stable filesystem snapshot. Run this from a built workspace or [install the publisher and its peers](cli-configuration.md#optional-command-capabilities).

```sh
pnpm violet-map world publish --from /saves/village --world village --top-map --server-config /private/publisher.yaml
```

1. Copy the [publisher configuration](../examples/resources/publisher.yaml) outside the repository. Choose a dedicated local worlds directory outside every save, [import the matching client](viewer-and-assets.md#assets-and-local-worlds) and list the actual viewer origins. Supply the named credential variables through the environment.
2. Give the publisher write access to a public object bucket and a **separate private** S3-compatible control bucket. Configure the endpoint and region of each provider. Control storage must support conditional create and replace. Configure the public domain, prefix, CORS and byte ranges as described in [public HTTP](resources.md#backends-and-public-http).
3. Run the command. It discovers Java terrain in the classic dimension locations and in `dimensions/<namespace>/<path>/region`. It reads only Anvil terrain, ignores zero-byte placeholders, and rebuilds filtered regions without entities, block entities, containers, players, mod attachments or unrelated files. Block IDs, state properties, coordinates, light and biomes remain visible. Full-resolution biome grids are sampled at the centers of the 4×4×4 cells used by the renderer. This export cannot restore a playable save.
4. Deploy the [reader](../examples/resources/public-reader.yaml) once with **read-only** access to the same private bucket and prefix. The base URL and suffix must match the publisher. It needs no world archive or write credentials. A new view observes the updated head after each successful publish. Existing views can continue to use retained versions.

Keep the worlds directory and its sibling `<worlds-dir>.violet-publish` together. The latter holds private record fingerprints, the last manifest hint and a local lock. Every world in this mount must be a managed export. Reuse the same name for the same world. To add another world run the command with its own name and source. A missing previously published world aborts the operation.

Every run hashes local region files to detect edits even if their size and timestamp are unchanged. Only changed records need filtering. Deleted columns disappear from the new indexes. Metadata-only edits can leave the published terrain identical. The command reports export and publication time, changed and reused chunks, successful public uploads, verification downloads and separate storage counters. The public target and its storage counters describe the same writes.

### Biome coverage and camera fog

The terrain filter records whether the save has reached the biome generation stage in a single `VioletBiomesGenerated` byte. It omits the original `Status` string. The first publish with this filter rechecks older exported regions even if the save has not changed. Missing or unrecognized stages leave the byte absent. The viewer accepts existing biome IDs in those older exports.

For camera effects, the viewer fills missing samples and samples from known pre-biome stages using the nearest measured height at the same horizontal position. Equal distances favor the lower sample. Where the whole vertical line is missing, nearby measurements within the regular camera kernel share the weight. The dimension default applies when none are available. This lookup leaves saved terrain, block tint and water levels unchanged.

The camera's `biomeSamples` diagnostics count positions in the 6×6×6 sampling kernel before filling. `valid` counts generated samples, `unknown` counts supplied IDs without generation evidence, `missing` counts confirmed gaps and `unavailable` counts positions outside the loaded data. An earlier tool may already have saved a placeholder as an ordinary ID in a completed chunk. Without evidence of that loss, the viewer preserves the ID, including on empty terrain.

### Maintain Top Map tiles

Use `--top-map` on the first run or add it later to an existing publication. The first bake processes every terrain region in every dimension of the selected world. Regions with no visible surface have an empty result and need no tile. To publish terrain alone, omit the flag from the beginning. Once enabled, Top Map stays enabled on subsequent runs even if the flag is omitted.

For cliffs and building facades, `--wall-colors` enables Top Map and samples exposed walls in every dimension of that world. Upgrade the reader and viewer before enabling this option. It changes the [tile format](resources.md#top-map-tiles) to v7, adds a sampling pass and persists across publishes. Use `--no-wall-colors` to keep Top Map enabled and return to v6. Switching profiles rebakes the selected world's tiles.

The publisher checks the filtered terrain, local tiles and rendering inputs before reusing a result. A changed region can require a new bake even when the final tile bytes stay the same. An unchanged tile needs no new public object. Changes to shared inputs such as textures, block metadata or biome colors can require rebaking all enabled worlds. A single publication switches terrain, assets and tiles together. No separate `bake-topmap` or reader restart is needed.

See [measured publication costs](world-publication.md) for upload and verification traffic on a three-dimension save.

### Recover a failed publication

If publication fails, fix the reported cause and rerun the same command. A filtered export can be newer than the last committed head. After a crash, check that **all** publishers sharing the mount have stopped before removing an abandoned local `lock` directory. For an abandoned remote writer, use [offline recovery](resources.md#protocol-and-operations). Keep older packs until publication GC releases all retained references.

## Export terrain for a map

To share a terrain selection from a modded Java save, run the following command from the project root against a stable local copy. Use an existing parent directory outside the save and a new world name.

```sh
pnpm exec tsx --conditions=development scripts/operations/export-terrain.mjs --source /backups/my-world --out /exports/village --bounds=-6,3,-3,6
```

Bounds are inclusive chunk coordinates `x0,z0,x1,z1`. The default dimension is `minecraft:overworld`. Use `--dimension` to select another. The exporter reads terrain overrides before region files, skips absent columns and fails on an empty selection. It builds a temporary directory and moves the completed set into `chunks/<encoded dimension>` under the new world. It never updates the source or an existing destination.

The output contains version and position fields, section light, block states and biomes. It supports Java palettes with `Name`/`Properties` and newer string, empty-key and `id`/`properties` entries. It drops entities, block entities, inventories, other chunk metadata and all unrelated files, including player data, backups and mod directories. Static shapes such as closed chests and sign boards are reconstructed from block states. Sign text, banner patterns and inventory contents are omitted. Terrain, coordinates, custom IDs and scalar block properties remain visible. The exporter rejects resource names over 256 characters and states with over 64 scalar properties or keys and string values outside `[a-z0-9_.-]{1,128}`.

Review the exported world before sharing. Point any later sync or publisher at the export only. Running `world sync` directly on the source archive does not apply this filter.

## Storage and synchronization

S3 prefix deletion uses [bulk deletion](https://docs.aws.amazon.com/AmazonS3/latest/API/API_DeleteObjects.html), which [R2 also supports](https://developers.cloudflare.com/r2/api/s3/api/). Each request contains at most 1000 keys and at most four requests run simultaneously; an HTTP 200 with per-key failures still rejects. Deletion is not transactional: completed keys remain deleted if another key/batch fails. Directory prefixes exclude same-name and sibling objects, including after normalization of `/` or `.` to the root.

`ObjectReader`, `ObjectStorage`, and `AtomicObjectStorage` interfaces live in `@violet-map/core/storage`. Install the CLI optional peer `@violet-map/storage` alongside the CLI to synchronize worlds. The implementations have separate entries:

1. `@violet-map/storage/local` — a filesystem root.
2. `@violet-map/storage/s3` — AWS S3 or S3-compatible object storage.
3. `@violet-map/storage/server` — a remote Violet Map server through authenticated storage APIs.

Use `LocalStorage`, `S3Storage`, `ScopedStorage`, and `CachedStorage` directly, or `createObjectStorage` from `/factory` for a physical local/S3 backend. Construct `ServerWorldStorage` from `/server` for the authenticated world protocol. The deprecated world-named interface/class aliases and `createWorldStorage` have been removed. Server library consumers use `services.mounts.worlds` in place of the former `services.storage` projection.

The server selects `local` or `s3` with `WORLD_STORAGE`. The CLI syncs a **local world archive** to any of the three. It creates `.violet-map/identity.json` in the source archive and checks it against the target before writing. A different or missing marker on a non-empty target emits a warning and aborts unless `--force` is explicitly supplied.

```bash
# Local archive -> another filesystem worlds root
pnpm violet-map world sync \
  --from /backups/my-world --world survival --target local \
  --target-dir /srv/violet-map/worlds --delete

# Local archive -> S3-compatible storage, using an SDK profile or injected credentials
pnpm violet-map world sync \
  --from /backups/my-world --world survival --target s3 \
  --s3-endpoint https://s3.example.com --s3-bucket violet-worlds --s3-prefix production --aws-profile maps

# Local archive -> remote server, sharing the saved production login
pnpm violet-map world sync \
  --from /backups/my-world --world survival --target server \
  --profile production
```

`--dry-run` prints changes without writing. `--delete` mirrors deletions from source to target. `--force` is intentionally separate and should only be used after confirming the target is the same world. Sync hashes same-size files before skipping them, so it works across local filesystems, S3 etags, and server storage consistently.

The server exposes its shared storage adapter under protected `/api/admin/storage/*` endpoints. This is what makes remote CLI sync work, while regular Admin uploads and world edits use the same adapter directly.

Remote storage accepts an API prefix such as `https://api.example.com/violet/` and requires enabled admin/world-write capabilities for synchronization. A sync deployment uses a static Bearer service credential without a user database. The storage root entry exports decorators and synchronization only; local/HTTP operations do not load the AWS SDK.

See [external overlays and named storage mounts](overlays.md) for the object storage, content API, CLI, configuration and persistence contract.
