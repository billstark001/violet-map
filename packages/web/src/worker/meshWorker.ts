import type { MeshBuffers, SectionMesh } from '@violet-renderer/data/mesh';
import init, { ColumnRenderer } from '@violet-renderer/wasm';
import { meshByteLength } from '../view/meshBuffers';
import type { WorkerRequest, WorkerResponse } from './protocol';

const worker = self as unknown as DedicatedWorkerGlobalScope;
let renderer: ColumnRenderer;
const empty = new Uint8Array();

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

function sendMesh(response: Extract<WorkerResponse, { type: 'meshResult' | 'lodResult' }>, started: number) {
  const buffers: Transferable[] = [];
  let bytes = 0;
  function add(mesh: MeshBuffers) {
    bytes += meshByteLength(mesh);
    for (const data of [
      mesh.positions,
      mesh.colors,
      mesh.lights,
      mesh.indices,
      mesh.uvs,
      mesh.atlasRects,
      mesh.animations,
    ])
      if (data) buffers.push(data.buffer);
  }
  if (response.type === 'meshResult') {
    for (const section of response.sections) for (const layer of Object.values(section.layers)) add(layer);
  } else if (response.mesh) add(response.mesh);
  response.profile = {
    meshBytes: bytes,
    meshMs: performance.now() - started,
    storedColumns: renderer.len(),
    sectionCount: response.type === 'meshResult' ? response.sections.length : undefined,
    missingInput: !renderer.has(response.key) || undefined,
  };
  worker.postMessage(response, buffers);
}

function handle({ data: msg }: MessageEvent<WorkerRequest>) {
  switch (msg.type) {
    case 'init': {
      const { grassColormap, foliageColormap, assets } = msg;
      renderer?.free();
      renderer = new ColumnRenderer(assets, grassColormap ?? empty, foliageColormap ?? empty);
      break;
    }
    case 'drop':
      renderer.drop_column(msg.key);
      break;
    case 'chunk': {
      const { key, contentDigest, cx, cz, dimension, chunk, entities } = msg;
      const started = performance.now();
      try {
        const { surfaceY, biome, climate, estimatedColumnBytes } = JSON.parse(
          renderer.put(
            key,
            cx,
            cz,
            dimension.hasSkyLight,
            dimension.cardinalLight === 'nether',
            new Uint8Array(chunk),
            entities ? new Uint8Array(entities) : empty,
            msg.includeClimate,
          ),
        );
        worker.postMessage({
          type: 'chunkReady',
          key,
          contentDigest,
          surfaceY,
          biome,
          climate,
          profile: {
            chunkBytes: chunk.byteLength + (entities?.byteLength ?? 0),
            parseMs: performance.now() - started,
            storedColumns: renderer.len(),
            estimatedColumnBytes,
          },
        } satisfies WorkerResponse);
      } catch (error) {
        worker.postMessage({ type: 'chunkError', key, contentDigest, error: message(error) } satisfies WorkerResponse);
      }
      break;
    }
    case 'mesh':
    case 'lod': {
      const { key, version } = msg;
      const started = performance.now();
      try {
        if (msg.type === 'mesh') {
          const sections: SectionMesh[] = renderer.mesh(key);
          sendMesh({ type: 'meshResult', key, version, sections }, started);
        } else {
          sendMesh({ type: 'lodResult', key, version, step: msg.step, mesh: renderer.lod(key, msg.step) }, started);
        }
      } catch (error) {
        worker.postMessage({
          type: 'meshError',
          key,
          version,
          kind: msg.type === 'mesh' ? 'full' : 'lod',
          error: message(error),
        } satisfies WorkerResponse);
      }
      break;
    }
  }
}

// A module worker can receive its init message while the WASM file is in flight.
const pending: MessageEvent<WorkerRequest>[] = [];

worker.onmessage = (event) => pending.push(event);

await init();

worker.onmessage = handle;

for (const event of pending) handle(event);

pending.length = 0;
