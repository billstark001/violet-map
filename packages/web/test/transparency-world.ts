import type { MeshBuffers, RenderLayer } from '@violet-renderer/data/mesh';
import init, { ColumnRenderer } from '@violet-renderer/wasm';
import type { AssetBundle, BlockInfo, Direction } from '@violet-map/core/assets';

await init();

const names = ['stone', 'red_glass', 'blue_glass', 'water'] as const;

/** One uncompressed Java terrain section. Indices are four bits each, low
 * nibble first within a big-endian NBT long. The first column also carries
 * the rotated glass panel as a registered entity. */
function columnNbt(cx: number, cz: number, blocks: Uint8Array): Uint8Array {
  const bytes: number[] = [];
  const int = (n: number) => bytes.push(n >>> 24, n >>> 16, n >>> 8, n);
  const text = (s: string) => {
    const encoded = new TextEncoder().encode(s);
    bytes.push(encoded.length >>> 8, encoded.length, ...encoded);
  };
  const tag = (type: number, name: string) => {
    bytes.push(type);
    text(name);
  };
  tag(10, '');
  tag(3, 'xPos');
  int(cx);
  tag(3, 'zPos');
  int(cz);
  tag(9, 'sections');
  bytes.push(10);
  int(1);
  tag(1, 'Y');
  bytes.push(0);
  tag(10, 'block_states');
  tag(9, 'palette');
  bytes.push(10);
  int(names.length + 1);
  for (const id of ['minecraft:air', ...names.map((name) => `test:${name}`)]) {
    tag(8, 'Name');
    text(id);
    if (id === 'test:water') {
      tag(10, 'Properties');
      tag(8, 'level');
      text('0');
      bytes.push(0);
    }
    bytes.push(0);
  }
  tag(12, 'data');
  int(blocks.length / 16);
  for (let i = 0; i < blocks.length; i += 16) {
    for (let j = i + 14; j >= i; j -= 2) bytes.push(blocks[j] | (blocks[j + 1] << 4));
  }
  bytes.push(0); // block_states
  tag(7, 'SkyLight');
  int(2048);
  bytes.push(...new Uint8Array(2048).fill(255));
  bytes.push(0); // section
  if (cx === 0 && cz === 0) {
    tag(9, 'Entities');
    bytes.push(10);
    int(1);
    tag(8, 'id');
    text('test:panel');
    tag(9, 'Pos');
    bytes.push(6);
    int(3);
    const pos = new DataView(new ArrayBuffer(24));
    [14, 5, 14].forEach((v, i) => pos.setFloat64(i * 8, v));
    bytes.push(...new Uint8Array(pos.buffer), 0);
  }
  bytes.push(0); // root
  return new Uint8Array(bytes);
}

export interface Batch {
  layer: RenderLayer;
  mesh: MeshBuffers;
  origin: [number, number, number];
}

// First four sprites belong to the NBT fixture. The white sprites provide
// half, zero, full and near-zero alpha for the geometric reference cases.
export const atlas = {
  width: 8,
  height: 1,
  pixels: new Uint8Array([
    180, 180, 180, 255, 255, 40, 40, 128, 40, 80, 255, 128, 40, 130, 255, 120, 255, 255, 255, 128, 255, 255, 255, 0,
    255, 255, 255, 255, 255, 255, 255, 1,
  ]),
  table: new Float32Array(4),
};

/** Four actual meshed sections, including a shared boundary through glass and water. */
export function createTransparencyWorld() {
  const batches: Batch[] = [];
  const bundle: AssetBundle = {
    blockstates: {},
    models: {},
    renderers: {
      entities: {
        'test:panel': { model: 'test:blue_glass', layer: 'translucent', scale: [4, 4, 0.2], rotationY: 45 },
      },
    },
  };
  const slots: Record<string, { u0: number; v0: number; u1: number; v1: number }> = {};
  const infos: Record<string, BlockInfo> = {};
  names.forEach((name, index) => {
    const id = `test:${name}`;
    bundle.blockstates[id] = { variants: { '': { model: id } } };
    bundle.models[id] = {
      textures: { all: id },
      elements: [
        {
          from: [0, 0, 0],
          to: [16, 16, 16],
          faces: Object.fromEntries(
            (['down', 'up', 'north', 'south', 'west', 'east'] as Direction[]).map((dir) => [
              dir,
              { texture: '#all', cullface: dir },
            ]),
          ),
        },
      ],
    };
    slots[id] = { u0: index / atlas.width, v0: 0, u1: (index + 1) / atlas.width, v1: 1 };
    infos[id] = {
      layer: index === 0 ? 'opaque' : 'translucent',
      occludes: index === 0,
      cullSameBlock: true,
      emit: 0,
      filter: 0,
      tint: 'none',
      ...(name === 'water' ? { fluid: { texture: id, tint: 'none' } } : {}),
    };
  });
  const columns = Array.from({ length: 4 }, (_, i) => ({
    cx: i >> 1,
    cz: i & 1,
    key: `test|overworld|${i >> 1},${i & 1}`,
    blocks: new Uint8Array(4096),
  }));
  let blockCount = 0;
  const put = (x: number, y: number, z: number, name: (typeof names)[number]) => {
    const blocks = columns[(x >> 4) * 2 + (z >> 4)].blocks;
    const i = (y << 8) | ((z & 15) << 4) | (x & 15);
    if (blocks[i] === 0) blockCount++;
    blocks[i] = names.indexOf(name) + 1;
  };
  for (let x = 0; x < 32; x++) for (let z = 0; z < 32; z++) put(x, 0, z, 'stone');
  for (let x = 4; x < 28; x++)
    for (let y = 1; y < 10; y++) {
      put(x, y, 9, 'red_glass');
      put(x, y, 17, 'blue_glass');
    }
  for (let x = 10; x < 23; x++) for (let z = 10; z < 23; z++) for (let y = 1; y < 4; y++) put(x, y, z, 'water');
  const resources = {
    bundle,
    blockInfo: infos,
    atlasIndex: slots,
    biomes: {},
    avgColors: {},
    textureAnimationIds: {},
    textureHasAlpha: Object.fromEntries(names.map((name, i) => [`test:${name}`, i !== 0])),
  };
  const empty = new Uint8Array();
  const renderer = new ColumnRenderer(JSON.stringify(resources), empty, empty);
  let triangles = 0;
  try {
    // Load all four neighbors before meshing either side of a shared boundary.
    for (const { key, cx, cz, blocks } of columns) {
      renderer.put(key, cx, cz, true, false, columnNbt(cx, cz, blocks), empty);
    }
    for (const { key, cx, cz } of columns) {
      const [section] = renderer.mesh(key);
      if (section?.sy !== 0) throw new Error(`Missing terrain section in ${key}`);
      if (cx === 0 && cz === 0 && !section.layers.specialTranslucent) throw new Error('Missing registered glass panel');
      for (const [layer, mesh] of Object.entries(section.layers)) {
        batches.push({ layer: layer as RenderLayer, mesh, origin: [cx * 16, 0, cz * 16] });
        triangles += mesh.indices.length / 3;
      }
    }
  } finally {
    renderer.free();
  }
  return { batches, blocks: blockCount, chunks: columns.length, triangles };
}
