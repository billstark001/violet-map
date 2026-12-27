// Run against a fixed, read-only pair of worlds. See resource-revisits.md.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { parseArgs } from 'node:util';
import { chromium } from 'playwright';
import { chromiumExecutablePath } from '../helpers/browser.mjs';

const { values } = parseArgs({
  options: {
    'expect-indexes': { type: 'boolean', default: false },
    ...Object.fromEntries(
      [
        'url',
        'world',
        'other-world',
        'full',
        'other-full',
        'x',
        'y',
        'z',
        'look-at-x',
        'look-at-y',
        'look-at-z',
        'cache',
        'http-cache',
        'expect-warm',
        'compare',
        'restart-signal',
        'cdn',
        'out',
        'timeout',
      ].map((key) => [key, { type: 'string' }]),
    ),
  },
});
const { world, 'other-world': other, 'restart-signal': signal } = values;
const full = Number(values.full);
const otherFull = Number(values['other-full'] ?? full);
const timeout = Number(values.timeout ?? 120000);
const out = path.resolve(values.out ?? 'LOCAL_resource_revisits');
const cache = values.cache ?? 'on';
const httpCache = values['http-cache'] ?? 'on';
const expectWarm = values['expect-warm'];
const expectIndexes = values['expect-indexes'];
const baseline = values.compare && JSON.parse(await fs.readFile(values.compare, 'utf8'));

assert(values.url && world && other && other !== world, 'Supply --url, --world and a different --other-world');

if (expectWarm) assert(['requests', 'bytes'].includes(expectWarm), 'Use --expect-warm requests|bytes');

if (baseline) assert(baseline.passed, 'Cannot compare against a failed benchmark');

assert(
  [full, otherFull, timeout].every((n) => Number.isSafeInteger(n) && n > 0),
  'Supply --full (expected full-detail count), optional --other-full and a positive timeout in ms',
);

assert(
  ['on', 'off', 'raw', 'mesh'].includes(cache) && ['on', 'off'].includes(httpCache),
  'Use --cache on|off|raw|mesh and --http-cache on|off',
);

const url = new URL(values.url);
const cdn = values.cdn && new URL(values.cdn);
const query = {
  world,
  viewMode: 'perspective',
  diagnosticDetail: 'standard',
  idbCacheEnabled: String(cache === 'on' || cache === 'mesh'),
  resourceCacheEnabled: String(cache === 'on' || cache === 'raw'),
  x: values.x ?? '-22',
  y: values.y ?? '114',
  z: values.z ?? '159',
  lookAtX: values['look-at-x'] ?? '-66',
  lookAtY: values['look-at-y'] ?? '81',
  lookAtZ: values['look-at-z'] ?? '75',
};

for (const [key, value] of Object.entries(query)) url.searchParams.set(key, value);

function category({ pathname, origin }) {
  if (/\/api\/resources\/[^/]+\/[^/]+\/[a-f0-9]{64}$/.test(pathname)) return 'serverBodies';
  if (/\/objects\/[^/]+\/[a-f0-9]{64}(?:\.bin)?$/.test(pathname)) return 'publicBodies';
  if (pathname.includes('/api/')) return 'api';
  // A same-origin root also serves HTML, JS and Workers. Only accept the
  // standard object layout there, or an explicit narrower CDN directory.
  if (
    cdn &&
    origin === cdn.origin &&
    (origin !== url.origin || cdn.pathname !== '/') &&
    pathname.startsWith(cdn.pathname.replace(/\/?$/, '/'))
  )
    return 'publicBodies';
  return 'static';
}

// Keep only page URLs from a prior successful projection, keyed by the full
// coverage URL (including viewId). Chrome can omit a 304 response body in CDP.
const coveragePages = new Map();

async function observeCoverage(session, requestId, row) {
  let payload;
  try {
    const response = await session.send('Network.getResponseBody', { requestId });
    if (response.body)
      payload = JSON.parse(
        response.base64Encoded ? Buffer.from(response.body, 'base64').toString('utf8') : response.body,
      );
  } catch (error) {
    if (!coveragePages.has(row.href)) throw error;
  }
  if (payload) {
    const refs = payload.indexes ?? [];
    assert(Array.isArray(refs), 'Invalid indexes in chunk coverage');
    const pages = refs.map(({ resource }) => {
      assert.equal(resource?.kind, 'region-index');
      return new URL(resource.url).href;
    });
    coveragePages.set(row.href, pages);
  } else {
    assert(
      coveragePages.has(row.href) &&
        (row.cached ||
          row.wireStatus === 304 ||
          row.status === 304 ||
          (row.encodedBytes === row.headerBytes && !row.dataBytes)),
      'Unavailable coverage body with no matching cached projection',
    );
    row.reusedCoverage = true;
  }
  row.indexCount = coveragePages.get(row.href).length;
}

