import assert from 'node:assert/strict';
import net from 'node:net';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { isWithinDirectory } from '../helpers/filesystem.mjs';
import { test } from 'node:test';

import { execute } from '../helpers/process.mjs';
import { project, cleanEnv, boot } from './helpers/artifacts.mjs';

test('server production deployment is self-contained; public/sync/full and startup failure release resources', async (t) => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-production-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const artifact = path.join(root, 'server');
  await execute('pnpm', ['--filter', '@violet-map/server', 'deploy', '--legacy', '--prod', artifact], {
    cwd: project,
    timeout: 120_000,
    maxBuffer: 4 * 1024 ** 2,
  });
  const canonicalArtifact = await fs.realpath(artifact);
  const work = path.join(root, 'unrelated-cwd');
  await fs.mkdir(work);
  for (const name of ['tsx', 'typescript', 'vite', '@violet-renderer/wasm', '@violet-map/web', '@violet-map/admin'])
    await assert.rejects(fs.stat(path.join(artifact, 'node_modules', name)), { code: 'ENOENT' });
  for (const name of ['server', 'core', 'storage']) {
    const location = name === 'server' ? artifact : path.join(artifact, 'node_modules/@violet-map', name);
    await assert.rejects(fs.stat(path.join(location, 'src')), { code: 'ENOENT' });
    const manifest = JSON.parse(await fs.readFile(path.join(location, 'package.json'), 'utf8'));
    for (const entry of Object.values(manifest.exports))
      for (const condition of ['default', 'types'])
        assert.ok((await fs.stat(path.join(location, entry[condition]))).isFile());
  }
  async function checkLinks(dir) {
    for (const entry of await fs.readdir(dir, { withFileTypes: true })) {
      const file = path.join(dir, entry.name);
      assert.ok(entry.name !== 'wasm' || path.basename(dir) !== '@violet-renderer', file);
      if (entry.isSymbolicLink()) assert.ok(isWithinDirectory(canonicalArtifact, await fs.realpath(file)), file);
      else if (entry.isDirectory()) await checkLinks(file);
    }
  }
  await checkLinks(artifact);
  await execute(
    process.execPath,
    [
      '--input-type=module',
      '-e',
      `
    import assert from 'node:assert/strict';
    for (const entry of ['@violet-map/core/mesher', '@violet-map/server/contracts'])
      await assert.rejects(import(entry), { code: 'ERR_PACKAGE_PATH_NOT_EXPORTED' });
    const core = await import('@violet-map/core');
    for (const name of ['ModelBaker', 'meshSection', 'computeColumnLight', 'CameraGridTracker', 'LocalWorldStorage'])
      assert.equal(name in core, false, name);
    const storage = await import('@violet-map/core/storage');
    assert.deepEqual(Object.keys(storage), []);
    const { defaultDataUrl } = await import('@violet-map/core/defaults');
    const { readFile } = await import('node:fs/promises');
    for (const name of ['biomes.json', 'dimensions.json', 'block-overrides.json']) {
      const data = JSON.parse(await readFile(defaultDataUrl(name), 'utf8'));
      assert.ok(Object.keys(data).length > 0);
    }
  `,
    ],
    { cwd: artifact, env: cleanEnv },
  );
  await execute(
    process.execPath,
    [
      '--input-type=module',
      '-e',
      `await Promise.all(${JSON.stringify(['app', 'services', 'configuration', 'admin'].map((name) => pathToFileURL(path.join(artifact, 'dist/src', name + '.js')).href))}.map(url => import(url)))`,
    ],
    { cwd: work, env: { ...cleanEnv, VIOLET_MAP_CONFIG: '/missing/config.yaml' } },
  );
  assert.deepEqual(await fs.readdir(work), []);

  for (const profile of ['public', 'sync', 'full']) {
    const data = path.join(root, profile);
    const env = {
      DEPLOYMENT_PROFILE: profile,
      DATA_DIR: data,
      WORLDS_DIR: path.join(data, 'worlds'),
      DATABASE_DIR: path.join(data, 'users.pglite'),
      STATIC_API_TOKEN: 'production-service-token',
      ROOT_USERNAME: 'operator',
      ROOT_PASSWORD: 'production-root-password',
    };
    if (profile === 'public') {
      env.STATIC_DIR = path.join(root, 'static');
      await fs.mkdir(path.join(env.STATIC_DIR, 'admin'), { recursive: true });
      await fs.writeFile(path.join(env.STATIC_DIR, 'index.html'), '<html>viewer</html>');
      await fs.writeFile(path.join(env.STATIC_DIR, 'admin/index.html'), '<html>admin</html>');
    }
    if (profile === 'full') {
      await assert.rejects(boot(artifact, env, work), /Run server db:migrate/);
      await assert.rejects(fs.stat(env.DATABASE_DIR + '.lock'), { code: 'ENOENT' });
      const result = await execute(process.execPath, [path.join(artifact, 'dist/src/db/maintenance.js'), 'migrate'], {
        cwd: work,
        env: { ...cleanEnv, ...env },
      });
      assert.equal(JSON.parse(result.stdout).state, 'current');
    }
    const server = await boot(artifact, env, work);
    t.after(() => server.close());
    const request = (url, init) => fetch(server.url + url, init);
    const caps = await (await request('/api/capabilities')).json();
    assert.equal(caps.authMode, { public: 'none', sync: 'static', full: 'users' }[profile]);
    assert.deepEqual(await (await request('/api/worlds')).json(), []);
    assert.ok(Object.keys(await (await request('/api/data/biomes')).json()).length > 0);
    const bundle = await (await request('/api/assets/bundle')).json();
    assert.ok(bundle.models['minecraft:violet_map/block_entity/chest']);
    if (profile !== 'full') {
      await assert.rejects(fs.stat(env.DATABASE_DIR), { code: 'ENOENT' });
      assert.equal((await request('/api/auth/login', { method: 'POST' })).status, 404);
    }
    if (profile === 'public') {
      const viewer = await request('/');
      assert.equal(viewer.status, 200);
      assert.match(await viewer.text(), /viewer/);
      assert.equal(viewer.headers.get('cache-control'), 'no-store');
      assert.equal((await request('/admin/')).status, 200);
      assert.equal((await request('/api/does-not-exist')).status, 404);
    }
    if (profile === 'public') {
      assert.equal(
        (await request('/api/admin/storage/list', { headers: { authorization: 'Bearer production-service-token' } }))
          .status,
        404,
      );
      await assert.rejects(fs.stat(data), { code: 'ENOENT' });
    } else {
      let token = env.STATIC_API_TOKEN;
      if (profile === 'full') {
        const login = await request('/api/auth/login', {
          method: 'POST',
          headers: { 'content-type': 'application/json' },
          body: JSON.stringify({ username: env.ROOT_USERNAME, password: env.ROOT_PASSWORD }),
        });
        assert.equal(login.status, 200);
        token = (await login.json()).token;
      }
      assert.equal((await request('/api/admin/storage/list')).status, 401);
      assert.equal(
        (await request('/api/admin/storage/list', { headers: { authorization: `Bearer ${token}` } })).status,
        200,
      );
      if (profile === 'full') {
        assert.equal(
          (await request('/api/auth/logout', { method: 'POST', headers: { authorization: `Bearer ${token}` } })).status,
          200,
        );
        assert.equal((await request('/api/auth/me', { headers: { authorization: `Bearer ${token}` } })).status, 401);
      }
    }
    await server.close();
    await assert.rejects(fs.stat(env.DATABASE_DIR + '.lock'), { code: 'ENOENT' });
    if (profile === 'full') {
      const occupied = net.createServer();
      await new Promise((resolve) => occupied.listen(0, resolve));
      try {
        await assert.rejects(
          execute(process.execPath, [path.join(artifact, 'dist/src/index.js')], {
            cwd: work,
            env: { ...cleanEnv, ...env, PORT: String(occupied.address().port) },
            timeout: 20_000,
          }),
          /EADDRINUSE/,
        );
        await assert.rejects(fs.stat(env.DATABASE_DIR + '.lock'), { code: 'ENOENT' });
      } finally {
        await new Promise((resolve) => occupied.close(resolve));
      }
    }
  }
});

