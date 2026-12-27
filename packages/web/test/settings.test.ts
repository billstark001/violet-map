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
