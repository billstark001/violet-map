import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { install } from './client-libs.mjs';

const hash = (text) => createHash('sha1').update(text).digest('hex');

test('checks metadata and client before installing up to four plain libraries at a time', async (t) => {
  const dir = await mkdtemp(join(tmpdir(), 'violet-registry-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const artifact = (id) => ({ path: `local/artifacts/${id}.jar`, url: id, sha1: hash(id) });
  const libraries = Array.from({ length: 9 }, (_, i) => ({
    name: `org:test${i}:1`,
    downloads: { artifact: artifact(`test${i}`) },
  }));
  libraries.push(
    { name: 'org:skip:1:natives-linux' },
    { name: 'org:natives-skip:1' },
    { name: 'org:classifier:1:jdk' },
  );
  const metadata = JSON.stringify({ downloads: { client: artifact('client') }, libraries });
  const sha1 = hash(metadata);
  const source = `https://piston-meta.mojang.com/v1/packages/${sha1}/26.4.1.json`;
  const calls = [];
  let active = 0;
  let peak = 0;
  let release;
  const barrier = new Promise((resolve) => {
    release = resolve;
  });
  async function download(url, file) {
    calls.push(url);
    peak = Math.max(peak, ++active);
    if (active === 4) release();
    if (url.startsWith('test')) await barrier;
    await writeFile(file, url === source ? metadata : url);
    active--;
  }
  await install('26.4.1', dir, sha1, download);
  assert.deepEqual(calls.slice(0, 2), [source, 'client']);
  assert.equal(peak, 4);
  assert.equal(calls.length, 11);
  assert.equal(await readFile(join(dir, '26.4.1.jar'), 'utf8'), 'client');
  const libs = join(dir, 'libs26.4.1');
  assert.deepEqual(
    (await readdir(libs)).sort(),
    Array.from({ length: 9 }, (_, i) => `test${i}.jar`),
  );
  const stale = join(libs, 'test2.jar');
  await writeFile(stale, 'stale');
  calls.length = 0;
  await install('26.4.1', dir, sha1, download);
  assert.deepEqual(calls, ['test2']);
  assert.equal(await readFile(stale, 'utf8'), 'test2');

  const metadataFile = join(dir, '26.4.1.json');
  await writeFile(metadataFile, 'stale metadata');
  await assert.rejects(
    install('26.4.1', dir, sha1, (_, file) => writeFile(file, 'invalid')),
    /checksum mismatch/,
  );
  assert.equal(await readFile(metadataFile, 'utf8'), 'stale metadata');
  assert.ok(!(await readdir(dir)).some((name) => name.endsWith('.part')));
});
