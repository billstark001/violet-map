import { randomUUID } from 'node:crypto';
import fs from 'node:fs/promises';
import path from 'node:path';

// Resolve existing parents, including junctions, before creating any staging files.
export async function directory(name: string): Promise<string> {
  try {
    return await fs.realpath(name);
  } catch (error) {
    const parent = path.dirname(name);
    if ((error as NodeJS.ErrnoException).code !== 'ENOENT' || parent === name) throw error;
    return path.join(await directory(parent), path.basename(name));
  }
}

function inside(root: string, name: string) {
  const p = path.relative(root, name);
  return !path.isAbsolute(p) && p !== '..' && !p.startsWith('..' + path.sep);
}

export function disjoint(a: string, b: string) {
  if (inside(a, b) || inside(b, a)) throw new Error('save, export, state and publication directories must not overlap');
}

export async function installSnapshot(staging: string, dest: string, prior: boolean, file: string, index: unknown) {
  const pending = file + '.' + randomUUID();
  const backup = staging + '.prior';
  await fs.writeFile(pending, JSON.stringify(index), { flag: 'wx' });
  try {
    if (prior) await fs.rename(dest, backup);
    try {
      await fs.rename(staging, dest);
      try {
        await fs.rename(pending, file);
      } catch (error) {
        await fs.rename(dest, staging);
        throw error;
      }
    } catch (error) {
      if (prior) await fs.rename(backup, dest);
      throw error;
    }
    if (prior) await fs.rm(backup, { recursive: true });
  } finally {
    await fs.rm(pending, { force: true });
  }
}
