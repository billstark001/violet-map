import assert from 'node:assert/strict';
import { test } from 'node:test';
import { artifactRef } from '../src/contentAddressed.js';
import { verifyPublicArtifact } from '../src/publicArtifact.js';

test('public artifact verification checks anonymous HTTP, exact cache directives, CORS and bytes through one API', async (t) => {
  const ref = artifactRef(new Uint8Array([1, 2]), 'image/png', 'png');
  let status = 200,
    bytes = new Uint8Array([1, 2]),
    cancelled = false;
  const headers: Record<string, string> = {
    'content-type': 'image/png',
    'cache-control': 'public, max-age=31536000, immutable',
    'access-control-allow-origin': 'https://viewer.test',
  };
  const requests = t.mock.method(globalThis, 'fetch', async (_url, options) => {
    assert.equal(options?.credentials, 'omit');
    assert.equal(options?.redirect, 'error');
    assert.equal(new Headers(options?.headers).get('authorization'), null);
    const body = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(bytes);
        controller.close();
      },
      cancel() {
        cancelled = true;
      },
    });
    return new Response(body, { status, headers });
  });
  const check = () => verifyPublicArtifact(ref, 'https://objects.test/object', { origin: 'https://viewer.test' });
  await check();
  for (const policy of [
    'public, max-age=10, immutable',
    'public, max-age=31536000, not-immutable',
    'public, immutable',
    'max-age=31536000, immutable',
    'public, max-age=31536000, immutable, max-age=300',
    'public, max-age=31536000, immutable, s-maxage=0',
    'public, max-age=31536000, immutable, no-store',
    'public, max-age=31536000, immutable, no-cache="ETag"',
    'public, max-age=31536000, immutable, private',
    'public, max-age=31536000, immutable=0',
  ]) {
    const before = requests.mock.callCount();
    headers['cache-control'] = policy;
    cancelled = false;
    await assert.rejects(check(), { code: 'RESOURCE_INTEGRITY_FAILED', retryable: false }, policy);
    assert.equal(cancelled, true);
    assert.equal(requests.mock.callCount(), before + 1);
  }
  headers['cache-control'] = 'no-transform, IMMUTABLE, Public, max-age=31536000';
  await check();
  const before = requests.mock.callCount();
  headers['access-control-allow-origin'] = 'https://wrong.test';
  await assert.rejects(check(), /HTTP\/CORS/);
  headers['access-control-allow-origin'] = '*';
  for (status of [206, 403, 404, 408]) await assert.rejects(check(), /HTTP\/CORS/);
  status = 200;
  headers['content-type'] = 'text/plain';
  await assert.rejects(check(), /HTTP\/CORS/);
  headers['content-type'] = 'image/png';
  bytes = new Uint8Array([2, 1]);
  await assert.rejects(check(), /do not match/);
  bytes = new Uint8Array([1, 2, 3]);
  await assert.rejects(check(), /exceeds/);
  assert.equal(requests.mock.callCount(), before + 8, 'contract and digest failures never retry');
});

test('anonymous verification retries only transient failures at the same URL and within one deadline', async (t) => {
  const bytes = new Uint8Array([1, 2]);
  const ref = artifactRef(bytes, 'image/png', 'png');
  const url = 'https://objects.test/content.bin';
  let attempts = 0;
  let lifetime: AbortSignal | undefined;
  let canceled = false;
  const requests = t.mock.method(globalThis, 'fetch', async (input, init) => {
    assert.equal(input, url);
    assert.equal(init.credentials, 'omit');
    assert.equal(init.redirect, 'error');
    assert.equal(init.headers.origin, 'https://viewer.test');
    lifetime ??= init.signal;
    assert.equal(init.signal, lifetime);
    if (attempts === 1)
      throw new TypeError('fetch failed', { cause: Object.assign(new Error('reset'), { code: 'ECONNRESET' }) });
    if (attempts === 2)
      return new Response(
        new ReadableStream({
          cancel() {
            canceled = true;
          },
        }),
        { status: 429, headers: { 'retry-after': '0' } },
      );
    return new Response(bytes, {
      headers: {
        'access-control-allow-origin': '*',
        'content-type': ref.mediaType,
        'cache-control': 'public, max-age=31536000, immutable',
      },
    });
  });
  await verifyPublicArtifact(ref, url, {
    origin: 'https://viewer.test',
    onAttempt() {
      attempts++;
    },
  });
  assert.equal(canceled, true);
  assert.equal(requests.mock.callCount(), 3);
  assert.equal(attempts, 3);
});

test('public verification limits retries and honors rate limits, hard failures and cancellation', async (t) => {
  const ref = artifactRef(new Uint8Array([1]), 'image/png', 'png');
  const check = (signal?: AbortSignal) => verifyPublicArtifact(ref, 'https://objects.test/object', { signal });
  const unavailable = { code: 'RESOURCE_BACKEND_UNAVAILABLE', retryable: true };
  const requests = t.mock.method(globalThis, 'fetch', async () => new Response(null, { status: 503 }));
  await assert.rejects(check(), unavailable);
  assert.equal(requests.mock.callCount(), 3);
  requests.mock.mockImplementation(async () => new Response(null, { status: 429, headers: { 'retry-after': '60' } }));
  await assert.rejects(check(), unavailable);
  assert.equal(requests.mock.callCount(), 4);
  const permanent = new TypeError('fetch failed', { cause: new Error('unexpected redirect') });
  requests.mock.mockImplementation(async () => {
    throw permanent;
  });
  await assert.rejects(check(), (error) => error === permanent);
  assert.equal(requests.mock.callCount(), 5);
  const controller = new AbortController();
  requests.mock.mockImplementation(async () => {
    setImmediate(() => controller.abort(new Error('canceled during verification')));
    return new Response(null, { status: 502 });
  });
  await assert.rejects(check(controller.signal), (error) => error === controller.signal.reason);
  await assert.rejects(check(controller.signal), (error) => error === controller.signal.reason);
  assert.equal(requests.mock.callCount(), 6);
});
