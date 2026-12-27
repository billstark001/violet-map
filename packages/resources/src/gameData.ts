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
async function clientBlocks(): Promise<BlockInfoMap> {
  const blocks: BlockInfoMap = {};
  const rows = (await readFile(defaultDataUrl('blocks.tsv'), 'utf8')).trimEnd().split('\n');
  for (const row of rows.slice(1)) {
    const [id, layer, , , , lighting] = row.split('\t');
    const [emit, filter, flags] = lighting!.split(';', 1)[0]!.split('/').map(Number);
    if (layer !== 'opaque' && layer !== 'cutout' && layer !== 'translucent') throw new Error('invalid block layer');
    blocks['minecraft:' + id] = { occludes: Boolean(flags! & 1), emit: emit!, filter: filter!, layer, tint: 'none' };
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
        const data = options.dataVersion === '26.4.1' ? null : minecraftData(options.dataVersion);
        const map = data
          ? createBlockInfoMap(data.blocksArray)
          : options.dataVersion === '26.4.1'
            ? await clientBlocks()
            : null;
        if (!map) throw new Error(`unsupported minecraft-data version: ${options.dataVersion}`);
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
