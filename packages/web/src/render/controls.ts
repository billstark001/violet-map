import { type PerspectiveCamera, OrthographicCamera, type ActiveCamera, Vector3 } from './camera';
import { TouchGestures, type Pinch } from './touchGestures';
import { FAST_MOVEMENT_KEYS, FLY_MOVEMENT_KEYS, TOP_MOVEMENT_KEYS } from '../view/navigationKeys';

export interface FlyView {
  x: number;
  y: number;
  z: number;
  yaw: number;
  pitch: number;
}

export interface TopView {
  x: number;
  y: number;
  z: number;
  zoom: number;
}

export type TopDownCamera = PerspectiveCamera | OrthographicCamera;

const FLY_KEYS = new Set<string>(FLY_MOVEMENT_KEYS);
const TOP_KEYS = new Set<string>(TOP_MOVEMENT_KEYS);
const FLY_PITCH_LIMIT = Math.PI / 2 - 0.01;
const FULL_YAW_PITCH = (80 * Math.PI) / 180;
const RADIANS_PER_PIXEL = 0.0025;

function isInteractiveTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  for (let element: HTMLElement | null = target; element; element = element.parentElement) {
    if (
      ['INPUT', 'TEXTAREA', 'SELECT', 'BUTTON', 'A', 'SUMMARY'].includes(element.tagName) ||
      element.isContentEditable
    )
      return true;
  }
  return false;
}

/** Consume only camera keys, preserving editing shortcuts and clearing releases
 * even when focus moved into an input while the key was held. */
function handleMovementKey(
  e: KeyboardEvent,
  keys: Set<string>,
  supported: ReadonlySet<string>,
  canvas: HTMLElement,
): void {
  // Prefer physical keys across layouts. Some keyboards deliver a usable
  // letter but no physical code. Apply the same mapping on release.
  let code = e.code;
  if (!code || code === 'Unidentified') {
    if (/^[wasdr]$/i.test(e.key)) code = 'Key' + e.key.toUpperCase();
    else if (e.key === ' ') code = 'Space';
    else code = e.key;
  }
  if (e.type === 'keyup') {
    keys.delete(code);
    // macOS may omit the other key releases while Command is held.
    if (code === 'MetaLeft' || code === 'MetaRight' || code === 'Meta') keys.clear();
    return;
  }
  if (e.defaultPrevented || !supported.has(code) || isInteractiveTarget(e.target)) return;
  // An IME can flag one key in a chord as composing on a non-editable
  // canvas. Only accept physical navigation there when the map owns input.
  if (
    e.isComposing &&
    !(e.target === canvas && (document.activeElement === canvas || document.pointerLockElement === canvas))
  )
    return;
  e.preventDefault();
  keys.add(code);
}

function focusViewport(dom: HTMLElement): void {
  if (dom.tabIndex < 0) dom.tabIndex = -1;
  dom.focus({ preventScroll: true });
}

export function normalizeFlyYaw(yaw: number): number {
  if (!Number.isFinite(yaw)) return 0;
  const twoPi = Math.PI * 2;
  return ((((yaw + Math.PI) % twoPi) + twoPi) % twoPi) - Math.PI;
}

export function clampFlyPitch(pitch: number): number {
  return Math.max(-FLY_PITCH_LIMIT, Math.min(FLY_PITCH_LIMIT, Number.isFinite(pitch) ? pitch : 0));
}

/** Near vertical, world yaw mostly spins the image around the sight line.
 * Ease down to 10% at either stop while keeping heading controllable. */
function yawSensitivity(pitch: number): number {
  if (Math.abs(pitch) <= FULL_YAW_PITCH) return 1;
  const t = (Math.abs(pitch) - FULL_YAW_PITCH) / (FLY_PITCH_LIMIT - FULL_YAW_PITCH);
  return 1 - 0.9 * t * t * (3 - 2 * t);
}

/** Preserve a sustained fast horizontal sweep across the yaw wrap. */
class YawInput {
  private previous = 0;
  private previousTime = 0;
  private pending = false;
  private movement = 0;

