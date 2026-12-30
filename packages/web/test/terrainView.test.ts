import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fogVisibility, resolveTerrainView, type TerrainViewSettings } from '../src/view/terrainView.js';

const settings: TerrainViewSettings = {
  fullRadius: 8,
  onlineRadius: 20,
  distantTerrain: true,
  horizonRadius: 96,
  fogMode: 'vanilla',
  airFog: { enabled: true, near: 100, far: 200 },
  edgeFog: { enabled: true, near: 400, far: 600 },
};
const context = { activeRadiusChunks: 20, hasTopMap: true, topView: false, wet: false, envFogNear: 0, envFogFar: 1024 };

test('planned horizon and both vanilla bands determine the horizontal visibility limit', () => {
  const overworld = resolveTerrainView(settings, context);
  assert.equal(overworld.coverageBlocks, 1536);
  assert.deepEqual(overworld.edgeFog, { enabled: true, near: 1472, far: 1536 });
  assert.equal(overworld.visibleBlocks, 64 * 16);
  assert.equal(overworld.visibleLimit, 'air');
  const nether = resolveTerrainView(settings, { ...context, envFogNear: 10, envFogFar: 96 });
  assert.equal(nether.visibleBlocks, 6 * 16);
  assert.equal(fogVisibility(nether, 96, 0), 0);
  assert.equal(fogVisibility(nether, 53, 0), 0.5);
  const weather = resolveTerrainView(settings, { ...context, envFogNear: 20.5, envFogFar: 173.75 });
  assert.equal(weather.visibleBlocks, 173.75);
});

test('bounds keep the promised detail disk and explain unavailable terrain and device limits', () => {
  const offline = resolveTerrainView(settings, { ...context, hasTopMap: false });
  assert.equal(offline.coverageLimit, 'unavailable');
  assert.equal(offline.coverageBlocks, 320);
  assert.deepEqual(offline.edgeFog, { enabled: true, near: 288, far: 320 });
  const limited = resolveTerrainView(settings, { ...context, horizonCapChunks: 80, activeRadiusChunks: 16 });
  assert.equal(limited.onlineRadius, 16);
  assert.equal(limited.coverageLimit, 'budget');
  assert.equal(limited.coverageBlocks, 1280);
  const short = resolveTerrainView({ ...settings, horizonRadius: 15 }, context);
  assert.equal(short.coverageLimit, 'online');
  assert.equal(short.coverageBlocks, 320);
  const off = resolveTerrainView({ ...settings, distantTerrain: false }, { ...context, activeRadiusChunks: 4 });
  assert.equal(off.coverageLimit, 'disabled');
  assert.equal(off.coverageBlocks, 8 * 16);
  assert.equal(
    resolveTerrainView({ ...settings, distantTerrain: false }, { ...context, activeRadiusChunks: 32 }).onlineRadius,
    20,
  );
});

test('distant fog retains a visible horizon and does not alter either overhead camera', () => {
  const distant = resolveTerrainView({ ...settings, fogMode: 'distant' }, context);
  assert.equal(distant.visibleBlocks, 1536);
  assert.equal(distant.visibleLimit, 'edge');
  assert.equal(fogVisibility(distant, 320, 0), 1);
  assert.ok(fogVisibility(distant, 1200, 0) > 0);
  assert.equal(fogVisibility(distant, 1536, 0), 0);
  const top = resolveTerrainView({ ...settings, fogMode: 'custom' }, { ...context, topView: true });
  assert.equal(top.coverageLimit, 'viewport');
  assert.equal(top.visibleLimit, 'viewport');
  assert.equal(fogVisibility(top, 1e6, 1e6), 1);
});

test('camera water overrides both custom switches and preserves the sampled multiplier and negative start', () => {
  const wet = resolveTerrainView(
    {
      ...settings,
      fogMode: 'custom',
      airFog: { ...settings.airFog, enabled: false },
      edgeFog: { ...settings.edgeFog, enabled: false },
    },
    { ...context, wet: true, envFogNear: -8, envFogFar: 48 },
  );
  assert.deepEqual(wet.envFog, { enabled: true, near: -8, far: 48 });
  assert.equal(wet.edgeFog.enabled, true);
  assert.equal(wet.visibleLimit, 'water');
  assert.equal(wet.visibleBlocks, 48);
  assert.equal(fogVisibility(wet, 20, 0), 0.5);
});

test('distance fog uses a capped cylinder, environment uses the diagonal, disabling both keeps the budget', () => {
  const custom = { ...settings, fogMode: 'custom' as const };
  const view = resolveTerrainView(custom, context);
  assert.equal(fogVisibility(view, 90, -120), 0.5);
  const edge = resolveTerrainView({ ...custom, airFog: { ...custom.airFog, enabled: false } }, context);
  assert.equal(fogVisibility(edge, 400, -500), 0.5);
  assert.equal(fogVisibility(edge, 500, 0), 0.5);
  const none = resolveTerrainView(
    { ...custom, airFog: { ...custom.airFog, enabled: false }, edgeFog: { ...custom.edgeFog, enabled: false } },
    context,
  );
  assert.equal(none.visibleBlocks, 1536);
  assert.equal(none.visibleLimit, 'terrain');
  assert.equal(fogVisibility(none, 99999, 0), 1);
  const hardCut = resolveTerrainView(
    { ...custom, airFog: { enabled: true, near: 128, far: 2048 }, edgeFog: { enabled: false, near: 100, far: 200 } },
    context,
  );
  assert.equal(hardCut.visibleLimit, 'terrain');
  assert.equal(hardCut.envFog.far, 2048);
});