async function observeResolve(session, requestId, request, row) {
  const body = request.postData ?? (await session.send('Network.getRequestPostData', { requestId })).postData;
  const { selectors } = JSON.parse(body);
  assert(Array.isArray(selectors), 'Missing resolve selectors');
  row.chunkSelectors = selectors.filter((selector) => selector.kind === 'chunk').length;
}

// Chromium exposes a cached 200 to fetch() even when the wire response was
// a 304. Observe raw status and encoded data without intercepting requests.
async function observe(page) {
  const session = await page.context().newCDPSession(page);
  const requests = new Map();
  const earlyStatuses = new Map();
  const errors = [];
  const pending = new Set();
  function track(work) {
    const task = work.catch((error) => errors.push(error.message)).finally(() => pending.delete(task));
    pending.add(task);
  }
  page.on('pageerror', (error) => errors.push(error.message));
  session.on('Network.requestWillBeSent', ({ requestId, request, redirectResponse }) => {
    if (!/^https?:/.test(request.url)) return;
    const target = new URL(request.url);
    if (redirectResponse) errors.push('Unexpected redirect to ' + target.pathname);
    const row = {
      method: request.method,
      path: target.pathname,
      category: category(target),
      wireStatus: earlyStatuses.get(requestId),
      dataBytes: 0,
      decodedBytes: 0,
    };
    // Keep query strings out of the saved event report.
    Object.defineProperty(row, 'href', { value: target.href });
    requests.set(requestId, row);
    if (row.method === 'POST' && row.path.endsWith('/api/resources/resolve'))
      track(observeResolve(session, requestId, request, row));
    earlyStatuses.delete(requestId);
  });
  session.on('Network.requestServedFromCache', ({ requestId }) => {
    const row = requests.get(requestId);
    if (row) row.cached = true;
  });
  session.on('Network.responseReceivedExtraInfo', ({ requestId, statusCode }) => {
    const row = requests.get(requestId);
    if (row) row.wireStatus = statusCode;
    else earlyStatuses.set(requestId, statusCode);
  });
  session.on('Network.responseReceived', ({ requestId, response }) => {
    const row = requests.get(requestId);
    if (!row) return;
    row.status = response.status;
    row.encoding = Object.entries(response.headers).find(([name]) => name.toLowerCase() === 'content-encoding')?.[1];
    row.headerBytes = response.encodedDataLength;
    if (response.fromDiskCache) row.cached = true;
    if (response.fromServiceWorker) errors.push('Unexpected service worker for ' + row.path);
    const edge = Object.entries(response.headers).find(([name]) => name.toLowerCase() === 'cf-cache-status');
    if (edge && !row.cached) row.edge = edge[1];
  });
  session.on('Network.dataReceived', ({ requestId, dataLength, encodedDataLength }) => {
    const row = requests.get(requestId);
    if (row) {
      row.dataBytes += encodedDataLength;
      row.decodedBytes += dataLength;
    }
  });
  session.on('Network.loadingFinished', ({ requestId, encodedDataLength }) => {
    const row = requests.get(requestId);
    if (!row) return;
    row.encodedBytes = encodedDataLength;
    if (row.method === 'GET' && row.path.endsWith('/chunk-coverage')) track(observeCoverage(session, requestId, row));
  });
  session.on('Network.loadingFailed', ({ requestId, errorText }) => {
    const row = requests.get(requestId);
    if (row) row.failed = errorText;
  });
  await session.send('Network.enable', {
    maxPostDataSize: 8 * 1024 ** 2,
    maxResourceBufferSize: 20 * 1024 ** 2,
    maxTotalBufferSize: 64 * 1024 ** 2,
  });
  if (httpCache === 'off') await session.send('Network.setCacheDisabled', { cacheDisabled: true });
  return { requests, errors, pending };
}

