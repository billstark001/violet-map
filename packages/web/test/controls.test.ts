import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PerspectiveCamera, OrthographicCamera } from '../src/render/camera.js';
import { FlyControls, TopDownControls } from '../src/render/controls.js';

type Handler = (event: any) => void;

class FakeEvents {
  private readonly handlers = new Map<string, Set<Handler>>();

  addEventListener(type: string, handler: Handler) {
    const handlers = this.handlers.get(type) ?? new Set<Handler>();
    handlers.add(handler);
    this.handlers.set(type, handlers);
  }

  removeEventListener(type: string, handler: Handler) {
    this.handlers.get(type)?.delete(handler);
  }

  emit(type: string, event: Record<string, unknown> = {}) {
    const dispatched = {
      type,
      defaultPrevented: false,
      preventDefault() {
        this.defaultPrevented = true;
      },
      ...event,
    };
    for (const handler of this.handlers.get(type) ?? []) handler(dispatched);
    return dispatched;
  }
}

class FakeElement extends FakeEvents {
  isContentEditable = false;
  parentElement: FakeElement | null = null;
  clientWidth = 200;
  clientHeight = 100;
  tabIndex = -1;
  focusCount = 0;
  private readonly captured = new Set<number>();

  constructor(readonly tagName: string) {
    super();
  }

  requestPointerLock() {}
  getBoundingClientRect() {
    return { left: 24, top: 12, width: this.clientWidth, height: this.clientHeight };
  }
  focus() {
    this.focusCount++;
  }
  setPointerCapture(pointerId: number) {
    this.captured.add(pointerId);
  }
  hasPointerCapture(pointerId: number) {
    return this.captured.has(pointerId);
  }
  releasePointerCapture(pointerId: number) {
    this.captured.delete(pointerId);
  }
}

function lockedFlight(pointerEvents = false) {
  const previous = { document: globalThis.document, window: globalThis.window, HTMLElement: globalThis.HTMLElement };
  const canvas = new FakeElement('CANVAS');
  const document = Object.assign(new FakeEvents(), {
    pointerLockElement: canvas as FakeElement | null,
    exitPointerLock() {
      this.pointerLockElement = null;
      this.emit('pointerlockchange');
    },
  });
  const window = new FakeEvents();
  if (pointerEvents) Object.assign(window, { PointerEvent: class {} });
  Object.assign(globalThis, { document, window, HTMLElement: FakeElement });
  const camera = new PerspectiveCamera();
  const fly = new FlyControls(canvas as unknown as HTMLElement, camera);
  let timeStamp = 0;
  const move = (movementX: number, movementY: number, elapsed = 8) => {
    timeStamp += elapsed;
    document.emit('mousemove', { movementX, movementY, timeStamp });
  };
  const dispose = () => {
    fly.dispose();
    Object.assign(globalThis, previous);
  };
  return { fly, camera, move, canvas, document, window, dispose };
}

function touch(canvas: FakeElement, type: string, pointerId: number, clientX = 0, clientY = 0) {
  canvas.emit(type, { pointerType: 'touch', pointerId, clientX, clientY, target: canvas, button: 0 });
}

test('touch fallback leaves mouse pointer lock alone, including synthesized clicks on hybrid devices', (t) => {
  const { fly, camera, canvas, document, dispose } = lockedFlight(true);
  t.after(dispose);
  document.exitPointerLock();
  let locks = 0;
  canvas.requestPointerLock = () => locks++;
  touch(canvas, 'pointerdown', 5, 110, 50);
  assert.ok(fly.isInteracting());
  touch(canvas, 'pointermove', 5, 140, 70);
  fly.update(1 / 60);
  assert.ok(camera.rotation.x < 0 && camera.rotation.y < 0);
  assert.equal(fly.inputDiagnostics().samples, 0);
  touch(canvas, 'pointermove', 5, 140, 1000);
  assert.equal(camera.rotation.x, -Math.PI / 2 + 0.01);
  touch(canvas, 'pointerup', 5);
  assert.equal(fly.isInteracting(), false);
  canvas.emit('click', { pointerType: 'touch' });
  canvas.emit('click');
  assert.equal(locks, 0);
  canvas.emit('pointerdown', { pointerType: 'mouse' });
  canvas.emit('click');
  assert.equal(locks, 1);
});