  add(pixels: number, time: number) {
    const delta = pixels * RADIANS_PER_PIXEL;
    if (!Number.isFinite(delta) || Math.abs(delta) > 2 * Math.PI) {
      this.previous = 0;
      this.pending = false;
      return;
    }
    const ratio = this.previous ? delta / this.previous : 0;
    const elapsed = time - this.previousTime;
    const continuing = elapsed >= 0 && elapsed <= 50 && ratio >= 0.5 && ratio <= 2;
    if (this.pending && continuing) this.movement += this.previous;
    this.pending = !continuing && Math.abs(delta) > Math.PI / 4;
    if (!this.pending) this.movement += delta;
    this.previous = delta;
    this.previousTime = time;
  }

  take(): number {
    const movement = this.movement;
    this.movement = 0;
    return movement;
  }

  reset() {
    this.previous = 0;
    this.pending = false;
    this.movement = 0;
  }
}

/** A vertical jump while sweeping sideways can be much smaller than a
 * full turn. Reject a short burst independently of X. Never replay it when
 * vertical movement resumes, since that can snap directly to a pitch stop. */
class PitchInput {
  private horizontalUntil = -Infinity;
  private previousTime = -Infinity;
  private run = 0;
  private movement = 0;
  rejected = 0;
  limited = 0;
  peakPixels = 0;

  add(x: number, y: number, time: number) {
    if (!Number.isFinite(y) || Math.abs(y) > (Math.PI * 2) / RADIANS_PER_PIXEL) {
      this.rejected++;
      this.run = 0;
      return;
    }
    const size = Math.abs(y);
    this.peakPixels = Math.max(this.peakPixels, size);
    if (time < this.previousTime || time - this.previousTime > 50) this.run = 0;
    this.previousTime = time;
    if (size > 32) {
      const direction = Math.sign(y);
      this.run = Math.sign(this.run) === direction ? this.run + direction : direction;
      if (Math.abs(this.run) < 3 && (time <= this.horizontalUntil || size * RADIANS_PER_PIXEL > Math.PI / 4)) {
        this.rejected++;
        return;
      }
      this.horizontalUntil = -Infinity;
    } else {
      this.run = 0;
      if (Number.isFinite(x) && Math.abs(x) >= Math.max(2, 2 * size)) this.horizontalUntil = time + 65;
    }
    this.movement += y * RADIANS_PER_PIXEL;
  }

  take(dt: number) {
    // Do not feed a backlog into subsequent frames after a long frame.
    const limit = Math.min(Math.PI / 8, Math.max(Math.PI / 18, dt * 5 * Math.PI));
    const value = Math.max(-limit, Math.min(limit, this.movement));
    if (value !== this.movement) this.limited++;
    this.movement = 0;
    return value;
  }

  reset() {
    this.horizontalUntil = this.previousTime = -Infinity;
    this.run = this.movement = 0;
  }
}

/** Pointer-lock or touch flight with WASD, Space/Shift and Control/R acceleration. Call
 * update with elapsed seconds; dispose disables movement and releases the lock. */
