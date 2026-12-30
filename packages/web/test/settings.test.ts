import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createSettingsStore, SETTINGS_STORAGE_KEY } from '../src/state/settings.js';

function memory(initial: string) {
  let value = initial;
  return {
    getItem: () => value,
    setItem: (_key: string, next: string) => {
      value = next;
    },
  };
}

test('fresh desktop horizons follow available overworld tiles without copying the preset into other worlds or devices', () => {
  const storage = memory('{}');
  const store = createSettingsStore('?world=city', storage);
  const view = () => store.state.peek().terrainView;
  assert.equal(view().distantTerrain, false);
  store.setTopMapAvailable(true);
  assert.deepEqual(
    [view().fullRadius, view().onlineRadius, view().horizonRadius, view().distantTerrain, view().fogMode],
    [8, 20, 96, true, 'distant'],
  );
  store.persist(true);
  for (const dimension of ['minecraft:the_nether', 'minecraft:the_end', 'mod:alpine']) {
    store.update({ dimension });
    store.setTopMapAvailable(true);
    assert.equal(view().fogMode, 'vanilla');
    assert.equal(view().distantTerrain, false);
  }
  const mobile = createSettingsStore('', storage, true);
  mobile.setTopMapAvailable(true);
  const phone = mobile.state.peek().terrainView;
  assert.deepEqual(
    [phone.fullRadius, phone.onlineRadius, phone.distantTerrain, phone.fogMode],
    [4, 12, false, 'vanilla'],
  );
  const reload = createSettingsStore('', storage);
  reload.setTopMapAvailable(true);
  assert.equal(reload.state.peek().terrainView.distantTerrain, true);
});

test('versioned per-device migration retains old distances and fog even when remote terrain is available', () => {
  const storage = memory(
    JSON.stringify({
      world: 'island',
      viewDistance: 22,
      lodDistance: 128,
      mobile: { viewDistance: 6, lodDistance: 13 },
    }),
  );
  for (const mobile of [false, true]) {
    const store = createSettingsStore('', storage, mobile);
    store.setTopMapAvailable(true);
    const profile = store.state.peek().terrainView;
    assert.equal(profile.onlineRadius, mobile ? 19 : 150);
    assert.equal(profile.fogMode, 'vanilla');
    assert.equal(profile.distantTerrain, false);
    store.persist(true);
    const raw = JSON.parse(storage.getItem());
    assert.equal((mobile ? raw.mobile : raw).terrainView.version, 1);
    assert.deepEqual(createSettingsStore('', storage, mobile).state.peek().terrainView, profile);
  }
});

test('sparse world and dimension overrides survive reload and preserve independent device settings and paired endpoints', () => {
  const storage = memory('{}');
  const store = createSettingsStore('', storage);
  const dimension = 'mod:nether';
  store.update({ world: 'A|B', dimension });
  const band = { enabled: true, near: 35, far: 250 };
  store.updateTerrain({ fullRadius: 9, airFog: band, fogMode: 'custom', distantTerrain: true });
  store.updateTerrain({ onlineRadius: 18, airFog: { enabled: false, near: 1, far: 99 } }, 'device');
  assert.equal(store.state.peek().terrainView.onlineRadius, 18);
  assert.deepEqual(store.state.peek().terrainView.airFog, band);
  store.setTopMapAvailable(true);
  store.setTopMapAvailable(false);
  assert.equal(store.state.peek().terrainView.distantTerrain, true);
  store.update({ world: '__proto__' });
  assert.equal(store.state.peek().terrainView.fullRadius, 8);
  assert.equal(store.state.peek().terrainView.airFog.enabled, false);
  store.updateTerrain({ fullRadius: 16 });
  store.update({ world: 'A|B', dimension: 'minecraft:the_nether' });
  assert.equal(store.state.peek().terrainView.fogMode, 'vanilla');
  store.persist(true);
  const next = createSettingsStore('', storage);
  next.update({ dimension });
  assert.equal(next.state.peek().terrainView.fullRadius, 9);
  assert.deepEqual(next.state.peek().terrainView.airFog, band);
  next.resetTerrain();
  assert.equal(next.state.peek().terrainView.fullRadius, 8);
  assert.equal(next.state.peek().terrainView.airFog.enabled, false);
  next.update({ world: '__proto__' });
  assert.equal(next.state.peek().terrainView.fullRadius, 16);
  next.resetTerrain('device');
  assert.equal(next.state.peek().terrainView.fullRadius, 16);
  assert.equal(next.state.peek().terrainView.onlineRadius, 20);
});

