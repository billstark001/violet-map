import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import sharp from 'sharp';

const frames = ['first', 'view', 'patch', 'brush'];
const pixels = 960 * 720;

export async function rgba(png) {
  const { data, info } = await sharp(png).ensureAlpha().raw().toBuffer({ resolveWithObject: true });
  assert.deepEqual([info.width, info.height, info.channels], [960, 720, 4]);
  return data;
}

export function difference(a, b) {
  let changed = 0,
    over1 = 0,
    over8 = 0,
    max = 0,
    absolute = 0,
    squared = 0;
  for (let i = 0; i < a.length; i += 4) {
    let error = 0;
    for (let c = 0; c < 4; c++) {
      const delta = Math.abs(a[i + c] - b[i + c]);
      error = Math.max(error, delta);
      absolute += delta;
      squared += delta * delta;
    }
    if (error > 0) changed++;
    if (error > 1) over1++;
    if (error > 8) over8++;
    max = Math.max(max, error);
  }
  return { pixels, changed, over1, over8, max, mae: absolute / a.length, rmse: Math.sqrt(squared / a.length) };
}

// A one-block edit can cover just a handful of pixels. Compare its footprint separately.
function editOverlap(a, b, key) {
  let left = 0,
    right = 0,
    both = 0;
  for (let i = 0; i < a.first.length; i += 4) {
    const l = a.first.readUInt32LE(i) !== a[key].readUInt32LE(i);
    const r = b.first.readUInt32LE(i) !== b[key].readUInt32LE(i);
    if (l) left++;
    if (r) right++;
    if (l && r) both++;
  }
  const union = left + right - both;
  return { left, right, both, iou: union ? both / union : null };
}

export async function verifyImages(captures, dir) {
  const decoded = {};
  for (const [key, url] of Object.entries(captures)) {
    const png = Buffer.from(url.slice(url.indexOf(',') + 1), 'base64');
    decoded[key] = await rgba(png);
    if (frames.includes(key)) writeFileSync(join(dir, key + '.png'), png);
  }
  return ['patch', 'brush', 'view'].map((mode) => {
    const change = difference(decoded.first, decoded[mode]);
    const rebuild = mode === 'view' ? null : difference(decoded[mode], decoded[mode + 'Full']);
    const undo = difference(decoded.first, decoded[mode + 'Undo']);
    const pass = change.changed > 0 && (!rebuild || rebuild.changed === 0) && undo.changed === 0;
    return { mode, pass, change, rebuild, undo };
  });
}

export async function compareImages(left, right) {
  const a = {},
    b = {},
    errors = {};
  for (const key of frames) {
    a[key] = await rgba(readFileSync(join(left, key + '.png')));
    b[key] = await rgba(readFileSync(join(right, key + '.png')));
    errors[key] = difference(a[key], b[key]);
  }
  return { errors, edits: { patch: editOverlap(a, b, 'patch'), brush: editOverlap(a, b, 'brush') } };
}
