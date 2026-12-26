import { existsSync } from 'node:fs';

export function chromiumExecutablePath() {
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  if (process.env.CI) return undefined;
  const chrome = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
  return process.platform === 'darwin' && existsSync(chrome) ? chrome : undefined;
}

// Only isolated, trusted test fixtures may opt in to software WebGPU on
// headless CI hosts. Keep production and hardware benchmarks on browser defaults.
export function webGpuTestArgs() {
  return process.env.CI ? ['--enable-unsafe-webgpu', '--enable-unsafe-swiftshader', '--use-angle=swiftshader'] : [];
}