export class FlyControls {
  private alwaysFast = false;
  private keys = new Set<string>();
  private readonly touchKeys = new Set<string>();
  private readonly touch: TouchGestures;
  private enabled = true;
  private yaw = 0;
  private pitch = 0;
  private baseSpeed = 12;
  private fastMultiplier = 4;
  inertiaEnabled = false;
  velocity = new Vector3();
  acceleration = 48;
  damping = 4.5;
  private readonly forward = new Vector3();
  private readonly right = new Vector3();
  private readonly move = new Vector3();
  private readonly lookX = new YawInput();
  private readonly lookY = new PitchInput();
  private readonly movementEvent = typeof window.PointerEvent === 'function' ? 'pointermove' : 'mousemove';
  private lockMode: 'idle' | 'raw-requested' | 'standard' | 'denied' = 'idle';
  private samples = 0;
  private resetLook = () => {
    this.lookX.reset();
    this.lookY.reset();
  };
  private onMouseMove = (e: MouseEvent) => {
    if (!this.enabled) return;
    if (document.pointerLockElement !== this.dom) return;
    const pointer = e as PointerEvent;
    if (pointer.pointerType && pointer.pointerType !== 'mouse') return;
    const events = pointer.getCoalescedEvents?.();
    if (events?.length) for (const sample of events) this.addLookSample(sample);
    else this.addLookSample(e);
  };
  private addLookSample(e: MouseEvent) {
    this.samples++;
    this.lookX.add(e.movementX, e.timeStamp);
    this.lookY.add(e.movementX, e.movementY, e.timeStamp);
  }
  inputDiagnostics() {
    return {
      lockMode: this.lockMode,
      source: this.movementEvent,
      samples: this.samples,
      peakVerticalPixels: this.lookY.peakPixels,
      rejectedVerticalSamples: this.lookY.rejected,
      limitedPitchFrames: this.lookY.limited,
    };
  }
  private onKey = (e: KeyboardEvent) => {
    if (!this.enabled) return;
    handleMovementKey(e, this.keys, FLY_KEYS, this.dom);
  };
  private onClick = async (e: MouseEvent) => {
    if (!this.enabled || this.touch.isTouchClick(e)) return;
    focusViewport(this.dom);
    if (document.pointerLockElement === this.dom || !this.dom.requestPointerLock) return;
    try {
      this.lockMode = 'raw-requested';
      await this.dom.requestPointerLock({ unadjustedMovement: true });
    } catch (error) {
      if (
        !(error instanceof DOMException && error.name === 'NotSupportedError') ||
        !this.enabled ||
        document.pointerLockElement
      ) {
        this.lockMode = 'denied';
        return;
      }
      try {
        this.lockMode = 'standard';
        await this.dom.requestPointerLock();
      } catch {
        this.lockMode = 'denied';
      }
    }
    if (!this.enabled && document.pointerLockElement === this.dom) document.exitPointerLock();
  };
  private onBlur = () => {
    this.resetLook();
    this.keys.clear();
    this.touchKeys.clear();
    this.touch.reset();
    this.velocity.set(0, 0, 0);
  };
  private onTouchMove = (dx: number, dy: number, pinch?: Pinch) => {
    // Screen-relative travel uses CSS coordinates, independently of render
    // resolution. Touch deltas are absolute-position differences and don't
    // need the filters for raw mouse movement spikes.
    const span = Math.max(320, Math.min(this.dom.clientWidth, this.dom.clientHeight));
    if (!pinch) {
      const sensitivity = (0.75 * Math.PI) / span;
      const pitch = clampFlyPitch(this.pitch - dy * sensitivity);
      this.yaw = normalizeFlyYaw(this.yaw - dx * sensitivity * yawSensitivity((pitch + this.pitch) / 2));
      this.pitch = pitch;
      this.camera.rotation.set(pitch, this.yaw, 0);
      return;
    }
    // Move the scene with the pair's midpoint. A doubling of the span
    // advances one second of normal flight along the current sight line.
    const right = (-dx * this.baseSpeed) / span;
    const up = (dy * this.baseSpeed) / span;
    const forward = Math.log2(pinch.factor) * this.baseSpeed;
    const { position } = this.camera;
    const sy = Math.sin(this.yaw),
      cy = Math.cos(this.yaw);
    const sp = Math.sin(this.pitch),
      cp = Math.cos(this.pitch);
    const back = up * sp - forward * cp;
    position.x += right * cy + back * sy;
    position.y += up * cp + forward * sp;
    position.z += -right * sy + back * cy;
  };

  constructor(
    private dom: HTMLElement,
    private camera: ActiveCamera,
    initial?: Pick<FlyView, 'yaw' | 'pitch'>,
  ) {
    if (initial) this.setAngles(initial.yaw, initial.pitch);
    else this.syncFromCamera();
    this.touch = new TouchGestures(dom, this.onTouchMove);
    dom.addEventListener('click', this.onClick);
    document.addEventListener('pointerlockchange', this.resetLook);
    document.addEventListener(this.movementEvent, this.onMouseMove);
    document.addEventListener('keydown', this.onKey, { capture: true, passive: false });
    document.addEventListener('keyup', this.onKey, true);
    document.addEventListener('visibilitychange', this.onBlur);
    window.addEventListener('blur', this.onBlur);
  }

  /** Independent sources allow a physical key and its touch button to be
   * held at the same time and released in either order. */
  setTouchKey(code: string, down: boolean) {
    if (!this.enabled || !FLY_KEYS.has(code)) return;
    if (down) this.touchKeys.add(code);
    else this.touchKeys.delete(code);
  }

  isInteracting() {
    return this.keys.size > 0 || this.touchKeys.size > 0 || this.touch.active || this.velocity.lengthSq() > 0;
  }

