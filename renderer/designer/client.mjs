// Shared JSONL client for the native designer benchmarks. One request at a
// time, so each measurement corresponds to the frame returned by that edit.
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { createInterface } from 'node:readline';

export const CAMERA = { eye: [165, 86, 374], target: [191, 83, 349], fov: 58 };
export const FRAME = { camera: CAMERA, ambient: 0.33, skyDarken: 1.0, encode: false };

export function ms(start) {
  return performance.now() - start;
}

export function digest(png) {
  return createHash('sha256').update(png).digest('hex');
}

export async function ask(editor, command) {
  editor.stdin.write(JSON.stringify(command) + '\n');
  return editor.receive();
}

export async function serve([exe, ...args]) {
  const child = spawn(exe, args, { stdio: ['pipe', 'pipe', 'inherit'], windowsHide: true });
  await once(child, 'spawn');
  const exited = once(child, 'close');
  const reader = createInterface({ input: child.stdout, crlfDelay: Infinity });
  const lines = reader[Symbol.asyncIterator]();
  let writeError;
  child.stdin.on('error', (error) => {
    writeError = error;
    reader.close();
  });
  const editor = {
    stdin: child.stdin,
    async receive() {
      const line = await lines.next();
      if (writeError) throw writeError;
      if (line.done) throw new Error(exe + ' closed its output unexpectedly');
      const data = JSON.parse(line.value);
      if ('error' in data) throw new Error(data.error);
      return data;
    },
  };
  async function close() {
    child.stdin.end();
    const timeout = setTimeout(() => child.kill(), 30_000);
    try {
      const [code, signal] = await exited;
      if (code !== 0) throw new Error(exe + ' exited with ' + (signal ?? code));
    } finally {
      clearTimeout(timeout);
      reader.close();
    }
  }
  try {
    const init = await editor.receive();
    return { editor, init, close };
  } catch (error) {
    await close();
    throw error;
  }
}
