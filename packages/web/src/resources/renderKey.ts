// ResourceEngine computes this digest from the model bundle, game data,
// default atlas and both colormaps. Use the verified view's identity verbatim
// instead of walking the entire decoded model tree again in the browser.
const MESH_CACHE_SCHEMA = 'mesh-v21-render-root';

export function buildRenderKey(renderRoot: string): string {
  return `${MESH_CACHE_SCHEMA}:${renderRoot}`;
}