// On HTTP/2 a CDP response can already include body data. Subtracting its
// encodedDataLength drops coalesced frames, and later deltas include framing.
// Use decoded payload lengths for identity responses. For compressed payloads
// match Chrome's pre-decompression counters after it flushes the temporary log.
async function encodedSizes(file, phases) {
  const {
    constants: { logEventTypes: types },
    events,
  } = JSON.parse(await fs.readFile(file, 'utf8'));
  const jobs = new Map();
  for (const { source, type, params } of events) {
    if (type === types.URL_REQUEST_START_JOB && params?.url) {
      jobs.set(source.id, { url: params.url, method: params.method, encoded: 0, decoded: 0 });
    } else {
      const job = jobs.get(source.id);
      if (!job) continue;
      if (type === types.HTTP_TRANSACTION_READ_RESPONSE_HEADERS && params?.headers)
        job.status = Number(params.headers[0].split(' ')[1]);
      if (type === types.URL_REQUEST_JOB_BYTES_READ) job.encoded += params.byte_count;
      if (type === types.URL_REQUEST_JOB_FILTERED_BYTES_READ) job.decoded += params.byte_count;
    }
  }
  const candidates = [...jobs.values()].filter((j) => j.status === 200 && j.encoded > 0);
  for (const { records } of phases)
    for (const row of records) {
      if (!row.encoding || row.encoding === 'identity' || !row.bodyBytes || row.category === 'static') continue;
      const index = candidates.findIndex(
        (j) => j.method === row.method && j.url === row.href && j.decoded === row.decodedBytes,
      );
      assert(index !== -1, 'Missing compressed byte counter for ' + row.path);
      row.payloadBytes = candidates.splice(index, 1)[0].encoded;
    }
}

const transferred = new Set();

function summarize(records, seen = new Set()) {
  const byKind = {};
  // A Worker receives its own script in a separate CDP target. Only measure
  // API and artifact traffic, both owned by the viewer's main document.
  for (const category of ['api', 'serverBodies', 'publicBodies']) {
    const rows = records.filter((row) => row.category === category);
    const stats = {
      requests: rows.length,
      transfers: 0,
      notModified: 0,
      revalidated: 0,
      browserCache: 0,
      bodyBytes: 0,
    };
    if (category !== 'api') stats.duplicateBytes = 0;
    if (category === 'publicBodies') stats.edgeResponses = {};
    for (const row of rows) {
      assert(!row.failed && row.encodedBytes !== undefined, 'Incomplete request ' + JSON.stringify(row));
      const status = row.wireStatus ?? row.status;
      assert(status === 304 || (status >= 200 && status < 300), 'HTTP failure ' + JSON.stringify(row));
      if (status === 304) stats.notModified++;
      else if (row.cached) stats.browserCache++;
      // Chrome can omit ExtraInfo on no-cache fetches. A nonempty decoded
      // body with only headers on the wire is counted separately from a
      // directly observed 304.
      else if (
        !row.wireStatus &&
        row.decodedBytes > 0 &&
        row.headerBytes > 0 &&
        row.encodedBytes === row.headerBytes &&
        row.dataBytes === 0
      )
        stats.revalidated++;
      else if (row.method !== 'HEAD' && ![204, 205].includes(status)) {
        if (category === 'publicBodies' && row.edge)
          stats.edgeResponses[row.edge] = (stats.edgeResponses[row.edge] ?? 0) + 1;
        row.bodyBytes = row.payloadBytes ?? row.decodedBytes;
        if (row.bodyBytes > 0) stats.transfers++;
        stats.bodyBytes += row.bodyBytes;
        if (category !== 'api' && row.bodyBytes > 0) {
          // A server restart can replace the view ID while serving the same
          // artifact. The last path component is the digest or public CAS key.
          const identity = category + ':' + (row.path.match(/\/([a-f0-9]{64})(?:\.bin)?$/)?.[1] ?? row.path);
          if (seen.has(identity)) stats.duplicateBytes += row.bodyBytes;
          seen.add(identity);
        }
      }
    }
    byKind[category] = stats;
  }
  const coverage = records.filter((row) => row.indexCount !== undefined);
  const pages = new Set(coverage.flatMap((row) => coveragePages.get(row.href)));
  const gets = records.filter((row) => row.method === 'GET' && pages.has(row.href));
  for (const row of gets) row.index = true;
  byKind.api.chunkResolvePosts = records.filter((row) => row.chunkSelectors > 0).length;
  byKind.api.chunkSelectors = records.reduce((sum, row) => sum + (row.chunkSelectors ?? 0), 0);
  byKind.indexes = {
    coverageRequests: coverage.length,
    references: pages.size,
    gets: gets.length,
    transfers: gets.filter((row) => row.bodyBytes > 0).length,
    bodyBytes: gets.reduce((sum, row) => sum + (row.bodyBytes ?? 0), 0),
  };
  return byKind;
}

