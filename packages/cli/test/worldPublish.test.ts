import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { test, type TestContext } from 'node:test';
import { deflateSync, gunzipSync } from 'node:zlib';
import type { PublicationManifest } from '@violet-map/core/resources';
import { LocalStorage } from '@violet-map/storage/local';
import { publishWorld } from '../src/commands/worldPublish.js';

const { comp, int, byte, string, list, writeUncompressed } = createRequire(
  new URL('../../core/package.json', import.meta.url),
)('prismarine-nbt');

// Two adjacent columns sharing the same region. Keep the location table and
// timestamp sector identical across writes, even when terrain has changed.
function region(firstBlock: string, metadata = 'private') {
  const file = Buffer.alloc(4 * 4096);
  for (const [x, block] of [firstBlock, 'minecraft:dirt'].entries()) {
    const raw = writeUncompressed(
      comp({
        DataVersion: int(5023),
        xPos: int(x),
        zPos: int(0),
        yPos: int(0),
        sections: list(
          comp([
            {
              Y: byte(0),
              block_states: comp({ palette: list(comp([{ id: string(block) }])) }),
              biomes: comp({ palette: list(string(['minecraft:plains'])) }),
            },
          ]),
        ),
        attachments: comp({ marker: string('mod-only-' + metadata) }),
      }),
    );
    const compressed = deflateSync(raw);
    const sector = x + 2;
    file.writeUInt32BE(sector * 256 + 1, x * 4);
    file.writeUInt32BE(compressed.length + 1, sector * 4096);
    file[sector * 4096 + 4] = 2;
    file.set(compressed, sector * 4096 + 5);
  }
  return file;
}

async function fixture(t: TestContext) {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-world-publish-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const from = path.join(root, 'Save');
  const file = path.join(from, 'dimensions/minecraft/overworld/region/r.0.0.mca');
  await fs.mkdir(path.dirname(file), { recursive: true });
  await fs.writeFile(file, region('minecraft:stone'));
  const worldsRoot = path.join(root, 'exports');
  const serverConfig = path.join(root, 'publisher.json');
  const options = { from, world: 'village', serverConfig };
  const config = {
    deployment: { profile: 'public' },
    data: { dir: path.join(root, 'data') },
    storage: {
      backends: { local: { driver: 'local', root } },
      mounts: { worlds: { backend: 'local', prefix: 'exports' } },
    },
    resources: {
      roles: ['publish'],
      source: { consistency: 'snapshot', scope: 'test' },
      delivery: {
        mode: 'public',
        objectSuffix: '.bin',
        targetMount: { backend: 'local', prefix: 'public' },
        publicBaseUrl: 'https://cdn.example/',
      },
      publication: { storeMount: { backend: 'local', prefix: 'private' } },
    },
  };
  const configure = () => fs.writeFile(serverConfig, JSON.stringify(config));
  await configure();
  const head = async () => JSON.parse(await fs.readFile(path.join(root, 'private/heads/current.json'), 'utf8'));
  const objects = new LocalStorage(root);
  const cdn = { reads: 0, packs: [] as Buffer[], fail: false };
  t.mock.method(globalThis, 'fetch', async (input: string | URL | Request, init?: RequestInit) => {
    const request = new Request(input, init);
    const url = new URL(request.url);
    assert.equal(url.origin, 'https://cdn.example');
    assert.equal(request.method, 'GET');
    const key = url.pathname.slice(1);
    assert.match(key, /^objects\/[0-9a-f]{2}\/[0-9a-f]{64}\.bin$/);
    const bytes = await objects.read('public/' + key);
    const metadata = await objects.httpMetadata('public/' + key);
    assert.ok(bytes && metadata);
    cdn.reads++;
    if (metadata.contentType === 'application/octet-stream') {
      if (cdn.fail) return new Response(null, { status: 403 });
      cdn.packs.push(gunzipSync(bytes));
    }
    return new Response(new Uint8Array(bytes), {
      headers: {
        'access-control-allow-origin': '*',
        'cache-control': metadata.cacheControl!,
        'content-type': metadata.contentType,
      },
    });
  });
  return { worldsRoot, file, options, config, configure, head, cdn };
}