test('pinching flies along the sight line, two-finger drag pans and contact changes never jump', (t) => {
  const { fly, camera, canvas, document, window, dispose } = lockedFlight(true);
  t.after(dispose);
  document.exitPointerLock();
  fly.setAngles(Math.PI / 4, Math.PI / 6);
  fly.update(0);
  const expected = camera.position.clone().addScaledVector(camera.direction(), 12);
  touch(canvas, 'pointerdown', 1, 100, 50);
  touch(canvas, 'pointerdown', 2, 140, 50);
  touch(canvas, 'pointermove', 1, 80, 50);
  touch(canvas, 'pointermove', 2, 160, 50);
  assert.ok(camera.position.distanceTo(expected) < 1e-10);
  const angle = camera.rotation.clone();
  touch(canvas, 'pointermove', 1, 100, 60);
  touch(canvas, 'pointermove', 2, 180, 60);
  assert.ok(camera.position.x < expected.x && camera.position.y > expected.y);
  const panned = fly.getView();
  touch(canvas, 'pointerdown', 3, 10, 20);
  touch(canvas, 'pointermove', 3, 150, 60);
  touch(canvas, 'pointerup', 1);
  touch(canvas, 'pointercancel', 2);
  touch(canvas, 'pointermove', 3, 150, 60);
  assert.deepEqual(fly.getView(), panned);
  touch(canvas, 'pointermove', 3, 153, 60);
  assert.ok(camera.rotation.y < angle.y && camera.rotation.y > angle.y - 0.1);
  window.emit('blur');
  assert.equal(canvas.hasPointerCapture(3), false);
  assert.equal(fly.isInteracting(), false);
});

test('held touch directions and physical keys release independently, including blur and mode changes', (t) => {
  const { fly, camera, canvas, document, window, dispose } = lockedFlight(true);
  t.after(dispose);
  document.exitPointerLock();
  for (const physicalFirst of [true, false]) {
    fly.setPosition(0, 0, 0);
    fly.setTouchKey('KeyW', true);
    document.emit('keydown', { code: 'KeyW', target: canvas });
    const keyUp = () => document.emit('keyup', { code: 'KeyW', target: canvas });
    const touchUp = () => fly.setTouchKey('KeyW', false);
    (physicalFirst ? keyUp : touchUp)();
    fly.update(1);
    assert.equal(camera.position.z, -12);
    (physicalFirst ? touchUp : keyUp)();
    fly.update(1);
    assert.equal(camera.position.z, -12);
    assert.equal(fly.isInteracting(), false);
  }
  for (const reset of [
    () => window.emit('blur'),
    () => document.emit('visibilitychange'),
    () => fly.setEnabled(false),
  ]) {
    fly.setPosition(0, 0, 0);
    fly.setTouchKey('KeyD', true);
    fly.setTouchKey('Space', true);
    fly.update(1);
    const position = camera.position.clone();
    assert.ok(position.x > 0 && position.y > 0 && Math.abs(position.length() - 12) < 1e-10);
    touch(canvas, 'pointerdown', 10, 100, 20);
    reset();
    fly.setEnabled(true);
    touch(canvas, 'pointermove', 10, 140, 40);
    fly.update(1);
    assert.deepEqual(camera.position, position);
    assert.equal(camera.rotation.x, 0);
    assert.equal(fly.isInteracting(), false);
    assert.equal(canvas.hasPointerCapture(10), false);
  }
});

test('switching away during inertial flight stops motion before the viewer resumes', (t) => {
  const { fly, camera, document, window, dispose } = lockedFlight(true);
  t.after(dispose);
  fly.setInertiaEnabled(true);
  for (const leave of [() => window.emit('blur'), () => document.emit('visibilitychange')]) {
    fly.setTouchKey('KeyW', true);
    fly.update(0.1);
    assert.ok(fly.velocity.lengthSq() > 0);
    const position = camera.position.clone();
    leave();
    assert.equal(fly.isInteracting(), false);
    fly.update(0.1);
    assert.deepEqual(camera.position, position);
  }
});

