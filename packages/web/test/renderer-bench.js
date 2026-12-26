// Exercise the production Worker, scene, shaders and transparency pipeline together.
import * as THREE from 'three';
import { textureAnimationData } from '../src/atlas';
import { ChunkScene } from '../src/render/chunkScene';
import { createMaterials, createSharedUniforms, createTextureAnimationUniforms } from '../src/render/materials';
import { TransparencyRenderer } from '../src/render/transparency';

THREE.ColorManagement.enabled = false;

export async function run(workerUrl, capture, turns) {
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
  worker.postMessage(init);
  const ready = Promise.all(columns.map(request));
  const renderer = new THREE.WebGLRenderer({ antialias: false, preserveDrawingBuffer: true });
  renderer.setSize(960, 720);
  const oit = new TransparencyRenderer(renderer);
  const gl = renderer.getContext();
  const ext = gl.getExtension('WEBGL_debug_renderer_info');
  const gpu = gl.getParameter(ext ? ext.UNMASKED_RENDERER_WEBGL : gl.RENDERER);
  const scene = new THREE.Scene();
  scene.background = new THREE.Color(0xd5e7f0);
  const camera = new THREE.PerspectiveCamera(pose.fov, 4 / 3, 0.1, 500);
  const shared = createSharedUniforms();
  shared.envFogDensity.value = 0;
  shared.fogNear.value = 500;
  shared.fogFar.value = 700;
  const texture = new THREE.Texture(bitmap);
  texture.magFilter = texture.minFilter = THREE.NearestFilter;
  texture.flipY = texture.generateMipmaps = false;
  texture.needsUpdate = true;
  const display = new ChunkScene(scene, createMaterials(texture, shared, createTextureAnimationUniforms(animation)));
  const pixels = new Uint8Array(960 * 720 * 4);
  function draw(angle) {
    camera.position
      .fromArray(pose.eye)
      .sub(new THREE.Vector3(...pose.target))
      .applyAxisAngle(new THREE.Vector3(0, 1, 0), angle)
      .add(new THREE.Vector3(...pose.target));
    camera.lookAt(...pose.target);
    oit.render(scene, camera);
    gl.readPixels(0, 0, 960, 720, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
    if (gl.getError() !== gl.NO_ERROR) throw Error('WebGL draw failed');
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
  meshes.forEach((mesh, i) => install(columns[i], mesh));
  draw(0);
  const first = performance.now();
  const times = {
    first: first - start,
    load: loaded - start,
    parse: parsed.reduce((n, r) => n + r.profile.parseMs, 0),
    full: meshed - loaded,
    draw: first - meshed,
  };
  const screenshots = [];
  if (capture)
    for (const a of [0, 1.6, 3.1, 4.7]) {
      draw(a);
      screenshots.push(renderer.domElement.toDataURL().split(',')[1]);
    }
  const angles = [],
    edits = [],
    lod = [];
  for (let i = 0; i < turns; i++) {
    const t = performance.now();
    draw(i * 0.7);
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
  renderer.dispose();
  return { gpu, times, angles, edits, lod, checks, meshBytes, visibleBytes: display.meshBytes, screenshots };
}