async function snapshot(page, phase, target, count) {
  const started = Date.now();
  await page.waitForFunction(
    ({ target, count }) => {
      const text = document.body.innerText;
      const alert = document.querySelector('[role=alert]')?.textContent;
      if (alert) throw Error(alert);
      return (
        document.querySelector('#world-select')?.value === target &&
        document.querySelector('#viewport canvas') &&
        Number(text.match(/Full \d+\/(\d+)/)?.[1]) === count &&
        text.includes('Queue H0 F0 M0') &&
        text.includes('active 0') &&
        text.includes('Cache wait 0, retry 0, errors 0')
      );
    },
    { target, count },
    { timeout },
  );
  // Require a settled diagnostic export for this world. The UI during a
  // world change can briefly show the previous world's counters.
  const settings = page.getByRole('tab', { name: 'Settings', exact: true });
  const view = page.getByRole('tab', { name: 'View', exact: true });
  const file = path.join(out, phase + '.json');
  while (Date.now() - started < timeout) {
    await delay(750);
    await settings.click();
    const downloading = page.waitForEvent('download');
    await page.getByRole('button', { name: 'Download snapshot', exact: true }).click();
    await (await downloading).saveAs(file);
    await view.click();
    const { chunkRuntime: runtime, camera } = JSON.parse(await fs.readFile(file, 'utf8'));
    if (!runtime || !(runtime.world === target || runtime.world.endsWith(':' + target))) continue;
    const { chunks, stats, workers } = runtime;
    if (
      stats.fullReady !== count ||
      [
        stats.errorChunks,
        stats.retryingChunks,
        stats.hashQueued,
        stats.fetchQueued,
        stats.meshQueued,
        workers.checking,
        workers.fetching,
        workers.activeMeshTasks,
        workers.cacheLookups,
        workers.waitingMeshes,
      ].some((v) => v !== 0)
    )
      continue;
    if (chunks.some((c) => c.state === 'error' || c.pendingFull || c.pendingLod || c.workerPins || c.dirty)) continue;
    const geometry = chunks
      .filter((c) => c.displayed === 'full')
      .map((c) => [c.cx, c.cz, c.contentDigest, c.meshBytes]);
    assert.equal(geometry.length, count);
    assert(
      geometry.some((row) => row[3] > 0),
      'Empty geometry',
    );
    assert(
      camera.pos.every((n, i) => Math.abs(n - Number([query.x, query.y, query.z][i])) < 0.01),
      'Camera moved',
    );
    return {
      world: target,
      full: stats.fullReady,
      visible: stats.fullRendered,
      meshHits: stats.fullCacheHits,
      meshMisses: stats.fullCacheMisses,
      geometry: createHash('sha256').update(JSON.stringify(geometry)).digest('hex'),
      renderKey: runtime.renderKey,
    };
  }
  throw Error('Unsettled ' + phase + ', inspect ' + file);
}

const report = {
  url: url.origin + url.pathname,
  query,
  other,
  full,
  otherFull,
  cache,
  httpCache,
  expectWarm,
  expectIndexes,
  phases: [],
  passed: false,
};
const profile = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-revisits-'));

async function open(netlog) {
  return chromium.launchPersistentContext(profile, {
    headless: true,
    executablePath: chromiumExecutablePath(),
    locale: 'en-US',
    viewport: { width: 960, height: 720 },
    deviceScaleFactor: 1,
    args: [
      '--log-net-log=' + netlog,
      ...(process.platform === 'win32' ? ['--use-angle=d3d11', '--force-low-power-gpu'] : []),
    ],
  });
}

