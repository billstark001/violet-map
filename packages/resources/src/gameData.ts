import {
  applyBlockInfoOverrides,
  createBlockInfoMap,
  type BlockInfo,
  type BlockInfoMap,
} from '@violet-map/core/assets';
import minecraftData from 'minecraft-data';

// Java 26.4.1 (DataVersion 5141) keeps the 26.1 block IDs and adds 143.
// Derived from the 26.4.1 vanilla BLOCK registry's default states. Existing
// emission and light dampening values are unchanged. Group the additions by
// solid rendering, canOcclude, light emission and dampening. Client-only
// blockstates such as item_frame are absent from the terrain registry.
function blocks2641(): BlockInfoMap {
  const blocks = createBlockInfoMap(minecraftData('26.1').blocksArray);
  const add = (names: string[], info: Partial<BlockInfo> = {}) => {
    for (const name of names)
      blocks['minecraft:' + name] = { occludes: false, emit: 0, filter: 0, layer: 'cutout', tint: 'none', ...info };
  };
  const masonry = [
    'calcite',
    'polished_calcite',
    'polished_calcite_brick',
    'cinnabar',
    'polished_cinnabar',
    'cinnabar_brick',
    'sulfur',
    'polished_sulfur',
    'sulfur_brick',
    'snow_brick',
    'packed_ice_brick',
  ];
  const colors = [
    'black',
    'blue',
    'brown',
    'cyan',
    'gray',
    'green',
    'light_blue',
    'light_gray',
    'lime',
    'magenta',
    'orange',
    'pink',
    'purple',
    'red',
    'white',
    'yellow',
  ];
  const partial = [...masonry, 'poplar', ...colors.flatMap((color) => [color + '_concrete', color + '_wool'])];
  add(
    [
      ...partial.flatMap((name) => [name + '_slab', name + '_stairs']),
      ...masonry.map((name) => name + '_wall'),
      'poplar_fence',
      'poplar_fence_gate',
      'poplar_shelf',
    ],
    { layer: 'opaque' },
  );
  add(
    [
      'calcite_pillar',
      'chiseled_cinnabar',
      'chiseled_packed_ice',
      'chiseled_soulshale',
      'chiseled_sulfur',
      'cinnabar',
      'cinnabar_bricks',
      'packed_ice_bricks',
      'polished_calcite',
      'polished_calcite_bricks',
      'polished_cinnabar',
      'polished_sulfur',
      'poplar_log',
      'poplar_planks',
      'poplar_wood',
      'potent_sulfur',
      'snow_bricks',
      'stripped_poplar_log',
      'stripped_poplar_wood',
      'sulfur',
      'sulfur_bricks',
    ],
    { occludes: true, filter: 15, layer: 'opaque' },
  );
  add([
    'icicle',
    'poplar_button',
    'poplar_door',
    'poplar_hanging_sign',
    'poplar_pressure_plate',
    'poplar_sapling',
    'poplar_sign',
    'poplar_trapdoor',
    'poplar_wall_hanging_sign',
    'poplar_wall_sign',
    'potted_poplar_sapling',
    'red_shrub',
    'shelf_mushroom',
    'straw_bed',
    'sulfur_spike',
  ]);
  add(['orange_poplar_leaves', 'red_poplar_leaves', 'yellow_poplar_leaves'], { filter: 1 });
  add(['ice_crystal'], { emit: 4 });
  add(['brittle_ice'], { filter: 1, layer: 'translucent', cullSameBlock: true });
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
        const data = minecraftData(options.dataVersion);
        const map = data
          ? createBlockInfoMap(data.blocksArray)
          : options.dataVersion === '26.4.1'
            ? blocks2641()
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