test('both top views anchor the moving pinch midpoint and resume drag without a jump', (t) => {
  const { fly, canvas, window, dispose } = lockedFlight(true);
  t.after(dispose);
  fly.setEnabled(false);
  const rect = canvas.getBoundingClientRect();
  for (const camera of [new OrthographicCamera(-200, 200, 100, -100), new PerspectiveCamera(90, 2)]) {
    camera.position.set(20, 100, 40);
    const top = new TopDownControls(canvas as unknown as HTMLElement, camera);
    const world = (x: number, y: number) => {
      const units = camera instanceof OrthographicCamera ? 2 / camera.zoom : camera.position.y / 50;
      return [
        camera.position.x + units * (x - rect.left - rect.width / 2),
        camera.position.z + units * (y - rect.top - rect.height / 2),
      ];
    };
    touch(canvas, 'pointerdown', 1, 130, 42);
    touch(canvas, 'pointerdown', 2, 170, 42);
    const anchor = world(150, 42);
    touch(canvas, 'pointermove', 1, 120, 52);
    touch(canvas, 'pointermove', 2, 200, 52);
    assert.ok(world(160, 52).every((v, i) => Math.abs(v - anchor[i]) < 1e-10));
    if (camera instanceof OrthographicCamera) assert.ok(Math.abs(camera.zoom - 2) < 1e-10);
    else assert.ok(Math.abs(camera.position.y - 50) < 1e-10);
    touch(canvas, 'lostpointercapture', 1);
    assert.equal(top.isInteracting(), true);
    const before = top.getView();
    touch(canvas, 'pointermove', 2, 205, 58);
    assert.ok(Math.abs(camera.position.x - before.x + 5) < 1e-10);
    assert.ok(Math.abs(camera.position.z - before.z + 6) < 1e-10);
    window.emit('blur');
    assert.equal(top.isInteracting(), false);
    assert.equal(canvas.hasPointerCapture(2), false);
    touch(canvas, 'pointerdown', 3);
    top.dispose();
    assert.equal(canvas.hasPointerCapture(3), false);
  }
});

test('pinch anchoring survives zoom limits, coincident fingers and loss of visibility', (t) => {
  const { fly, canvas, document, dispose } = lockedFlight(true);
  fly.setEnabled(false);
  const camera = new OrthographicCamera(-200, 200, 100, -100);
  camera.zoom = 30;
  const top = new TopDownControls(canvas as unknown as HTMLElement, camera);
  t.after(() => {
    top.dispose();
    dispose();
  });
  touch(canvas, 'pointerdown', 1, 150, 62);
  touch(canvas, 'pointerdown', 2, 190, 62);
  touch(canvas, 'pointermove', 2, 210, 62);
  assert.equal(camera.zoom, 32);
  // Canvas center X = 124. Pair midpoint moved from 170 to 180.
  assert.ok(Math.abs(camera.position.x + (56 * 2) / 32 - (46 * 2) / 30) < 1e-10);
  touch(canvas, 'pointermove', 2, 150, 62);
  touch(canvas, 'pointermove', 2, 120, 62);
  assert.ok(Object.values(top.getView()).every(Number.isFinite));
  document.emit('visibilitychange');
  assert.equal(top.isInteracting(), false);
  assert.equal(canvas.hasPointerCapture(1) || canvas.hasPointerCapture(2), false);
});

test('a two-finger pan at a zoom limit preserves scale and a replacement finger starts a fresh pinch', (t) => {
  const { fly, canvas, dispose } = lockedFlight(true);
  t.after(dispose);
  fly.setEnabled(false);
  for (const camera of [new OrthographicCamera(-200, 200, 100, -100), new PerspectiveCamera(90, 2)]) {
    camera.zoom = camera instanceof OrthographicCamera ? 32 : 1;
    camera.position.y = 32;
    const top = new TopDownControls(canvas as unknown as HTMLElement, camera);
    const start = top.getView();
    // The browser delivers the left finger first, briefly widening the pair.
    touch(canvas, 'pointerdown', 1, 100, 50);
    touch(canvas, 'pointerdown', 2, 180, 50);
    touch(canvas, 'pointermove', 1, 80, 50);
    touch(canvas, 'pointermove', 2, 160, 50);
    assert.equal(top.getView().zoom, start.zoom);
    assert.ok(Math.abs(camera.position.x - 20 * (camera instanceof OrthographicCamera ? 2 / 32 : 32 / 50)) < 1e-10);
    // A third finger takes over after the current pair has hit the zoom limit.
    touch(canvas, 'pointermove', 1, 40, 50);
    touch(canvas, 'pointerdown', 3, 100, 50);
    touch(canvas, 'pointerup', 1);
    touch(canvas, 'pointermove', 3, 130, 50);
    assert.equal(top.getView().zoom, start.zoom / 2);
    top.dispose();
  }
});