test('new query distances take precedence over legacy values and session edits never overwrite the saved profile', () => {
  const storage = memory(JSON.stringify({ world: 'one', viewDistance: 7, lodDistance: 13 }));
  const old = createSettingsStore('?viewDistance=6&lodDistance=5', storage);
  assert.equal(old.state.peek().terrainView.onlineRadius, 11);
  const store = createSettingsStore(
    '?viewDistance=6&lodDistance=5&fullRadius=10&onlineRadius=31&horizonRadius=200&distantTerrain=1&fogMode=custom&airFogNear=-8&airFogFar=40&edgeFogEnabled=false',
    storage,
  );
  const view = store.state.peek().terrainView;
  assert.deepEqual(
    [view.fullRadius, view.onlineRadius, view.horizonRadius, view.distantTerrain, view.fogMode],
    [10, 31, 200, true, 'custom'],
  );
  assert.deepEqual(view.airFog, { enabled: true, near: -8, far: 40 });
  assert.equal(view.edgeFog.enabled, false);
  store.updateTerrain({ fullRadius: 15, fogMode: 'distant' });
  assert.equal(store.state.peek().terrainView.fullRadius, 15);
  store.persist(true);
  const saved = createSettingsStore('', storage).state.peek().terrainView;
  assert.deepEqual(
    [saved.fullRadius, saved.onlineRadius, saved.fogMode, saved.distantTerrain],
    [7, 20, 'vanilla', false],
  );
});

test('link edits follow the active world and dimension and reset back to the original link', () => {
  const storage = memory('{}');
  const store = createSettingsStore('?world=one&fogMode=custom&airFogNear=-4&onlineRadius=24', storage);
  const view = () => store.state.peek().terrainView;
  const original = { ...view() };
  store.updateTerrain({ airFog: { enabled: false, near: 20, far: 50 }, onlineRadius: 30, horizonRadius: 80 });
  const edited = { ...view() };
  assert.equal(store.terrainControls().hasSessionEdits, true);
  store.persist(true);
  const reload = createSettingsStore('?world=one', storage);
  assert.deepEqual(reload.state.peek().terrainView.airFog, { enabled: true, near: 0, far: 1024 });
  assert.equal(reload.state.peek().terrainView.onlineRadius, 20);
  assert.equal(reload.state.peek().terrainView.horizonRadius, 80);
  store.update({ dimension: 'minecraft:the_nether' });
  assert.deepEqual(view(), original);
  store.updateTerrain({ onlineRadius: 15 });
  store.update({ world: 'two', dimension: 'minecraft:overworld' });
  assert.deepEqual(view(), original);
  store.update({ world: 'one' });
  assert.deepEqual(view(), edited);
  store.resetTerrain();
  assert.deepEqual(view(), original);
  assert.equal(store.terrainControls().hasSessionEdits, false);
  store.update({ dimension: 'minecraft:the_nether' });
  assert.equal(view().onlineRadius, 15);
});

test('superseded legacy parameters do not silently disable modern horizon defaults', () => {
  const store = createSettingsStore('?viewDistance=4&lodDistance=7&fullRadius=10&onlineRadius=22', null);
  store.setTopMapAvailable(true);
  const view = store.state.peek().terrainView;
  assert.deepEqual([view.fullRadius, view.onlineRadius, view.distantTerrain, view.fogMode], [10, 22, true, 'distant']);
  const mixed = createSettingsStore('?viewDistance=4&lodDistance=7&fullRadius=10', null);
  assert.equal(mixed.state.peek().terrainView.onlineRadius, 17);
  const storage = memory('{}');
  const saved = createSettingsStore('', storage);
  saved.updateTerrain({ fullRadius: 2, onlineRadius: 160 }, 'device');
  saved.persist(true);
  const legacy = createSettingsStore('?viewDistance=32', storage);
  assert.equal(legacy.state.peek().terrainView.onlineRadius, 160);
});

