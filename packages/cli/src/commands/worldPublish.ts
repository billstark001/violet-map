import { mkdir, realpath, rmdir, lstat, readFile, writeFile, rename, unlink } from 'node:fs/promises';
import { canonicalJson } from '@violet-map/core/resources';
import path from 'node:path';
import { assertWorldName } from '@violet-map/core/domain';
import { directory, disjoint } from './terrainPaths.js';
import { loadCapability } from '../capabilities.js';

export interface WorldPublishOptions {
  from: string;
  world: string;
  serverConfig: string;
  topMap?: boolean;
  wallColors?: boolean;
}

export async function publishWorld(options: WorldPublishOptions) {
  const start = performance.now();
  const elapsed = () => Math.round(performance.now() - start);
  assertWorldName(options.world);
  const { loadServerConfig } = await loadCapability('@violet-map/server/configuration');
  const config = loadServerConfig({ configFile: options.serverConfig });
  const { delivery, publication, source, roles } = config.resources;
  if (
    !roles.includes('publish') ||
    delivery.mode !== 'public' ||
    !publication.storeMount ||
    !delivery.targetMount ||
    source.consistency !== 'snapshot'
  )
    throw new Error(
      'world publish requires a snapshot publisher with a public target mount and a private publication store',
    );
  const { backends, mounts } = config.storage;
  const backend = backends[mounts.worlds.backend];
  if (backend.driver !== 'local') throw new Error('world publish requires a dedicated local worlds mount');
  const target = backends[delivery.targetMount.backend];
  const control = backends[publication.storeMount.backend];
  if (target.driver === 'server' || control.driver === 'server')
    throw new Error('publish to a local or S3 storage backend');
  if (target.driver === 's3' && control.driver === 's3' && target.bucket === control.bucket)
    throw new Error('use a separate private bucket for the publication store');
  const from = await realpath(options.from);
  const worldsRoot = await directory(path.resolve(backend.root, mounts.worlds.prefix));
  const stateDir = worldsRoot + '.violet-publish';
  disjoint(from, worldsRoot);
  disjoint(from, stateDir);
  if ((await directory(stateDir)) !== stateDir) throw new Error('publication state cannot be a symlink');
  for (const mount of [delivery.targetMount, publication.storeMount]) {
    const b = backends[mount.backend];
    if (b.driver === 'local') {
      const dest = await directory(path.resolve(b.root, mount.prefix));
      disjoint(from, dest);
      disjoint(stateDir, dest);
    }
  }
  const targetIdentity = JSON.stringify([
    delivery.publicBaseUrl,
    delivery.targetMount.prefix,
    target.driver === 's3' ? [target.endpoint ?? null, target.region, target.bucket] : await directory(target.root),
    [...config.server.cors.origins].sort(),
  ]);
  await mkdir(stateDir, { recursive: true });
  const lock = path.join(stateDir, 'lock');
  try {
    await mkdir(lock);
  } catch (e) {
    if ((e as NodeJS.ErrnoException).code !== 'EEXIST') throw e;
    throw new Error('another export may be active, inspect ' + lock + ' before removing the stale lock directory');
  }
  try {
    const { createServices } = await loadCapability('@violet-map/server/services');
    const services = await createServices(config, { resumePublications: false });
    const { store, publication: publisher, target: publicTarget } = services.resources;
    const ticker = setInterval(
      () =>
        console.error(
          JSON.stringify({
            elapsedMs: elapsed(),
            terrain: publisher.incrementalMetrics,
            public: publicTarget?.metrics,
          }),
        ),
      30000,
    );
    try {
      const head = await store!.head();
      // The previous private manifest is a disposable hint. Always read the
      // authoritative head and validate the local bytes against that head.
      const hint = path.join(stateDir, 'last-manifest.json');
      let seeded = false;
      if (head) {
        const info = await lstat(hint).catch(() => undefined);
        if (info?.isFile() && info.size === head.manifest.bytes && info.size <= store!.maxDocumentBytes) {
          const bytes = await readFile(hint).catch(() => null);
          if (bytes) seeded = store!.seedManifest(head, bytes);
        }
      }
      const previous = head ? await store!.manifest(head) : null;
      if (previous?.overlays.length) throw new Error('use a dedicated control store without overlay publications');
      const { exportWorldTerrain, readTerrainDigests } = await import('./terrain.js');
      const beforeExport = elapsed();
      const regionDigests = await readTerrainDigests({ worldsRoot, stateDir, excludeWorld: options.world });
      const { regionDigests: current, ...terrain } = await exportWorldTerrain({
        from,
        world: options.world,
        worldsRoot,
        stateDir,
      });
      Object.assign(regionDigests, current);
      const retained = new Map<string, Record<string, string>>();
      for (const [key, digest] of Object.entries(regionDigests)) {
        const world = JSON.parse(key)[0] as string;
        const group = retained.get(world) ?? {};
        group[key] = digest;
        retained.set(world, group);
      }
      if (previous?.worlds.some((w) => !retained.has(w.id)))
        throw new Error('missing previously published world in local exports, refusing to drop it');
      const beforeBake = elapsed();
      const previousMaps = Object.values(previous?.topMaps ?? {});
      const mapWorlds = new Set(previousMaps.map((dim) => dim.world));
      const wallWorlds = new Set(previousMaps.filter((dim) => dim.topMap?.wallColors).map((dim) => dim.world));
      if (options.topMap || options.wallColors) mapWorlds.add(options.world);
      const topMaps = [];
      // Asset inputs are shared by every world. A resource pack change
      // invalidates tiles in all enabled worlds in the same publication.
      for (const [world, digests] of retained) {
        if (!mapWorlds.has(world)) {
          const manifest = path.join(worldsRoot, world, '.violet-map', 'top-map', 'manifest.json');
          const exists = await lstat(manifest).catch((error) => {
            if (error.code !== 'ENOENT') throw error;
            return undefined;
          });
          if (!exists) continue;
        }
        const { bakePublishedTerrain } = await import('./bakeImplementation.js');
        const baked = await bakePublishedTerrain({
          worldsRoot,
          world,
          // Preserve the committed profile even if the publisher's local bake
          // cache disappeared or contains an interrupted profile change.
          wallColors:
            (world === options.world ? options.wallColors : undefined) ??
            (previous ? wallWorlds.has(world) : undefined),
          stateDir,
          regionDigests: digests,
          assetDirs: config.assets.dirs,
          gameData: services.gameData!,
        });
        topMaps.push({ world, ...baked });
      }
      const beforePublish = elapsed();
      const result = await publisher.publishIncremental(head?.publicationId ?? null, { targetIdentity, regionDigests });
      if (!seeded || result.publicationId !== head?.publicationId) {
        try {
          const tmp = path.join(lock, 'manifest.json');
          await writeFile(tmp, canonicalJson(await store!.manifest(result)), { flag: 'wx' });
          await rename(tmp, hint);
        } catch {
          await unlink(path.join(lock, 'manifest.json')).catch(() => {});
          console.error('Published successfully but the local manifest cache could not be updated');
        }
      }
      // Include the remote writer lease release in the measured traffic.
      await services.close();
      return {
        publicationId: result.publicationId,
        revision: result.revision,
        changed: result.publicationId !== head?.publicationId,
        exportMs: beforeBake - beforeExport,
        bakeMs: beforePublish - beforeBake,
        topMaps,
        publishMs: elapsed() - beforePublish,
        totalMs: elapsed(),
        terrain,
        publication: publisher.incrementalMetrics,
        public: publicTarget!.metrics,
        storage: services.mounts.metrics().filter((row) => row.role === 'publication' || row.role === 'public-copy'),
      };
    } finally {
      clearInterval(ticker);
      await services.close();
    }
  } finally {
    await rmdir(lock);
  }
}
