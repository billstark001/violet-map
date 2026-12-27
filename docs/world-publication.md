# Java world publication measurements

[Publishing a Java save](world-storage.md#publish-all-generated-terrain) · [Delivery and private storage](resources.md)

These are individual runs of the 0.5.0 publisher on a Windows machine with a real Java save. A local publisher wrote public objects to Cloudflare R2, verified them through a custom CDN domain and committed the publication in a separate private Railway bucket. A read-only Railway service followed the current head.

## Scope

The input contained 1,231 terrain files totaling 1,454,452,736 bytes, including empty placeholders. The export retained 178,187 chunks in 288 regions. Empty surface results are reusable and produce no Top Map object.

| Dimension | Terrain chunks | Regions | Top Map tiles |
| --------- | -------------: | ------: | ------------: |
| Overworld |        157,948 |     245 |           201 |
| Nether    |         14,816 |      28 |            24 |
| End       |          5,423 |      15 |             9 |
| Total     |        178,187 |     288 |           234 |

The initial upload used the existing 26.1.2 assets without Top Map. A separate publication enabled `--top-map` and updated the rendering inputs to the installed Java 26.4.1 client. The save had mixed chunk versions up to DataVersion 5141. The matching resource set covered all 957 block IDs and 61 biome IDs encountered in the filtered terrain. This checks resource coverage. It cannot establish the visual accuracy of every model or block state.

## Measurements

Each row reports CLI elapsed time, successful R2 writes and HTTP body bytes. The private columns include manifests, per-region indexes and publication control data. Public verification reads are separate from public uploads. Counts exclude headers, TLS, CLI startup, credential lookup, one-time asset import and viewer traffic. The CLI's `public` and `public-copy` upload counters cover the same writes.

| Operation | Seconds | R2 PUTs | R2 upload (B) | CDN verification (B) | Private upload (B) | Private reads (B) |
| --- | --: | --: | --: | --: | --: | --: |
| Initial terrain and assets | 716.361 | 4,120 | 954,235,070 | 954,235,070 | 130,660,258 | 16,936 |
| Unchanged terrain | 6.892 | 0 | 0 | 0 | 0 | 831 |
| Edit one underground block | 17.622 | 2 | 171,733 | 171,733 | 3,283,650 | 736,644 |
| Restore underground block | 14.590 | 2 | 171,732 | 171,732 | 3,283,650 | 736,642 |
| Enable Top Map and update to 26.4.1 | 179.018 | 633 | 380,227,714 | 380,227,714 | 3,097,419 | 1,973 |
| Unchanged with Top Map | 19.086 | 0 | 0 | 0 | 0 | 831 |
| Edit one surface block | 29.655 | 3 | 1,777,696 | 1,777,696 | 3,832,030 | 736,642 |
| Restore surface block | 30.131 | 0 | 0 | 1,777,694 | 1,549,383 | 3,019,231 |
| Recheck original save | 22.981 | 0 | 0 | 0 | 0 | 831 |

The two first-time costs were measured in separate runs. A fresh publication with Top Map enabled from the start is covered by an integration test. Its wall time on this save was not measured.

- The first export took 85.389 seconds. The publisher produced 295 terrain packs. The underground edit wrote one new pack and one region index.
- Enabling Top Map reused all terrain chunks. Baking took 58.601 seconds and produced 375,795,791 bytes of tiles. The remaining public uploads covered changed assets and game data.
- The surface edit changed one chunk in a disposable copy. The publisher reused 178,186 chunks and 287 regional bake results. The three new public objects were a chunk pack, a region index and a 1,605,962-byte tile. Restoring the original surface reused objects already present in the bucket and reverified them.
- An unchanged rerun checks local region files, rendering inputs and tile integrity. It made no public storage or CDN requests. Three private GETs and one HEAD checked the publication state, with no writes. A cold machine without the local manifest hint can read more private data.

## Verification

Both edits were made in a copy and reverted. The final run read the original save, found no changed chunks and left the published revision unchanged. The reader observed publication changes without a restart. After redeploying the viewer and reader, both the custom domain and the Railway domain served all three dimensions. Checks compared every tile manifest entry with the pre-edit version and verified a sampled tile, a region index and a gzipped chunk range per dimension against their SHA-256 digests. The custom domain's browser test loaded 14 surface tiles and received successful responses for all 291 CDN requests in the top view and all 125 in perspective. Request counts depend on viewport, timing and cache state.

### Repeat visit

In a separate Chromium run, the browser HTTP cache was disabled and the viewer's IndexedDB caches were enabled. The same 920 × 620 orthographic viewport was observed for 20 seconds on a fresh profile and again after reloading the page. Both runs completed 197 full-detail and 187 low-detail chunks with empty work queues and no reported errors.

| Visit      | CDN responses | Chunk ranges | Top Map tiles | Tile bytes | Total CDN bytes |
| ---------- | ------------: | -----------: | ------------: | ---------: | --------------: |
| First load |           414 |          384 |            16 | 25,695,435 |      31,667,582 |
| Reload     |             0 |            0 |             0 |          0 |               0 |

Bytes are the sum of CDN response `Content-Length` values. HTML, scripts and API requests to the application domain are outside these numbers. Moving beyond cached coverage, changing resource digests or evicting cached data can cause downloads on a later visit.