  private held(code: string) {
    return this.keys.has(code) || (this.touchKeys.size > 0 && this.touchKeys.has(code));
  }

  update(dt: number) {
    if (!this.enabled) return;
    // Clamp once per frame so cancelling deltas at a pitch stop don't drift.
    const pitch = clampFlyPitch(this.pitch - this.lookY.take(dt));
    this.yaw = normalizeFlyYaw(this.yaw - this.lookX.take() * yawSensitivity((this.pitch + pitch) / 2));
    this.pitch = pitch;
    this.camera.rotation.set(this.pitch, this.yaw, 0);
    const multiplier = this.alwaysFast || FAST_MOVEMENT_KEYS.some((key) => this.held(key)) ? this.fastMultiplier : 1;
    const speed = this.baseSpeed * multiplier;
    this.forward.set(-Math.sin(this.yaw), 0, -Math.cos(this.yaw));
    this.right.set(-this.forward.z, 0, this.forward.x);
    this.move.set(0, 0, 0);
    if (this.held('KeyW') || this.held('ArrowUp')) this.move.add(this.forward);
    if (this.held('KeyS') || this.held('ArrowDown')) this.move.sub(this.forward);
    if (this.held('KeyD') || this.held('ArrowRight')) this.move.add(this.right);
    if (this.held('KeyA') || this.held('ArrowLeft')) this.move.sub(this.right);
    if (this.held('Space')) this.move.y += 1;
    if (this.held('ShiftLeft') || this.held('ShiftRight')) this.move.y -= 1;

    if (!this.inertiaEnabled) {
      this.velocity.set(0, 0, 0);
      if (this.move.lengthSq() > 0) this.camera.position.addScaledVector(this.move.normalize(), speed * dt);
      return;
    }

    if (this.move.lengthSq() > 0) {
      this.velocity.addScaledVector(this.move.normalize(), this.acceleration * multiplier * dt);
      if (this.velocity.length() > speed) this.velocity.setLength(speed);
    } else {
      this.velocity.multiplyScalar(Math.exp(-this.damping * dt));
      if (this.velocity.lengthSq() < 1e-4) this.velocity.set(0, 0, 0);
    }
    this.camera.position.addScaledVector(this.velocity, dt);
  }

  setAngles(yaw: number, pitch: number) {
    this.resetLook();
    this.yaw = normalizeFlyYaw(yaw);
    this.pitch = clampFlyPitch(pitch);
    this.camera.rotation.set(this.pitch, this.yaw, 0);
  }

  setPosition(x: number, y: number, z: number) {
    this.camera.position.set(x, y, z);
    this.velocity.set(0, 0, 0);
  }

  setFastMultiplier(value: number, alwaysFast = false) {
    this.alwaysFast = alwaysFast;
    this.fastMultiplier = Math.max(1, Math.min(16, Number.isFinite(value) ? value : 4));
  }

  setInertiaEnabled(value: boolean) {
    this.inertiaEnabled = value;
    if (!value) this.velocity.set(0, 0, 0);
  }

  setEnabled(value: boolean) {
    if (this.enabled === value) return;
    this.enabled = value;
    this.resetLook();
    this.keys.clear();
    this.touchKeys.clear();
    this.touch.setEnabled(value);
    this.velocity.set(0, 0, 0);
    if (!value && document.pointerLockElement === this.dom) document.exitPointerLock();
  }

  syncFromCamera() {
    this.setAngles(this.camera.rotation.y, this.camera.rotation.x);
  }

  getView(): FlyView {
    return {
      x: this.camera.position.x,
      y: this.camera.position.y,
      z: this.camera.position.z,
      yaw: this.yaw,
      pitch: this.pitch,
    };
  }

  dispose() {
    this.setEnabled(false);
    this.dom.removeEventListener('click', this.onClick);
    document.removeEventListener('pointerlockchange', this.resetLook);
    document.removeEventListener(this.movementEvent, this.onMouseMove);
    document.removeEventListener('keydown', this.onKey, true);
    document.removeEventListener('keyup', this.onKey, true);
    document.removeEventListener('visibilitychange', this.onBlur);
    window.removeEventListener('blur', this.onBlur);
  }
}

