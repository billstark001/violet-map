export const defaultDataUrl = (
  name: 'environment.json' | 'blocks.tsv' | 'biomes.json' | 'dimensions.json' | 'block-overrides.json',
) => new URL(import.meta.resolve(`@violet-renderer/data/${name}`));
