import { readFile } from 'node:fs/promises';
import { defaultDataUrl } from '@violet-map/core/defaults';
import {
  applyBlockInfoOverrides,
  createBlockInfoMap,
  type BlockInfo,
  type BlockInfoMap,
} from '@violet-map/core/assets';
import minecraftData from 'minecraft-data';

// The Rust mesher evaluates the state rules. Only the base metadata is
// needed to build the resource catalogue and apply named pack overrides.
async function clientBlocks(dataVersion: string): Promise<BlockInfoMap> {
  // Select historical IDs using the requested catalogue. Shared states use
  // the very same rendering queries as the native renderer and WASM.
  const current = dataVersion === '26.4.1';
  const data = current ? null : minecraftData(dataVersion);
  if (!current && !data) throw new Error(`unsupported minecraft-data version: ${dataVersion}`);
  const blocks: BlockInfoMap = data ? createBlockInfoMap(data.blocksArray) : {};
  const rows = (await readFile(defaultDataUrl('blocks.tsv'), 'utf8')).trimEnd().split('\n');
  for (const row of rows.slice(1)) {
    const [id, layer, , , , lighting, , cull, color] = row.split('\t');
    const name = 'minecraft:' + id;
    if (!current && !Object.hasOwn(blocks, name)) continue;
    // Read only the base emit/filter/flags prefix. Shade and any state
    // predicates after it are interpreted by the Rust palette.
    const [emit, filter, flags] = lighting!.split('/', 3).map(Number);
    if (layer !== 'opaque' && layer !== 'cutout' && layer !== 'translucent') throw new Error('invalid block layer');
    const tint = color!.startsWith('#') ? 'none' : color;
    if (
      tint !== 'grass' &&
      tint !== 'foliage' &&
      tint !== 'water' &&
      tint !== 'redstone' &&
      tint !== 'stem' &&
      tint !== 'none'
    )
      throw new Error('invalid client tint');
    const block: BlockInfo = { occludes: Boolean(flags! & 1), emit: emit!, filter: filter!, layer, tint };
    if (color!.startsWith('#')) block.fixedTint = Number.parseInt(color!.slice(1), 16);
    if (cull === '1') block.cullSameBlock = true;
    blocks[name] = block;
  }
  return blocks;
}

/** The selected Minecraft data version is explicit. Unsupported data is a configuration error. */
export function createGameDataSource(options: {
  dataVersion: string;
  readOverrides(): Promise<Record<string, Partial<BlockInfo>>>;
}) {
  let generation = 0;
  let pending: Promise<BlockInfoMap> | undefined;
  return {
    clear() {
      generation++;
      pending = undefined;
    },
    async buildBlockInfo(): Promise<BlockInfoMap> {
      if (pending) return pending;
      const current = generation;
      const build = (async () => {
        const map = await clientBlocks(options.dataVersion);
        applyBlockInfoOverrides(map, await options.readOverrides());
        return map;
      })();
      pending = build;
      try {
        return await build;
      } finally {
        if (current === generation && pending === build) pending = undefined;
      }
    },
  };
}
