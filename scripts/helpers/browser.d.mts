export function chromiumExecutablePath(): string | undefined;
export function launchTestBrowser(options?: {
  webgpu?: boolean;
  timeout?: number;
}): Promise<import('playwright').Browser>;