test('world publish filters a full save, skips unchanged resources and packs only new terrain on subsequent runs', async (t) => {
  const { options, file, head, cdn } = await fixture(t);
  const first = await publishWorld(options);
  assert.equal(first.changed, true);
  assert.equal(first.publicationId, (await head()).publicationId);
  assert.equal(first.terrain.chunks, 2);
  assert.equal(first.publication.changedChunks, 2);
  assert.ok(first.public.uploadedBytes > 0);
  assert.equal(first.public.verifiedBytes, first.public.uploadedBytes);
  assert.equal(first.public.verifyGet, cdn.reads);
  assert.equal(cdn.packs.length, 1);
  assert.ok(cdn.packs[0].includes('minecraft:stone'));
  assert.ok(cdn.packs[0].includes('minecraft:dirt'));
  assert.ok(!cdn.packs[0].includes('mod-only'));
  assert.deepEqual(await fs.readFile(file), region('minecraft:stone'));

  for (const metadataChanged of [false, true]) {
    if (metadataChanged) await fs.writeFile(file, region('minecraft:stone', 'different'));
    const same = await publishWorld(options);
    assert.equal(same.changed, false);
    assert.equal(same.publicationId, first.publicationId);
    assert.equal(same.publication.reusedRegions, 1);
    assert.equal(same.public.uploadedBytes, 0);
    assert.equal(same.public.verifyGet, 0);
    assert.equal(cdn.reads, first.public.verifyGet);
  }

  await fs.writeFile(file, region('minecraft:granite'));
  const next = await publishWorld(options);
  assert.equal(next.revision, first.revision + 1);
  assert.equal(next.publicationId, (await head()).publicationId);
  assert.equal(next.publication.changedChunks, 1);
  assert.equal(next.publication.reusedChunks, 1);
  assert.equal(next.public.put, 2, 'one chunk pack and one public region index');
  assert.equal(next.public.verifyGet, 2);
  assert.ok(next.public.uploadedBytes < first.public.uploadedBytes);
  assert.equal(cdn.packs.length, 2);
  assert.ok(cdn.packs[1].includes('minecraft:granite'));
  assert.ok(!cdn.packs[1].includes('minecraft:dirt'));
});

test('world publish includes Top Map in the initial snapshot and reuses it on an identical run', async (t) => {
  const { options, worldsRoot, head, cdn } = await fixture(t);
  const withMap = { ...options, topMap: true };
  const first = await publishWorld(withMap);
  assert.equal(first.publicationId, (await head()).publicationId);
  assert.equal(first.publication.changedChunks, 2);
  assert.equal(first.topMaps[0].baked, 1);
  assert.equal(first.topMaps[0].reused, 0);
  const manifest: PublicationManifest = JSON.parse(
    await fs.readFile(path.join(worldsRoot + '.violet-publish', 'last-manifest.json'), 'utf8'),
  );
  const [dimension] = Object.values(manifest.topMaps);
  assert.equal(dimension.dimension, 'minecraft:overworld');
  assert.equal(dimension.topMap?.regions.length, 1);

  const same = await publishWorld(withMap);
  assert.equal(same.changed, false);
  assert.equal(same.publicationId, first.publicationId);
  assert.equal(same.publication.reusedChunks, 2);
  assert.equal(same.topMaps[0].baked, 0);
  assert.equal(same.topMaps[0].reused, 1);
  assert.equal(same.public.put, 0);
  assert.equal(cdn.reads, first.public.verifyGet);
});

test('world publish enables Top Map on existing terrain and keeps it current on normal publishes', async (t) => {
  const { options, file, worldsRoot } = await fixture(t);
  const initial = await publishWorld(options);
  assert.deepEqual(initial.topMaps, []);
  const tiles = await publishWorld({ ...options, topMap: true });
  assert.equal(tiles.publication.changedChunks, 0);
  assert.equal(tiles.publication.reusedChunks, 2);
  assert.equal(tiles.topMaps[0].baked, 1);
  assert.equal(tiles.public.put, 1);
  const dir = path.join(worldsRoot, options.world, '.violet-map', 'top-map');
  const manifest = async () =>
    JSON.parse(await fs.readFile(path.join(dir, 'manifest.json'), 'utf8')).dimensions['minecraft:overworld'];
  const first = await manifest();
  assert.equal(first.hasTopMap, true);
  const unchanged = await publishWorld(options);
  assert.equal(unchanged.publicationId, tiles.publicationId);
  assert.equal(unchanged.topMaps[0].reused, 1);
  assert.equal(unchanged.topMaps[0].baked, 0);
  assert.equal(unchanged.public.verifyGet, 0);
  await fs.writeFile(file, region('minecraft:granite'));
  const changed = await publishWorld(options);
  assert.equal(changed.topMaps[0].baked, 1);
  assert.equal(changed.publication.changedChunks, 1);
  assert.notEqual((await manifest()).topMap.regions[0].hash, first.topMap.regions[0].hash);
});