test('legacy device updates never copy the active dimension or URL distances into device defaults', () => {
  const storage = memory('{}');
  const store = createSettingsStore('?fullRadius=17', storage);
  store.updateTerrain({ onlineRadius: 42 });
  store.update({ lodDistance: 5 });
  store.persist(true);
  const reload = createSettingsStore('', storage);
  assert.equal(reload.state.peek().terrainView.onlineRadius, 42);
  reload.update({ world: 'other' });
  assert.equal(reload.state.peek().terrainView.onlineRadius, 13);
});

test('mobile graphics reset restores the device profile and preserves dimension-specific choices', () => {
  const storage = memory('{}');
  const store = createSettingsStore('', storage, true);
  store.update({ world: 'one', schedulerPreset: 'medium', frameRate: '60' });
  store.updateTerrain({ onlineRadius: 32, fogMode: 'custom', distantTerrain: true }, 'device');
  store.updateTerrain({ fullRadius: 9 });
  store.resetGraphics();
  store.persist(true);
  const next = createSettingsStore('', storage, true);
  const { frameRate, schedulerPreset, terrainView } = next.state.peek();
  assert.deepEqual([frameRate, schedulerPreset], ['30', 'low']);
  assert.deepEqual(
    [terrainView.fullRadius, terrainView.onlineRadius, terrainView.fogMode, terrainView.distantTerrain],
    [9, 12, 'vanilla', false],
  );
  next.update({ world: 'two' });
  assert.equal(next.state.peek().terrainView.fullRadius, 4);
});

test('invalid saved bands and missing worlds cannot poison view settings', () => {
  const store = createSettingsStore(
    '?onlineRadius=-1&airFogNear=NaN&horizonRadius=Infinity&edgeFogNear=4097&edgeFogFar=-15',
    memory(
      JSON.stringify({
        terrainView: {
          version: 1,
          defaults: { fullRadius: 17, airFog: { enabled: true, near: '0', far: null }, fogMode: 'bad' },
        },
      }),
    ),
  );
  store.update({ world: '', dimension: 'example:unknown' });
  const view = store.state.peek().terrainView;
  assert.deepEqual([view.fullRadius, view.onlineRadius, view.horizonRadius, view.fogMode], [17, 17, 96, 'vanilla']);
  assert.deepEqual(view.airFog, { enabled: true, near: 0, far: 1024 });
  assert.deepEqual(view.edgeFog, { enabled: true, near: 4095, far: 4096 });
});

test('mobile defaults ignore old desktop values and URL overrides leave both saved profiles intact', () => {
  const storage = memory(
    JSON.stringify({ world: 'old', viewDistance: 8, lodDistance: 12, schedulerPreset: 'medium', alwaysFast: true }),
  );
  const mobile = createSettingsStore('', storage, true);
  const first = mobile.state.peek();
  assert.deepEqual(
    [
      first.viewDistance,
      first.lodDistance,
      first.schedulerPreset,
      first.frameRate,
      first.idleThrottle,
      first.renderScale,
    ],
    [4, 8, 'low', '30', true, 'auto'],
  );
  assert.equal(first.alwaysFast, true);
  mobile.update({ viewDistance: 5, renderScale: '0.75', frameRate: '60' });
  mobile.persist(true);
  const desktop = createSettingsStore('', storage);
  assert.equal(desktop.state.peek().viewDistance, 8);
  assert.equal(desktop.state.peek().frameRate, 'native');
  assert.equal(desktop.state.peek().idleThrottle, false);
  desktop.update({ viewDistance: 11, world: 'new' });
  desktop.persist(true);
  const shared = createSettingsStore('?viewDistance=7&renderScale=1.25&frameRate=bad', storage, true);
  assert.equal(shared.state.peek().viewDistance, 7);
  assert.equal(shared.state.peek().renderScale, '1.25');
  assert.equal(shared.state.peek().frameRate, '30');
  shared.persist(true);
  const saved = createSettingsStore('', storage, true).state.peek();
  assert.equal(saved.world, 'new');
  assert.equal(saved.viewDistance, 5);
  assert.equal(saved.renderScale, '0.75');
  assert.equal(saved.frameRate, '60');
  assert.equal(createSettingsStore('', storage).state.peek().viewDistance, 11);
});

