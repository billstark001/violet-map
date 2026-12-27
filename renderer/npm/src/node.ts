import { readFile } from 'node:fs/promises';
import { initSync } from '../generated/violet.js';

let ready: Promise<void> | undefined;

export function initNode(): Promise<void> {
  return (ready ??= readFile(new URL('../generated/violet_bg.wasm', import.meta.url)).then((module) => {
    initSync({ module });
  }));
}