test('flight at either pitch limit resists spin and reverses without drift or stored overshoot', (t) => {
  const { fly, camera, move, dispose } = lockedFlight();
  t.after(dispose);
  const eye = camera.position.set(312.25, 74, -245.5).clone();
  camera.zoom = 2;
  for (const sign of [1, -1]) {
    fly.setAngles(0, 0);
    for (let i = 0; i < 10; i++) {
      move(0, -sign * 100);
      fly.update(1 / 60);
    }
    const limit = sign * (Math.PI / 2 - 0.01);
    assert.equal(camera.rotation.x, limit);
    for (let i = 0; i < 20; i++) {
      move(10, -sign * 3);
      move(10, sign * 3);
      fly.update(1 / 60);
      assert.equal(camera.rotation.x, limit);
      assert.equal(camera.rotation.z, 0);
    }
    assert.ok(Math.abs(camera.rotation.y + 0.1) < 1e-10);
    move(-10, sign * 1250);
    fly.update(1 / 60);
    assert.equal(camera.rotation.x, limit);
    move(0, sign * 20);
    fly.update(1 / 60);
    assert.equal(camera.rotation.x, limit - sign * 0.05);
    assert.deepEqual(camera.position, eye);
    assert.equal(camera.zoom, 2);
  }
});

test('level turns preserve the good axis through pointer spikes and repeated yaw wraps', (t) => {
  const { fly, camera, move, dispose } = lockedFlight();
  t.after(dispose);
  fly.setAngles(Math.PI - 0.01, 0.02);
  for (let i = 0; i < 500; i++) {
    const before = camera.direction();
    move(-20, [0, 700, 0, -700, NaN, Infinity, Number.MAX_VALUE][i % 7]);
    fly.update(1 / 60);
    const after = camera.direction();
    assert.equal(camera.rotation.x, 0.02);
    assert.ok(camera.rotation.y >= -Math.PI && camera.rotation.y < Math.PI);
    const turn = Math.atan2(after.x * before.z - after.z * before.x, after.x * before.x + after.z * before.z);
    assert.ok(Math.abs(turn - 0.05) < 1e-10);
  }
  const yaw = camera.rotation.y;
  move(960, 8);
  fly.update(1 / 60);
  assert.equal(camera.rotation.y, yaw);
  assert.equal(camera.rotation.x, 0);
});

test('fast sweeps keep their full travel and suspect deltas expire on pause, blur, unlock or reset', (t) => {
  const { fly, camera, move, canvas, document, window, dispose } = lockedFlight();
  t.after(dispose);
  move(400, 0);
  fly.update(1 / 60);
  assert.equal(camera.rotation.y, 0);
  move(400, 0);
  fly.update(1 / 60);
  assert.equal(camera.rotation.y, -2);
  for (const reset of [
    () => window.emit('blur'),
    () => {
      document.exitPointerLock();
      move(9, 600);
      document.pointerLockElement = canvas;
      document.emit('pointerlockchange');
    },
    () => fly.setAngles(0, 0),
  ]) {
    fly.setAngles(0, 0);
    move(10, 600);
    reset();
    move(4, 600);
    fly.update(1 / 60);
    assert.equal(camera.rotation.x, 0);
    assert.ok(Math.abs(camera.rotation.y + 0.01) < 1e-10);
    move(0, 600, 150);
    fly.update(1 / 60);
    assert.equal(camera.rotation.x, 0);
  }
});

test('horizontal turns reject smaller vertical jumps and consecutive bursts without replaying pitch', (t) => {
  const { fly, camera, move, dispose } = lockedFlight();
  t.after(dispose);
  for (const sequence of [
    [0, 42, 0],
    [0, 150, 0],
    [0, 300, -320, 0],
    [0, 360, 350, 0],
    [0, 320, 200, 0],
  ]) {
    for (const sign of [1, -1]) {
      fly.setAngles(0, 0.02);
      for (const y of sequence) {
        move(22, sign * y);
        fly.update(1 / 60);
        assert.equal(camera.rotation.x, 0.02);
      }
      assert.ok(Math.abs(camera.rotation.y + 0.055 * sequence.length) < 1e-9);
    }
  }
  assert.equal(fly.inputDiagnostics().rejectedVerticalSamples, 16);
  move(0, 4);
  fly.update(1 / 60);
  assert.equal(camera.rotation.x, 0.01);
  for (let i = 0; i < 8; i++) move(0, -100);
  fly.update(1 / 60);
  const after = camera.rotation.x;
  assert.ok(after > 0.2 && after < 0.3);
  fly.update(1 / 60);
  assert.equal(camera.rotation.x, after, 'no leftover vertical impulse');
});

