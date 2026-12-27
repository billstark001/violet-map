import { type PerspectiveCamera, OrthographicCamera, type ActiveCamera, Vector3 } from './camera';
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
function handleMovementKey(e: KeyboardEvent, keys: Set<string>, supported: ReadonlySet<string>): void {
  if (e.type === 'keyup') {
    keys.delete(e.code);
    // macOS may omit the other key releases while Command is held.
    if (e.code === 'MetaLeft' || e.code === 'MetaRight') keys.clear();
    return;
  }
  if (e.defaultPrevented || e.isComposing || !supported.has(e.code) || isInteractiveTarget(e.target)) return;
  e.preventDefault();
  keys.add(e.code);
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

/** Pointer lock can report an isolated jump on just one axis. Require a
 * second, comparable sample for a sudden >45° turn, preserving both samples
 * on a fast sweep. Never replay a suspect movement after a pause. */
class LookAxis {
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

/** Pointer-lock flight with WASD, Space/Shift and Control/R acceleration. Call
 * update with elapsed seconds; dispose disables movement and releases the lock. */
export class FlyControls {
  private keys = new Set<string>();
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
  private readonly lookX = new LookAxis();
  private readonly lookY = new LookAxis();
  private resetLook = () => {
    this.lookX.reset();
    this.lookY.reset();
  };
  private onMouseMove = (e: MouseEvent) => {
    if (!this.enabled) return;
    if (document.pointerLockElement !== this.dom) return;
    this.lookX.add(e.movementX, e.timeStamp);
    this.lookY.add(e.movementY, e.timeStamp);
  };
  private onKey = (e: KeyboardEvent) => {
    if (!this.enabled) return;
    handleMovementKey(e, this.keys, FLY_KEYS);
  };
  private onClick = () => {
    if (!this.enabled) return;
    focusViewport(this.dom);
    try {
      void this.dom.requestPointerLock?.()?.catch(() => {});
    } catch {
      // Sandboxed or unsupported browsers can deny pointer lock synchronously.
    }
  };
  private onBlur = () => {
    this.resetLook();
    this.keys.clear();
    if (!this.inertiaEnabled) this.velocity.set(0, 0, 0);
  };

  constructor(
    private dom: HTMLElement,
    private camera: ActiveCamera,
    initial?: Pick<FlyView, 'yaw' | 'pitch'>,
  ) {
    if (initial) this.setAngles(initial.yaw, initial.pitch);
    else this.syncFromCamera();
    dom.addEventListener('click', this.onClick);
    document.addEventListener('pointerlockchange', this.resetLook);
    document.addEventListener('mousemove', this.onMouseMove);
    document.addEventListener('keydown', this.onKey, { capture: true, passive: false });
    document.addEventListener('keyup', this.onKey, true);
    window.addEventListener('blur', this.onBlur);
  }

  update(dt: number) {
    if (!this.enabled) return;
    // Clamp once per frame so cancelling deltas at a pitch stop don't drift.
    const pitch = clampFlyPitch(this.pitch - this.lookY.take());
    this.yaw = normalizeFlyYaw(this.yaw - this.lookX.take() * yawSensitivity((this.pitch + pitch) / 2));
    this.pitch = pitch;
    this.camera.rotation.set(this.pitch, this.yaw, 0);
    const multiplier = FAST_MOVEMENT_KEYS.some((key) => this.keys.has(key)) ? this.fastMultiplier : 1;
    const speed = this.baseSpeed * multiplier;
    this.forward.set(-Math.sin(this.yaw), 0, -Math.cos(this.yaw));
    this.right.set(-this.forward.z, 0, this.forward.x);
    this.move.set(0, 0, 0);
    if (this.keys.has('KeyW')) this.move.add(this.forward);
    if (this.keys.has('KeyS')) this.move.sub(this.forward);
    if (this.keys.has('KeyD')) this.move.add(this.right);
    if (this.keys.has('KeyA')) this.move.sub(this.right);
    if (this.keys.has('Space')) this.move.y += 1;
    if (this.keys.has('ShiftLeft') || this.keys.has('ShiftRight')) this.move.y -= 1;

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

  setFastMultiplier(value: number) {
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
    document.removeEventListener('mousemove', this.onMouseMove);
    document.removeEventListener('keydown', this.onKey, true);
    document.removeEventListener('keyup', this.onKey, true);
    window.removeEventListener('blur', this.onBlur);
  }
}

/** Top-down pan/zoom for orthographic and perspective cameras. Drag ownership
 * ends on pointer loss, blur, disable or dispose; update receives seconds. */
export class TopDownControls {
  private keys = new Set<string>();
  private enabled = true;
  private baseSpeed = 96;
  private fastMultiplier = 4;
  private dragging = false;
  private capturedPointerId: number | null = null;
  private readonly move = new Vector3();
  private readonly onKey = (e: KeyboardEvent) => {
    if (!this.enabled) return;
    handleMovementKey(e, this.keys, TOP_KEYS);
  };
  private readonly onWheel = (e: WheelEvent) => {
    if (!this.enabled) return;
    e.preventDefault();
    const factor = Math.exp(-e.deltaY * 0.0015);
    if (this.camera instanceof OrthographicCamera) {
      this.camera.zoom = Math.max(0.05, Math.min(32, this.camera.zoom * factor));
    } else {
      this.camera.position.y = Math.max(32, Math.min(4096, this.camera.position.y / factor));
    }
  };
  private readonly onPointerDown = (e: PointerEvent) => {
    if (!this.enabled) return;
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
  private readonly onLostPointer = () => this.releasePointer();
  private readonly onBlur = () => {
    this.keys.clear();
    this.releasePointer();
  };

  constructor(
    private dom: HTMLElement,
    private camera: TopDownCamera,
    initial?: Partial<TopView>,
  ) {
    this.lockTopDown();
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
    dom.addEventListener('wheel', this.onWheel, { passive: false });
    dom.addEventListener('pointerdown', this.onPointerDown);
    dom.addEventListener('pointermove', this.onPointerMove);
    dom.addEventListener('pointerup', this.onPointerUp);
    dom.addEventListener('pointercancel', this.onPointerUp);
    dom.addEventListener('lostpointercapture', this.onLostPointer);
    window.addEventListener('blur', this.onBlur);
  }

  update(dt: number) {
    if (!this.enabled) return;
    this.lockTopDown();
    const multiplier = FAST_MOVEMENT_KEYS.some((key) => this.keys.has(key)) ? this.fastMultiplier : 1;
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
    this.camera.position.set(x, y, z);
    this.lockTopDown();
  }

  setFastMultiplier(value: number) {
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
    this.dom.removeEventListener('wheel', this.onWheel);
    this.dom.removeEventListener('pointerdown', this.onPointerDown);
    this.dom.removeEventListener('pointermove', this.onPointerMove);
    this.dom.removeEventListener('pointerup', this.onPointerUp);
    this.dom.removeEventListener('pointercancel', this.onPointerUp);
    this.dom.removeEventListener('lostpointercapture', this.onLostPointer);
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
