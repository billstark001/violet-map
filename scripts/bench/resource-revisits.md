# Browser resource revisits

Use an isolated server with a fixed pair of read-only worlds. The two worlds must be reachable from the same camera coordinates. Choose a view with visible full-detail terrain in the first world. Pass the expected number of ready full-detail columns for each world using `--full` and, if different, `--other-full`. The test keeps the viewer's default view distance, LOD distance and scheduling profile.

```sh
node scripts/bench/resource-revisits.mjs --url http://127.0.0.1:3300/ --world west --other-world east --full 36 --x 96 --y 118 --z 50 --look-at-x 48 --look-at-y 73 --look-at-z 46 --out LOCAL_revisits/run1 --restart-signal LOCAL_revisits/run1/restarted
```

The example assumes two filtered 6×6 terrain selections spanning chunk X 0–5 and 6–11, both at chunk Z 0–5. The benchmark does not create worlds, write server state, publish resources or restart services. Use a new output directory per run. The local diagnostic exports contain coordinates and resource identifiers.

## Sequence and checks

1. Open world A with a new temporary Chrome profile (`cold`), then reload that page (`reload`).
2. Close Chrome and relaunch it with the same profile (`reopen`).
3. Use the viewer's world selector to visit B (`switch`) and return to A (`return`).
4. If `--restart-signal FILE` is set, wait for `FILE.waiting` to appear. Restart the backend on the same URL with unchanged data. Create `FILE` once it is ready. The browser reloads A (`restart`). The signal confirms the operator's restart, so keep independent service logs. Polls during the wait are outside the measurement.

Each stage checks the selected world, camera position, expected full-detail count and settled queues in an exported diagnostic snapshot. It also checks that the full-detail coordinates, content digests and mesh byte counts match the initial view of A. These checks cannot detect a pixel change that preserves those values. `--compare PATH/TO/report.json` checks the same terrain signatures against an earlier successful run for each stage. `--timeout` sets the wait budget in milliseconds, default 120000.

## Controls

| Option | Effect |
| --- | --- |
| `--cache on` | Enable persisted resources and meshes. This is the default. |
| `--cache raw` | Enable only persisted resource bodies. |
| `--cache mesh` | Enable only persisted meshes. |
| `--cache off` | Disable both persisted caches. In-page download reuse remains active. |
| `--http-cache off` | Disable Chromium's HTTP cache independently. It is enabled by default. |
| `--cdn URL` | Match a CDN origin and directory. A root on the viewer's own origin matches only standard public object paths. |
| `--expect-indexes` | Require public region index references at every stage, at least one index transfer on cold load, zero server artifact requests and zero chunk resolve POSTs. |
| `--expect-warm bytes` | Fail if a revisit to A transfers any artifact response body bytes. |
| `--expect-warm requests` | Fail if a revisit to A issues any artifact request, including a cache hit or conditional GET. |

Older builds without the resource-body cache ignore `resourceCacheEnabled`. For those builds, `on` is equivalent to `mesh` and `raw` to `off`. Keep ordinary browser caching enabled for the main comparison. Disabling it can isolate application-level reuse.

## Reading the output

`report.json` separates API metadata (`api`), server artifact URLs (`serverBodies`) and public object URLs (`publicBodies`). Each stage also saves a diagnostic snapshot and a `*-http.json` event summary. The counts cover API and artifact requests from the page. They exclude scripts, styles, Worker subrequests, request payloads, response headers and TLS overhead.

- `requests` counts observed requests, including browser cache hits. A hit in application storage can avoid issuing a request entirely.
- `api.chunkResolvePosts` counts POSTs to `/api/resources/resolve` containing at least one chunk selector. `api.chunkSelectors` counts the individual chunk selectors. Requests for other kinds of resources remain part of API totals.
- `indexes.coverageRequests` and `indexes.references` count coverage requests and distinct region index URLs in the returned projections. `indexes.gets`, `indexes.transfers` and `indexes.bodyBytes` are a subset of `publicBodies`. The benchmark reads coverage through CDP and can reuse the last projection for the same full URL on a 304. It makes no extra index requests. A warm stage can use persisted indexes with zero GETs.
- `notModified` counts observed HTTP 304 responses, including cases where the browser exposes a cached 200 to the page. `revalidated` counts header-only exchanges with a nonempty decoded body when Chromium omits the raw status. `browserCache` counts responses marked as locally cached.
- `transfers` and `bodyBytes` count response payloads before decompression. Identity responses use the received body length. For compressed responses the script matches Chromium NetLog byte counters by method, URL and decoded size. This avoids counting HTTP/2 frame overhead or dropping payloads received with the headers. NetLog is temporary and is removed with the isolated profile. Use the final `report.json` from a passing run. Counters are finalized when each browser closes.
- `duplicateBytes` counts bytes delivered again for a previously transferred artifact key in this run, even when the server view ID changes. Public objects use the representation key. Custom CDN paths without a digest use the path.
- A CDN hit that delivers a body still counts as a browser transfer. `publicBodies.edgeResponses` groups network responses by the available `CF-Cache-Status`. Locally cached responses and revalidations are excluded from those counts. Measuring origin reads, provider billing or backend I/O requires separate instrumentation.

See the [two-world revisit measurements](resource-revisits-sample.md) for a six-stage comparison of local and public delivery.
