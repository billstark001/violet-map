import { profileOptions, type ProfileInput } from './profileMcaInput.js';
import { loadCapability } from '../capabilities.js';

export async function runProfileMca(input: ProfileInput) {
  profileOptions(input);
  await loadCapability('@violet-renderer/wasm/analysis');
  return (await import('./profileMcaImplementation.js')).runProfileMca(input);
}
