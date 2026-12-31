import { existsSync } from 'node:fs';
import path from 'node:path';
import { chromium } from 'playwright';

export function chromiumExecutablePath() {
  if (process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH) return process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  const chrome = {
    darwin: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    win32: process.env.ProgramFiles && path.join(process.env.ProgramFiles, 'Google/Chrome/Application/chrome.exe'),
  }[process.platform];
  return chrome && existsSync(chrome) ? chrome : undefined;
}

// Only isolated CI fixtures use software rendering. On Linux the compositor
// and WebGPU must share a Vulkan implementation for swap-chain image import.
function softwareGpuArgs() {
  const args = ['--enable-unsafe-webgpu', '--enable-unsafe-swiftshader', '--use-webgpu-adapter=swiftshader'];
  if (process.platform === 'linux') {
    // Disabling the Vulkan surface breaks canvas copies and page screenshots.
    args.push('--enable-features=Vulkan', '--use-vulkan=swiftshader', '--use-angle=vulkan');
  } else {
    args.push('--use-angle=swiftshader');
  }
  return args;
}

// Some headless shell builds expose navigator.gpu without providing an adapter.
export async function launchTestBrowser({ webgpu = false, timeout, quiet = false } = {}) {
  const ci = !!process.env.CI;
  const executablePath = ci ? process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH : chromiumExecutablePath();
  const browser = await chromium.launch({
    headless: true,
    timeout,
    executablePath,
    channel: ci && !executablePath ? 'chrome' : undefined,
    args: ci && webgpu ? softwareGpuArgs() : [],
  });
  if (ci && !quiet) console.log('Browser version', browser.version());
  if (ci && webgpu) {
    browser.on('context', (context) => {
      context.on('console', (message) => {
        if (/WebGPU|GPUDevice|GPUBuffer|WGSL|adapter|device lost/i.test(message.text())) console.log(message.text());
      });
      context.on('weberror', (error) => console.error(error.error()));
    });
  }
  return browser;
}
