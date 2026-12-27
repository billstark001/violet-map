export const defaultDataUrl = (name: 'biomes.json' | 'dimensions.json' | 'block-overrides.json') =>
  new URL(import.meta.resolve(`@violet-renderer/data/${name}`));
