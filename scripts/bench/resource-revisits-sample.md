# Two-world resource revisits, 27 December 2026

On Railway build `db85a51`, Chrome 159 issued **zero artifact requests** when reloading A, reopening Chrome, returning from B or reloading after a backend restart with default caching. Disabling persistent resource, mesh and HTTP caches produced **14,033,016 bytes of repeat downloads** across those four visits. API metadata still travelled separately.

## Public delivery

The two runs used the same publication and camera. Each cell shows **requests / response body bytes**. Artifact counts include the region indexes. The API column covers metadata with default settings.

| Stage                | Default artifacts | Caches disabled | Default API |
| -------------------- | ----------------: | --------------: | ----------: |
| Open A               |    47 / 4,677,560 |  47 / 4,677,611 |   8 / 2,957 |
| Reload A             |             0 / 0 |  47 / 4,677,590 |   8 / 1,852 |
| Reopen Chrome on A   |             0 / 0 |  47 / 4,677,584 |   8 / 1,852 |
| First visit to B     |    37 / 2,738,539 |  37 / 2,738,539 |     3 / 776 |
| Return to A          |             0 / 0 |           0 / 0 |       3 / 0 |
| Reload after restart |             0 / 0 |  47 / 4,677,842 |   8 / 1,853 |

In-page memory reuse remained active in both runs, including the return from B. Both runs issued zero chunk resolve POSTs. The first visit to each world fetched one region index, 5,235 bytes for A and 5,240 for B. The earlier public default run made 15 API requests totalling 4,878 bytes on both cold load and reload. Startup batching reduced resolve POSTs for other resources from nine to two. The release made eight API requests on each load, with five HTTP 304 responses on reload.

Two earlier controls isolated reuse. On `91840eb`, persisted resource bodies prevented artifact requests on all four revisits with mesh and HTTP caching disabled. On `2531376`, with only HTTP and mesh caching enabled, Chrome served 15 artifact requests from its HTTP cache on each reload, reopen and post-restart reload, transferring zero body bytes.

Cold means a fresh browser profile. Every artifact transfer in both release runs reported a CDN hit. The browser still downloaded the body from the edge. Anonymous HEAD and GET probes succeeded. The GET reported a hit and a range request returned HTTP 206. Railway logged server startup at 04:42:21 and again at 04:43:52 UTC during the restart check.

## Local server delivery

The original `13b53bb` build and the updated build each transferred 46 artifacts totalling 6,666,817 bytes on first load. Reload and reopen each needed 14 conditional requests on the original build, all HTTP 304. Two original post-restart runs transferred 4,146,272 and 5,396,096 bytes. Mesh reuse varied, so four and twenty chunk bodies respectively accompanied the same ten shared resources.

With persistent resource bodies, the updated build issued zero artifact requests on every revisit, including a run with both mesh and HTTP caching disabled. With default caching, coverage revalidation reduced reload API payloads from 32,326 to 31,725 bytes.

## Scope and reproduction

The [terrain export](../../docs/world-storage.md#export-terrain-for-a-map) retained original coordinates and terrain in two public 6×6 selections. It excluded players, entities, block entities, unrelated mod metadata and the original save archive. The publication recorded 3,611 object PUTs totalling 11,537,582 bytes, including 72 terrain objects and two indexes. Its ID was `099243ab6b329cba2e22eb40b7011ebda4f7df97534768d80b8535a4d25d946a`.

Follow the [six-stage procedure](resource-revisits.md) with the camera at (96, 118, 50) facing (48, 73, 46), viewport 960×720. Use `--expect-indexes` for both public runs. Add `--expect-warm requests` for defaults and use `--cache off --http-cache off` for the control. Restart the same backend at the signal without changing the publication.

An intermediate run under concurrent load exposed provisional mesh edges that survived a late neighbor lookup. The release includes repair `1740eec`. Every reported stage settled with 36 full-detail columns and matching per-world content and mesh-size signatures. These small fixed selections measure browser payloads. They cannot establish pixel equivalence, large-world eviction rates or provider billing.