/** Top-down pan/zoom for orthographic and perspective cameras. Drag ownership
 * ends on pointer loss, blur, disable or dispose; update receives seconds. */
export class TopDownControls {
  private alwaysFast = false;
  private keys = new Set<string>();
  private readonly touch: TouchGestures;
  private enabled = true;
  private baseSpeed = 96;
  private fastMultiplier = 4;
  private dragging = false;
  private capturedPointerId: number | null = null;
  private pinchTarget?: number;
  private readonly move = new Vector3();
  private readonly onKey = (e: KeyboardEvent) => {
    if (!this.enabled) return;
    handleMovementKey(e, this.keys, TOP_KEYS, this.dom);
  };
  private readonly onWheel = (e: WheelEvent) => {
    if (!this.enabled) return;
    e.preventDefault();
    this.pinchTarget = undefined;
    this.zoom(Math.exp(-e.deltaY * 0.0015));
  };
  private zoom(factor: number, previous?: number) {
    if (this.camera instanceof OrthographicCamera) {
      const zoom = (previous ?? this.camera.zoom) * factor;
      this.camera.zoom = Math.max(0.05, Math.min(32, zoom));
      return zoom;
    }
    const height = (previous ?? this.camera.position.y) / factor;
    this.camera.position.y = Math.max(32, Math.min(4096, height));
    return height;
  }
  private onTouchMove = (dx: number, dy: number, pinch?: Pinch) => {
    const before = this.worldPerPixel();
    const { position } = this.camera;
    position.x -= dx * before;
    position.z -= dy * before;
    if (!pinch) return;
    // A pan arrives one finger at a time. Preserve the unclamped span change
    // until the second finger catches up, or a pan at the limit becomes a zoom.
    this.pinchTarget = this.zoom(pinch.factor, pinch.first ? undefined : this.pinchTarget);
    // Match the map point under the moving midpoint, using the actual
    // clamped zoom change rather than the requested scale.
    const change = before - this.worldPerPixel();
    if (!change) return;
    const rect = this.dom.getBoundingClientRect();
    position.x += (pinch.x - rect.left - rect.width / 2) * change;
    position.z += (pinch.y - rect.top - rect.height / 2) * change;
  };
  private readonly onPointerDown = (e: PointerEvent) => {
    if (!this.enabled || e.pointerType === 'touch') return;
    if (isInteractiveTarget(e.target) || e.button !== 0) return;
    focusViewport(this.dom);
    this.dragging = true;
    this.dom.setPointerCapture(e.pointerId);
    this.capturedPointerId = e.pointerId;
  };
  private readonly onPointerMove = (e: PointerEvent) => {
    if (!this.enabled || !this.dragging || e.pointerId !== this.capturedPointerId) return;
    const worldPerPixel = this.worldPerPixel();
    this.camera.position.x -= e.movementX * worldPerPixel;
    this.camera.position.z -= e.movementY * worldPerPixel;
  };
  private readonly onPointerUp = (e: PointerEvent) => {
    if (e.pointerId === this.capturedPointerId) this.releasePointer();
  };
  private readonly onBlur = () => {
    this.keys.clear();
    this.touch.reset();
    this.releasePointer();
  };

  constructor(
    private dom: HTMLElement,
    private camera: TopDownCamera,
    initial?: Partial<TopView>,
  ) {
    this.lockTopDown();
    this.touch = new TouchGestures(dom, this.onTouchMove);
    if (initial) {
      this.camera.position.set(
        Number.isFinite(initial.x) ? initial.x! : this.camera.position.x,
        Number.isFinite(initial.y) ? initial.y! : this.camera.position.y,
        Number.isFinite(initial.z) ? initial.z! : this.camera.position.z,
      );
      if (this.camera instanceof OrthographicCamera) {
        this.camera.zoom = Math.max(
          0.05,
          Math.min(32, Number.isFinite(initial.zoom) ? initial.zoom! : this.camera.zoom),
        );
      }
    }
    document.addEventListener('keydown', this.onKey, { capture: true, passive: false });
    document.addEventListener('keyup', this.onKey, true);
    document.addEventListener('visibilitychange', this.onBlur);
    dom.addEventListener('wheel', this.onWheel, { passive: false });
    dom.addEventListener('pointerdown', this.onPointerDown);
    dom.addEventListener('pointermove', this.onPointerMove);
    dom.addEventListener('pointerup', this.onPointerUp);
    dom.addEventListener('pointercancel', this.onPointerUp);
    dom.addEventListener('lostpointercapture', this.onPointerUp);
    window.addEventListener('blur', this.onBlur);
  }

