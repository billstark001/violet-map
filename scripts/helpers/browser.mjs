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

// The hosted runners ship stable Chrome. Some headless shell builds expose
// navigator.gpu without providing an adapter, even with SwiftShader enabled.
export async function launchTestBrowser({ webgpu = false, timeout } = {}) {
  const ci = !!process.env.CI;
  const executablePath = ci ? process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH : chromiumExecutablePath();
  const browser = await chromium.launch({
    headless: true,
    timeout,
    executablePath,
    channel: ci && !executablePath ? 'chrome' : undefined,
    // These flags apply only to isolated test fixtures, never hardware benchmarks.
    args:
      ci && webgpu
        ? [
            '--enable-unsafe-webgpu',
            '--enable-unsafe-swiftshader',
            '--use-angle=swiftshader',
            '--use-webgpu-adapter=swiftshader',
          ]
        : [],
  });
  if (ci) console.log('Browser version', browser.version());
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
