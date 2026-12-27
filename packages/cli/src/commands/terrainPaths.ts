import { realpath } from 'node:fs/promises';
import path from 'node:path';

// Resolve existing parents, including junctions, before creating any staging files.
export async function directory(name: string): Promise<string> {
  try {
    return await realpath(name);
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