test('use coalesced pointer samples once, ignoring the aggregate and compatibility mouse event', (t) => {
  const { document, fly, camera, dispose } = lockedFlight(true);
  t.after(dispose);
  const samples = [0, 150, 0, 360, 350, 0, 4].map((movementY, i) => ({ movementX: 20, movementY, timeStamp: 100 + i }));
  document.emit('pointermove', {
    pointerType: 'mouse',
    movementX: 140,
    movementY: 864,
    getCoalescedEvents: () => samples,
  });
  document.emit('mousemove', { movementX: 140, movementY: 864, timeStamp: 107 });
  fly.update(1 / 60);
  assert.ok(Math.abs(camera.rotation.y + 0.35) < 1e-9);
  assert.equal(camera.rotation.x, -0.01);
  assert.equal(fly.inputDiagnostics().samples, 7);
  assert.equal(fly.inputDiagnostics().rejectedVerticalSamples, 3);
});

test('request raw pointer lock with a standard retry only when unsupported', async (t) => {
  const { canvas, document, fly, dispose } = lockedFlight();
  t.after(dispose);
  document.exitPointerLock();
  const attempts: unknown[] = [];
  canvas.requestPointerLock = async (options?: PointerLockOptions) => {
    attempts.push(options);
    if (options) throw new DOMException('unsupported', 'NotSupportedError');
  };
  canvas.emit('click');
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(attempts, [{ unadjustedMovement: true }, undefined]);
  assert.equal(fly.inputDiagnostics().lockMode, 'standard');
  canvas.requestPointerLock = async () => {
    attempts.push('denied');
    throw new DOMException('denied', 'NotAllowedError');
  };
  canvas.emit('click');
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(attempts.length, 3);
  assert.equal(fly.inputDiagnostics().lockMode, 'denied');
});

test('camera controls clear movement keys released over an input', () => {
  const previousDocument = globalThis.document;
  const previousWindow = globalThis.window;
  const previousElement = globalThis.HTMLElement;
  const documentEvents = new FakeEvents();
  const windowEvents = new FakeEvents();
  const canvas = new FakeElement('CANVAS');
  const input = new FakeElement('INPUT');
  Object.assign(globalThis, {
    document: Object.assign(documentEvents, { pointerLockElement: null }),
    window: windowEvents,
    HTMLElement: FakeElement,
  });
  try {
    const flyCamera = new PerspectiveCamera();
    const fly = new FlyControls(canvas as unknown as HTMLElement, flyCamera);
    documentEvents.emit('keydown', { code: 'KeyW', target: canvas });
    fly.update(1);
    const flyZ = flyCamera.position.z;
    assert.notEqual(flyZ, 0);
    documentEvents.emit('keyup', { code: 'KeyW', target: input });
    fly.update(1);
    assert.equal(flyCamera.position.z, flyZ);
    fly.dispose();

    const topCamera = new OrthographicCamera(-1, 1, 1, -1);
    const top = new TopDownControls(canvas as unknown as HTMLElement, topCamera);
    documentEvents.emit('keydown', { code: 'KeyW', target: canvas });
    top.update(1);
    const topZ = topCamera.position.z;
    assert.notEqual(topZ, 0);
    documentEvents.emit('keyup', { code: 'KeyW', target: input });
    top.update(1);
    assert.equal(topCamera.position.z, topZ);

    canvas.emit('pointerdown', { target: canvas, button: 0, pointerId: 3 });
    assert.equal(canvas.hasPointerCapture(3), true);
    windowEvents.emit('blur');
    assert.equal(canvas.hasPointerCapture(3), false);
    top.dispose();
  } finally {
    Object.assign(globalThis, {
      document: previousDocument,
      window: previousWindow,
      HTMLElement: previousElement,
    });
  }
});