async function run(context, reopen, phases) {
  const page = context.pages()[0] ?? (await context.newPage());
  const { requests, errors, pending } = await observe(page);
  const phase = async (name, navigate, target = world, count = full) => {
    requests.clear();
    errors.length = 0;
    const result = { name };
    report.phases.push(result);
    try {
      await navigate();
      result.viewer = await snapshot(page, name, target, count);
      // An automatic view refresh can start while the diagnostics download
      // is being saved. Include its response in this phase before summarizing.
      const deadline = Date.now() + Math.min(timeout, 30000);
      while (
        [...requests.values()].some((row) => row.category !== 'static' && !row.failed && row.encodedBytes === undefined)
      ) {
        if (Date.now() >= deadline) break;
        await delay(50);
      }
      await Promise.all(pending);
      const records = [...requests.values()];
      phases.push({ result, records });
      result.network = summarize(records);
      assert.deepEqual(errors, []);
      const { api, serverBodies, publicBodies, indexes } = result.network;
      if (expectIndexes) {
        assert.equal(api.chunkResolvePosts, 0, 'Unexpected chunk resolve POST in ' + name);
        assert.equal(serverBodies.requests, 0, 'Unexpected server artifact request in ' + name);
        assert(indexes.references > 0, 'Missing public chunk indexes in ' + name);
        if (name === 'cold') assert(indexes.transfers > 0, 'Missing cold public index transfer');
      }
      if (name === 'cold') {
        assert(api.transfers > 0, 'No API requests captured');
        assert(serverBodies.transfers + publicBodies.transfers > 0, 'No cold artifact requests captured');
      }
      if (baseline) {
        const reference = baseline.phases.find((p) => p.name === name)?.viewer;
        assert.equal(result.viewer.world, reference?.world, 'Baseline world mismatch in ' + name);
        assert.equal(result.viewer.geometry, reference.geometry, 'Baseline terrain mismatch in ' + name);
      }
      if (target === world) {
        assert(result.viewer.visible > 0, 'No visible terrain');
        const initial = report.phases[0].viewer;
        assert.equal(result.viewer.geometry, initial.geometry, 'Full terrain changed');
        assert.equal(result.viewer.renderKey, initial.renderKey, 'Render identity changed');
        if (name !== 'cold' && expectWarm) {
          const metric = expectWarm === 'requests' ? 'requests' : 'bodyBytes';
          assert.equal(serverBodies[metric] + publicBodies[metric], 0, 'Unexpected artifact ' + metric + ' in ' + name);
        }
      }
      console.log('Captured', name);
    } catch (error) {
      result.error = String(error);
      await page.screenshot({ path: path.join(out, name + '-failure.png') }).catch(() => {});
      throw error;
    } finally {
      await fs.writeFile(path.join(out, name + '-http.json'), JSON.stringify([...requests.values()], null, 2));
    }
  };
  await phase(reopen ? 'reopen' : 'cold', () => page.goto(url.href));
  if (!reopen) {
    await phase('reload', () => page.reload());
    return;
  }
  await phase('switch', () => page.locator('#world-select').selectOption(other), other, otherFull);
  await phase('return', () => page.locator('#world-select').selectOption(world));
  if (signal) {
    await fs.writeFile(signal + '.waiting', 'Restart the backend at the same URL, then create ' + signal, {
      flag: 'wx',
    });
    console.log('Waiting for', signal);
    const start = Date.now();
    while (!(await fs.stat(signal).catch(() => null))) {
      assert(Date.now() - start < timeout, 'Restart signal timed out');
      await delay(200);
    }
    await phase('restart', () => page.reload());
  }
}

try {
  await fs.mkdir(out, { recursive: true });
  if (signal) assert(!(await fs.stat(signal).catch(() => null)), 'Use a fresh restart signal path');
  for (const reopen of [false, true]) {
    const netlog = path.join(profile, reopen ? 'reopen-net.json' : 'initial-net.json');
    const phases = [];
    const context = await open(netlog);
    try {
      report.browser = context.browser().version();
      await run(context, reopen, phases);
    } finally {
      await context.close();
    }
    await encodedSizes(netlog, phases);
    for (const { result, records } of phases) {
      result.network = summarize(records, transferred);
      await fs.writeFile(path.join(out, result.name + '-http.json'), JSON.stringify(records, null, 2));
      console.log(result.name, JSON.stringify(result));
    }
  }
  report.passed = true;
} finally {
  await fs.rm(profile, { recursive: true, force: true });
  await fs.writeFile(path.join(out, 'report.json'), JSON.stringify(report, null, 2));
}