test('packed library/CLI exports exist and workspace versions are converted for publication', async (t) => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-pack-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const sources = ['core', 'storage', 'resources', 'server', 'cli'].map((name) => 'packages/' + name);
  for (const source of [...sources, 'renderer/data', 'renderer/npm']) {
    const name = path.basename(source);
    const archive = path.join(root, name + '.tgz');
    await execute('pnpm', ['pack', '--out', archive], { cwd: path.join(project, source) });
    const unpack = path.join(root, name);
    await fs.mkdir(unpack);
    await execute('tar', ['-xzf', archive, '-C', unpack]);
    const directory = path.join(unpack, 'package');
    const metadata = JSON.parse(await fs.readFile(path.join(directory, 'package.json'), 'utf8'));
    for (const group of ['dependencies', 'peerDependencies'])
      for (const version of Object.values(metadata[group] ?? {})) assert.ok(!version.startsWith('workspace:'));
    if (metadata.name === '@violet-renderer/data') {
      assert.equal(metadata.exports['./*'], './*');
      for (const file of [
        'biomes.json',
        'dimensions.json',
        'block-overrides.json',
        'blocks-26.1.tsv',
        'mesh.d.ts',
        'assets/minecraft/models/violet_map/block_entity/chest.json',
      ])
        assert.ok((await fs.stat(path.join(directory, file))).isFile(), file);
    } else {
      for (const entry of Object.values(metadata.exports ?? {}))
        for (const condition of ['default', 'types'])
          assert.ok((await fs.stat(path.join(directory, entry[condition]))).isFile());
    }
    if (metadata.name === '@violet-renderer/wasm') {
      // Loading the packed Node entry catches missing bindings and relative
      // paths that work only while running inside the workspace.
      const modulePath = path.join(directory, metadata.exports['./analysis'].default);
      const { averageTexture } = await import(pathToFileURL(modulePath).href);
      assert.deepEqual(averageTexture(new Uint8Array([255, 0, 0, 255])), [1, 0, 0]);
    }
    for (const bin of Object.values(metadata.bin ?? {})) assert.ok((await fs.stat(path.join(directory, bin))).isFile());
    await assert.rejects(fs.stat(path.join(directory, 'src')), { code: 'ENOENT' });
  }
  for (const name of ['web', 'admin']) {
    const assets = path.join(project, 'packages', name, 'dist/assets');
    const files = await fs.readdir(assets);
    const wasm = files.filter((file) => file.endsWith('.wasm'));
    assert.equal(wasm.length > 0, name === 'web');
    for (const file of wasm) assert.ok(WebAssembly.validate(await fs.readFile(path.join(assets, file))));
    for (const file of files)
      if (file.endsWith('.js'))
        assert.doesNotMatch(
          await fs.readFile(path.join(assets, file), 'utf8'),
          /@aws-sdk|@electric-sql\/pglite|drizzle-orm|node:fs/,
        );
  }
});