test('camera shortcuts prevent browser selection and scrolling without intercepting text editing', () => {
  const previous = { document: globalThis.document, window: globalThis.window, HTMLElement: globalThis.HTMLElement };
  const documentEvents = new FakeEvents();
  const canvas = new FakeElement('CANVAS');
  Object.assign(globalThis, {
    document: Object.assign(documentEvents, { pointerLockElement: null }),
    window: new FakeEvents(),
    HTMLElement: FakeElement,
  });
  try {
    for (const create of [
      () => new FlyControls(canvas as unknown as HTMLElement, new PerspectiveCamera()),
      () => new TopDownControls(canvas as unknown as HTMLElement, new OrthographicCamera()),
    ]) {
      const controls = create();
      try {
        for (const code of ['KeyW', 'KeyA', 'KeyS', 'KeyD']) {
          for (const modifiers of [
            { ctrlKey: true },
            { metaKey: true },
            { altKey: true },
            { ctrlKey: true, shiftKey: true },
            {},
          ]) {
            assert.equal(documentEvents.emit('keydown', { code, target: canvas, ...modifiers }).defaultPrevented, true);
          }
        }
        for (const tag of ['INPUT', 'TEXTAREA', 'SELECT', 'BUTTON', 'A', 'SUMMARY', 'DIV']) {
          const target = new FakeElement(tag);
          if (tag === 'DIV') target.isContentEditable = true;
          for (const modifiers of [{ ctrlKey: true }, { metaKey: true }])
            assert.equal(
              documentEvents.emit('keydown', { code: 'KeyA', target, ...modifiers }).defaultPrevented,
              false,
            );
        }
        assert.equal(
          documentEvents.emit('keydown', { code: 'KeyA', target: canvas, isComposing: true }).defaultPrevented,
          false,
        );
        assert.equal(
          documentEvents.emit('keydown', { code: 'KeyC', target: canvas, ctrlKey: true }).defaultPrevented,
          false,
        );
        controls.setEnabled(false);
        assert.equal(
          documentEvents.emit('keydown', { code: 'KeyA', target: canvas, ctrlKey: true }).defaultPrevented,
          false,
        );
      } finally {
        controls.dispose();
      }
    }
  } finally {
    Object.assign(globalThis, previous);
  }
});

test('control disposal stops held movement, releases locks and tolerates denied pointer lock', async () => {
  const previous = { document: globalThis.document, window: globalThis.window, HTMLElement: globalThis.HTMLElement };
  const events = new FakeEvents();
  const canvas = new FakeElement('CANVAS');
  let unlocked = 0;
  const document = Object.assign(events, {
    pointerLockElement: canvas as FakeElement | null,
    exitPointerLock() {
      unlocked++;
      this.pointerLockElement = null;
    },
  });
  Object.assign(globalThis, { document, window: new FakeEvents(), HTMLElement: FakeElement });
  try {
    const camera = new PerspectiveCamera();
    const fly = new FlyControls(canvas as unknown as HTMLElement, camera);
    canvas.requestPointerLock = () => Promise.reject(new Error('permission denied'));
    canvas.emit('click');
    assert.equal(canvas.focusCount, 1, 'clicking terrain takes focus away from form editing');
    await new Promise((resolve) => setImmediate(resolve));
    events.emit('keydown', { code: 'KeyW', target: canvas });
    fly.update(1);
    const before = camera.position.clone();
    fly.dispose();
    fly.update(1);
    assert.deepEqual(camera.position, before);
    assert.equal(unlocked, 1);
    const topCamera = new OrthographicCamera();
    const top = new TopDownControls(canvas as unknown as HTMLElement, topCamera);
    canvas.emit('pointerdown', { target: canvas, button: 0, pointerId: 7 });
    assert.equal(canvas.focusCount, 2, 'dragging the map takes keyboard focus too');
    canvas.releasePointerCapture(7);
    canvas.emit('lostpointercapture', { pointerId: 7 });
    const origin = topCamera.position.clone();
    canvas.emit('pointermove', { pointerId: 7, movementX: 10, movementY: 10 });
    assert.deepEqual(topCamera.position, origin);
    events.emit('keydown', { code: 'KeyW', target: canvas });
    top.dispose();
    top.update(1);
    assert.deepEqual(topCamera.position, origin);
  } finally {
    Object.assign(globalThis, previous);
  }
});