  isInteracting() {
    return this.keys.size > 0 || this.dragging || this.touch.active;
  }

  update(dt: number) {
    if (!this.enabled) return;
    this.lockTopDown();
    const multiplier =
      this.alwaysFast || FAST_MOVEMENT_KEYS.some((key) => this.keys.has(key)) ? this.fastMultiplier : 1;
    this.move.set(0, 0, 0);
    if (this.keys.has('KeyW') || this.keys.has('ArrowUp')) this.move.z -= 1;
    if (this.keys.has('KeyS') || this.keys.has('ArrowDown')) this.move.z += 1;
    if (this.keys.has('KeyD') || this.keys.has('ArrowRight')) this.move.x += 1;
    if (this.keys.has('KeyA') || this.keys.has('ArrowLeft')) this.move.x -= 1;
    const scale =
      this.camera instanceof OrthographicCamera
        ? 1 / Math.sqrt(this.camera.zoom)
        : Math.max(0.25, this.camera.position.y / 512);
    if (this.move.lengthSq() > 0)
      this.camera.position.addScaledVector(this.move.normalize(), this.baseSpeed * multiplier * dt * scale);
  }

  setPosition(x: number, y: number, z: number) {
    this.pinchTarget = undefined;
    this.camera.position.set(x, y, z);
    this.lockTopDown();
  }

  setFastMultiplier(value: number, alwaysFast = false) {
    this.alwaysFast = alwaysFast;
    this.fastMultiplier = Math.max(1, Math.min(16, Number.isFinite(value) ? value : 4));
  }

  resize(aspect: number, frustumHeight: number) {
    if (this.camera instanceof OrthographicCamera) {
      this.camera.left = (-frustumHeight * aspect) / 2;
      this.camera.right = (frustumHeight * aspect) / 2;
      this.camera.top = frustumHeight / 2;
      this.camera.bottom = -frustumHeight / 2;
    } else {
      this.camera.aspect = aspect;
    }
  }

  setEnabled(value: boolean) {
    if (this.enabled === value) return;
    this.enabled = value;
    this.keys.clear();
    this.touch.setEnabled(value);
    this.releasePointer();
  }

  syncFromCamera() {
    this.lockTopDown();
  }

  getView(): TopView {
    return {
      x: this.camera.position.x,
      y: this.camera.position.y,
      z: this.camera.position.z,
      zoom: this.camera instanceof OrthographicCamera ? this.camera.zoom : 512 / Math.max(1, this.camera.position.y),
    };
  }

  dispose() {
    this.setEnabled(false);
    document.removeEventListener('keydown', this.onKey, true);
    document.removeEventListener('keyup', this.onKey, true);
    document.removeEventListener('visibilitychange', this.onBlur);
    this.dom.removeEventListener('wheel', this.onWheel);
    this.dom.removeEventListener('pointerdown', this.onPointerDown);
    this.dom.removeEventListener('pointermove', this.onPointerMove);
    this.dom.removeEventListener('pointerup', this.onPointerUp);
    this.dom.removeEventListener('pointercancel', this.onPointerUp);
    this.dom.removeEventListener('lostpointercapture', this.onPointerUp);
    window.removeEventListener('blur', this.onBlur);
  }

  private lockTopDown() {
    this.camera.rotation.set(-Math.PI / 2, 0, 0);
  }

  private releasePointer() {
    this.dragging = false;
    const pointerId = this.capturedPointerId;
    this.capturedPointerId = null;
    if (pointerId !== null && this.dom.hasPointerCapture(pointerId)) this.dom.releasePointerCapture(pointerId);
  }

  private worldPerPixel(): number {
    const height = Math.max(1, this.dom.clientHeight);
    if (this.camera instanceof OrthographicCamera) {
      return (this.camera.top - this.camera.bottom) / this.camera.zoom / height;
    }
    return (2 * Math.max(1, this.camera.position.y) * Math.tan(((this.camera.fov * Math.PI) / 180) * 0.5)) / height;
  }
}
