// Exercise the production Worker, scene, shaders and transparency pipeline together.
import { PerspectiveCamera } from '../src/render/camera';
import { Display } from '../src/render/display';
import { textureAnimationData } from '../src/atlas';
import { workerInit } from '../src/worker/protocol';
import { ChunkScene } from '../src/render/chunkScene';

export async function run(workerUrl, capture, turns, high, atomic, mipmaps) {
  const { columns, init, camera: pose, origin, size } = await fetch('/input').then((r) => r.json());
  const bitmap = await createImageBitmap(await fetch('/atlas').then((r) => r.blob()), {
    colorSpaceConversion: 'none',
    premultiplyAlpha: 'none',
  });
  const animation = textureAnimationData(init.atlasIndex);
  init.textureAnimationIds = animation.ids;
  for (const col of columns) {
    for (const part of ['chunk', 'entities']) if (col[part]) col[part] = Uint8Array.fromBase64(col[part]).buffer;
  }
  const start = performance.now();
  const worker = new Worker(workerUrl, { type: 'module' });
  const inflight = new Map();
  let fail;
  const failure = new Promise((_, reject) => {
    fail = reject;
  });
  worker.onerror = (e) => fail(new Error(e.message));
  worker.onmessage = ({ data }) => {
    if (data.error) fail(new Error(data.error));
    else inflight.get(data.key)(data);
  };
  function request(data) {
    const result = new Promise((resolve) => inflight.set(data.key, resolve));
    worker.postMessage(data);
    return result;
  }
  const { grassColormap, foliageColormap, ...assets } = init;
  worker.postMessage(workerInit(assets, grassColormap, foliageColormap));
  const ready = Promise.all(columns.map(request));
  const canvas = document.createElement('canvas');
  canvas.width = 960;
  canvas.height = 720;
  const camera = new PerspectiveCamera(pose.fov, 4 / 3, 0.1, 500);
  const atlas = new OffscreenCanvas(bitmap.width, bitmap.height);
  const ctx = atlas.getContext('2d');
  ctx.drawImage(bitmap, 0, 0);
  bitmap.close();
  const pixels = new Uint8Array(ctx.getImageData(0, 0, atlas.width, atlas.height).data.buffer);
  let gpuReady;
  const pending = Display.open(
    canvas,
    { pixels, width: atlas.width, height: atlas.height, table: animation.table },
    { high, atomic, mipmaps },
  ).then((device) => {
    gpuReady = performance.now();
    device.frame.clear = [213 / 255, 231 / 255, 240 / 255];
    device.frame.fogNear = 500;
    device.frame.fogFar = 700;
    return device;
  });
  pending.catch(fail);
  const output = document.createElement('canvas');
  output.width = 960;
  output.height = 720;
  const copy = output.getContext('2d', { willReadFrequently: true });
  let submitted;
  const done = () => {
    submitted = performance.now();
    copy.drawImage(canvas, 0, 0);
    return copy.getImageData(0, 0, 960, 720);
  };
  function draw(angle) {
    const [x, , z] = pose.target,
      dx = pose.eye[0] - x,
      dz = pose.eye[2] - z;
    camera.position.set(
      x + dx * Math.cos(angle) + dz * Math.sin(angle),
      pose.eye[1],
      z + dz * Math.cos(angle) - dx * Math.sin(angle),
    );
    camera.lookAt(...pose.target);
    renderer.draw(camera);
    done();
  }
  function install(col, msg) {
    const sections = msg.sections.filter((s) => s.sy * 16 >= origin[1] && s.sy * 16 < origin[1] + size[1]);
    display.replace({ ...col, surfaceY: 0 }, { mode: 'full', sections }, msg.version, 1);
  }

  const parsed = await Promise.race([ready, failure]);
  const loaded = performance.now();
  const batch = (type, version, step) =>
    Promise.race([Promise.all(columns.map(({ key }) => request({ key, type, version, step }))), failure]);
  const meshes = await batch('mesh', 1);
  const meshed = performance.now();
  const renderer = await pending;
  const gpu = renderer.adapter;
  const display = new ChunkScene(renderer.terrain);
  const installing = performance.now();
  meshes.forEach((mesh, i) => install(columns[i], mesh));
  display.updateVisibility(new Set(columns.map((c) => c.key)));
  const installed = performance.now();
  draw(0);
  const first = performance.now();
  const times = {
    first: first - start,
    load: loaded - start,
    parse: parsed.reduce((n, r) => n + r.profile.parseMs, 0),
    full: meshed - loaded,
    draw: first - meshed,
    install: installed - installing,
    firstSubmit: submitted - installed,
    firstRead: first - submitted,
    init: gpuReady - start,
  };
  const screenshots = [];
  if (capture)
    for (const a of [0, 1.6, 3.1, 4.7]) {
      draw(a);
      screenshots.push(canvas.toDataURL().split(',')[1]);
    }
  const angles = [],
    submit = [],
    edits = [],
    lod = [];
  for (let i = 0; i < turns; i++) {
    const t = performance.now();
    draw(i * 0.7);
    submit.push(submitted - t);
    angles.push(performance.now() - t);
  }
  for (let i = 0; i < 9; i++) {
    const col = columns[(i * 7 + 5) % columns.length];
    const t = performance.now();
    await Promise.race([request(col), failure]);
    const result = await Promise.race([request({ key: col.key, type: 'mesh', version: i + 2 }), failure]);
    install(col, result);
    draw(0);
    edits.push(performance.now() - t);
  }
  for (const step of [2, 4, 8]) {
    const t = performance.now();
    const out = await batch('lod', 20 + step, step);
    if (!out.some((r) => r.mesh)) throw Error('empty LOD');
    lod.push(performance.now() - t);
  }
  const t = performance.now();
  await batch('mesh', 31);
  times.repeat = performance.now() - t;
  const meshBytes = meshes.reduce((n, r) => n + r.profile.meshBytes, 0);
  if (!meshBytes || !display.meshBytes) throw Error('empty terrain');
  // Equivalence checks run after the timed work. Include every byte of each
  // attribute, independent of spare capacity and object insertion order.
  const checks = {};
  if (capture) {
    const digest = async (values) => {
      const parts = [];
      function append(value) {
        if (ArrayBuffer.isView(value)) parts.push(value.constructor.name, String(value.byteLength), value);
        else if (value && typeof value === 'object') {
          for (const key of Object.keys(value).sort())
            if (value[key] !== undefined) {
              parts.push(key);
              append(value[key]);
            }
        } else parts.push(JSON.stringify(value));
      }
      append(values);
      const bytes = await new Blob(parts).arrayBuffer();
      return Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', bytes)), (n) =>
        n.toString(16).padStart(2, '0'),
      ).join('');
    };
    checks.full = await digest(meshes.map((m) => m.sections));
    for (const step of [1, 2, 4, 8])
      checks['lod' + step] = await digest((await batch('lod', 40 + step, step)).map((m) => m.mesh));
  }
  worker.terminate();
  const visibleBytes = display.meshBytes;
  const status = renderer.diagnosticSnapshot();
  display.dispose();
  renderer.dispose();
  return { gpu, times, submit, angles, edits, lod, checks, meshBytes, visibleBytes, status, screenshots };
}