test('wall color opt-in invalidates only Top Map actions and survives ordinary publication', async (t) => {
  const { options, worldsRoot } = await fixture(t);
  const read = async () => {
    const manifest: PublicationManifest = JSON.parse(
      await fs.readFile(path.join(worldsRoot + '.violet-publish', 'last-manifest.json'), 'utf8'),
    );
    return Object.values(manifest.topMaps)[0].topMap!.regions[0];
  };
  await publishWorld({ ...options, topMap: true });
  const old = await read();
  const upgraded = await publishWorld({ ...options, wallColors: true });
  const wall = await read();
  assert.equal(upgraded.publication.changedChunks, 0);
  assert.equal(upgraded.topMaps[0].baked, 1);
  assert.equal(wall.artifact?.format, 'topmap-msgpack-v7');
  assert.notEqual(old.hash, wall.hash);
  assert.equal((await publishWorld(options)).topMaps[0].reused, 1);
  assert.deepEqual(await read(), wall);
  await publishWorld({ ...options, wallColors: false });
  assert.deepEqual(await read(), old);
});

test('world publish recovers a corrupt same-length manifest hint from the private store', async (t) => {
  const { options, worldsRoot } = await fixture(t);
  const first = await publishWorld(options);
  const hint = path.join(worldsRoot + '.violet-publish', 'last-manifest.json');
  const original = await fs.readFile(hint);
  await fs.writeFile(hint, Buffer.alloc(original.length));
  const next = await publishWorld(options);
  assert.equal(next.publicationId, first.publicationId);
  assert.equal(next.public.verifyGet, 0);
  assert.deepEqual(await fs.readFile(hint), original);
});

test('world publish preserves the committed head on failed verification and retries from the local export', async (t) => {
  const { options, file, head, cdn } = await fixture(t);
  const first = await publishWorld(options);
  await fs.writeFile(file, region('minecraft:granite'));
  cdn.fail = true;
  await assert.rejects(publishWorld(options), { code: 'RESOURCE_INTEGRITY_FAILED' });
  assert.equal((await head()).publicationId, first.publicationId);
  cdn.fail = false;
  const recovered = await publishWorld(options);
  assert.equal(recovered.terrain.changedChunks, 0);
  assert.equal(recovered.publication.changedChunks, 1);
  assert.equal(recovered.revision, first.revision + 1);
  assert.equal((await head()).publicationId, recovered.publicationId);
});

test('world publish rejects a shared public bucket and overlapping input before writing', async (t) => {
  const { worldsRoot, options, config, configure, cdn } = await fixture(t);
  await assert.rejects(publishWorld({ ...options, from: path.dirname(worldsRoot) }), /overlap/);
  Object.assign(config.storage.backends, {
    remote: { driver: 's3', bucket: 'one-bucket', endpoint: 'https://objects.example/' },
    control: { driver: 's3', bucket: 'one-bucket', endpoint: 'https://objects.example' },
  });
  config.resources.delivery.targetMount.backend = 'remote';
  config.resources.publication.storeMount.backend = 'control';
  await configure();
  await assert.rejects(publishWorld(options), /separate private bucket/);
  await assert.rejects(fs.stat(worldsRoot), { code: 'ENOENT' });
  assert.equal(cdn.reads, 0);
});

test('world publish refuses an unmanaged export or a different local snapshot missing a published world', async (t) => {
  const { options, worldsRoot, config, configure, head, cdn } = await fixture(t);
  const first = await publishWorld(options);
  config.storage.mounts.worlds.prefix = 'other-exports';
  await configure();
  await assert.rejects(publishWorld({ ...options, world: 'another' }), /missing previously published world/);
  config.storage.mounts.worlds.prefix = 'exports';
  await configure();
  const unrelated = path.join(worldsRoot, 'unmanaged');
  await fs.mkdir(unrelated);
  await fs.writeFile(path.join(unrelated, 'level.dat'), 'private');
  await assert.rejects(publishWorld(options), /unmanaged terrain world/);
  assert.equal(await fs.readFile(path.join(unrelated, 'level.dat'), 'utf8'), 'private');
  assert.equal((await head()).publicationId, first.publicationId);
  assert.equal(cdn.reads, first.public.verifyGet);
});