test('chords preserve both axes and acceleration across input methods, key orders and releases', (t) => {
  const previous = { document: globalThis.document, window: globalThis.window, HTMLElement: globalThis.HTMLElement };
  const events = new FakeEvents();
  const canvas = new FakeElement('CANVAS');
  Object.assign(globalThis, {
    document: Object.assign(events, { pointerLockElement: null, activeElement: canvas }),
    window: new FakeEvents(),
    HTMLElement: FakeElement,
  });
  t.after(() => Object.assign(globalThis, previous));
  for (const mode of ['fly', 'topPerspective', 'topOrthographic']) {
    const camera = mode === 'topOrthographic' ? new OrthographicCamera() : new PerspectiveCamera();
    const controls =
      mode === 'fly'
        ? new FlyControls(canvas as unknown as HTMLElement, camera)
        : new TopDownControls(canvas as unknown as HTMLElement, camera);
    const distance = (mode === 'fly' ? 12 : mode === 'topPerspective' ? 24 : 96) * 4;
    for (const [side, sign] of [
      ['KeyA', -1],
      ['KeyD', 1],
    ] as const) {
      for (const order of [
        ['KeyR', 'KeyW', side],
        ['KeyW', side, 'KeyR'],
        [side, 'KeyR', 'KeyW'],
        ['ArrowUp', sign === 1 ? 'ArrowRight' : 'ArrowLeft'],
      ]) {
        const handsFree = order.length === 2;
        controls.setFastMultiplier(4, handsFree);
        camera.position.set(0, 0, 0);
        for (const code of order) {
          const event = {
            code: code === side ? 'Unidentified' : code,
            key: code.slice(-1).toLowerCase(),
            target: canvas,
            isComposing: code === 'KeyR' || code === 'KeyW',
          };
          events.emit('keydown', event);
          events.emit('keydown', { ...event, repeat: true });
        }
        controls.update(1);
        assert.ok(Math.abs(camera.position.z + distance / Math.SQRT2) < 1e-9, mode + ' forward');
        assert.ok(Math.abs(camera.position.x - (sign * distance) / Math.SQRT2) < 1e-9, mode + ' strafe');
        for (const code of order)
          events.emit('keyup', {
            code: code === side ? '' : code,
            key: code.slice(-1),
            target: new FakeElement('INPUT'),
          });
        const stopped = camera.position.clone();
        controls.update(1);
        assert.deepEqual(camera.position, stopped);
      }
    }
    controls.dispose();
  }
});

test('Ctrl and R accelerate every camera equally; Command release cannot leave movement held', () => {
  const previous = { document: globalThis.document, window: globalThis.window, HTMLElement: globalThis.HTMLElement };
  const events = new FakeEvents();
  const canvas = new FakeElement('CANVAS');
  Object.assign(globalThis, {
    document: Object.assign(events, { pointerLockElement: null }),
    window: new FakeEvents(),
    HTMLElement: FakeElement,
  });
  try {
    for (const mode of ['fly', 'topPerspective', 'topOrthographic']) {
      const camera = mode === 'topOrthographic' ? new OrthographicCamera() : new PerspectiveCamera();
      const controls =
        mode === 'fly'
          ? new FlyControls(canvas as unknown as HTMLElement, camera)
          : new TopDownControls(canvas as unknown as HTMLElement, camera);
      controls.setFastMultiplier(4);
      let baseDistance = 0;
      for (const fast of [null, 'ControlLeft', 'ControlRight', 'KeyR']) {
        camera.position.set(0, 0, 0);
        events.emit('keydown', { code: 'KeyW', target: canvas });
        if (fast) events.emit('keydown', { code: fast, target: canvas });
        controls.update(1);
        const distance = camera.position.length();
        if (fast) assert.equal(distance, baseDistance * 4, `${mode}: ${fast}`);
        else baseDistance = distance;
        events.emit('keyup', { code: 'KeyW', target: canvas });
        if (fast) events.emit('keyup', { code: fast, target: canvas });
      }
      events.emit('keydown', { code: 'KeyW', target: canvas, metaKey: true });
      events.emit('keyup', { code: 'MetaLeft', target: canvas });
      const stopped = camera.position.clone();
      controls.update(1);
      assert.deepEqual(camera.position, stopped);
      controls.dispose();
    }
  } finally {
    Object.assign(globalThis, previous);
  }
});
