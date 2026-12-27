import assert from 'node:assert/strict';
import { test } from 'node:test';
import 'fake-indexeddb/auto';
import { canonicalJson, parseResourceViewHead } from '@violet-map/core/resources';
import { buildRenderKey } from '../src/resources/renderKey.js';
import { clearMeshCache, getCachedMesh, putCachedMesh, setMeshCacheEnabled } from '../src/resources/meshCache.js';

const head = {
  schemaVersion: 1,
  mode: 'server',
  generation: 1,
  viewId: 'view',
  sourceScope: 'scope',
  renderRoot: 'a'.repeat(64),
};

test('persistent meshes follow the render root across session and publication changes', async (t) => {
  setMeshCacheEnabled(true);
  await clearMeshCache();
  t.after(() => clearMeshCache());
  const renderKey = buildRenderKey(parseResourceViewHead(head).renderRoot);
  assert.equal(renderKey, 'mesh-v22-render-root:' + head.renderRoot);
  const nextSession = parseResourceViewHead({ ...head, viewId: 'another', generation: 2 });
  assert.equal(buildRenderKey(nextSession.renderRoot), renderKey);
  assert.throws(() => parseResourceViewHead({ ...head, renderRoot: 'bad' }));
  const parts = {
    world: 'world',
    dimension: 'overworld',
    renderKey,
    cx: 0,
    cz: 0,
    contentKey: 'same-nbt',
    step: 1 as const,
  };
  await putCachedMesh(
    { ...parts, renderKey: 'mesh-v21-render-root:' + head.renderRoot },
    { mode: 'full', sections: [] },
  );
  assert.equal(await getCachedMesh(parts), undefined, 'old geometry cannot outlive renderer changes at the same root');
  await putCachedMesh(parts, { mode: 'full', sections: [] });
  assert.deepEqual(await getCachedMesh(parts), { mode: 'full', sections: [] });
  const changed = parseResourceViewHead({ ...head, renderRoot: 'b'.repeat(64) });
  const nextKey = buildRenderKey(changed.renderRoot);
  assert.notEqual(nextKey, renderKey);
  assert.equal(await getCachedMesh({ ...parts, renderKey: nextKey }), undefined);
});

test('canonical resource documents ignore property order and reject accessors and non-JSON values', () => {
  assert.equal(canonicalJson({ models: {}, blockstates: {} }), canonicalJson({ blockstates: {}, models: {} }));
  let invoked = false;
  const bundle = Object.defineProperty({}, 'models', {
    enumerable: true,
    get() {
      invoked = true;
      return {};
    },
  });
  assert.throws(() => canonicalJson(bundle), /accessors/);
  assert.equal(invoked, false);
  assert.throws(() => canonicalJson({ invalid: undefined }), /finite JSON/);
});