test('settings tolerate malformed storage and clamp invalid numeric and enum state', () => {
  for (const raw of ['null', '[]', '42', '{bad']) {
    const store = createSettingsStore(
      '?viewDistance=999&lodDistance=-1&fastMoveMultiplier=Infinity&viewMode=unknown',
      memory(raw),
    );
    assert.equal(store.state.value.viewDistance, 32);
    assert.equal(store.state.value.lodDistance, 0);
    assert.equal(store.state.value.fastMoveMultiplier, 4);
    assert.equal(store.state.value.viewMode, 'perspective');
    store.persist(true);
  }
  const unavailable = {
    getItem: () => {
      throw new Error('blocked');
    },
    setItem: () => {
      throw new Error('blocked');
    },
  };
  createSettingsStore('', unavailable).persist(false);
});

test('hands-free acceleration is opt-in and persists independently of speed', () => {
  const storage = memory('{}');
  const store = createSettingsStore('', storage);
  assert.equal(store.state.value.alwaysFast, false);
  store.update({ alwaysFast: true, fastMoveMultiplier: 3 });
  store.persist(true);
  const next = createSettingsStore('', storage);
  assert.equal(next.state.value.alwaysFast, true);
  assert.equal(next.state.value.fastMoveMultiplier, 3);
});

test('downloaded resource storage defaults on independently of mesh retention and respects session overrides', () => {
  const storage = memory(JSON.stringify({ idbCacheEnabled: false }));
  const store = createSettingsStore('', storage);
  assert.equal(store.state.value.resourceCacheEnabled, true);
  store.update({ resourceCacheEnabled: false, idbCacheEnabled: true });
  store.persist(true);
  const session = createSettingsStore('?resourceCacheEnabled=1', storage);
  assert.equal(session.state.value.resourceCacheEnabled, true);
  session.persist(true);
  const next = createSettingsStore('', storage);
  assert.equal(next.state.value.resourceCacheEnabled, false);
  assert.equal(next.state.value.idbCacheEnabled, true);
});

test('query settings remain local and clip edits restore independently across dimension changes', () => {
  const storage = memory(
    JSON.stringify({
      world: 'saved',
      viewDistance: 12,
      topClipRanges: { 'minecraft:the_nether': { minY: -32, maxY: 64 } },
    }),
  );
  const store = createSettingsStore('?world=shared&viewDistance=4', storage);
  assert.equal(store.state.value.world, 'shared');
  store.update({ viewDistance: 8, topClipRange: { minY: 32, maxY: 160 } });
  store.persist(true);
  assert.equal(JSON.parse(storage.getItem(SETTINGS_STORAGE_KEY)).viewDistance, 12);
  assert.equal(JSON.parse(storage.getItem(SETTINGS_STORAGE_KEY)).world, 'saved');
  store.update({ dimension: 'minecraft:the_nether' });
  assert.deepEqual(store.state.value.topClipRange, { minY: -32, maxY: 64 });
  store.persist(true);
  store.update({ dimension: 'minecraft:overworld' });
  assert.deepEqual(store.state.value.topClipRange, { minY: 32, maxY: 160 });
  assert.deepEqual(
    createSettingsStore('?dimension=minecraft:overworld&topClipMaxY=80', storage).state.value.topClipRange,
    { minY: 16, maxY: 80 },
  );
});
