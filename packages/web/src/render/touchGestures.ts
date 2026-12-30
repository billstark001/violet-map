interface Contact {
  id: number;
  x: number;
  y: number;
}

export interface Pinch {
  /** Current midpoint in CSS client coordinates. */
  x: number;
  y: number;
  factor: number;
  /** First movement of this pair, including handoff to a third finger. */
  first: boolean;
}

// Keep a crossed pair of fingers from producing a singular zoom.
const MIN_SPAN = 24;

/** Only track touches that start on the canvas. A finger on a movement
 * button must not turn a simultaneous one-finger look into a pinch. */
export class TouchGestures {
  private readonly contacts: Contact[] = [];
  private pinching = false;
  private lastDownWasTouch = false;
  constructor(
    private readonly canvas: HTMLElement,
    private readonly move: (dx: number, dy: number, pinch?: Pinch) => void,
  ) {
    this.setEnabled(true);
  }

  get active() {
    return this.contacts.length > 0;
  }

  isTouchClick(e: MouseEvent) {
    // Older click events have no pointerType. A real mouse down supersedes
    // the last touch immediately, without imposing a timeout on hybrid devices.
    const type = (e as PointerEvent).pointerType;
    return type ? type === 'touch' : this.lastDownWasTouch;
  }

  private down = (e: PointerEvent) => {
    this.lastDownWasTouch = e.pointerType === 'touch';
    if (!this.lastDownWasTouch || !Number.isFinite(e.clientX) || !Number.isFinite(e.clientY)) return;
    e.preventDefault();
    this.canvas.setPointerCapture(e.pointerId);
    if (!this.active) {
      if (this.canvas.tabIndex < 0) this.canvas.tabIndex = -1;
      this.canvas.focus({ preventScroll: true });
    }
    this.contacts.push({ id: e.pointerId, x: e.clientX, y: e.clientY });
  };

  private drag = (e: PointerEvent) => {
    if (!this.active || e.pointerType !== 'touch') return;
    const i = this.contacts.findIndex((p) => p.id === e.pointerId);
    if (i < 0 || !Number.isFinite(e.clientX) || !Number.isFinite(e.clientY)) return;
    const p = this.contacts[i];
    const dx = e.clientX - p.x;
    const dy = e.clientY - p.y;
    p.x = e.clientX;
    p.y = e.clientY;
    // Extra contacts stay current for a smooth handoff when a finger lifts.
    if (i > 1 || (!dx && !dy)) return;
    if (this.contacts.length === 1) {
      this.move(dx, dy);
      return;
    }
    const other = this.contacts[1 - i];
    const x = p.x - other.x;
    const y = p.y - other.y;
    const previous = Math.max(MIN_SPAN, Math.hypot(x - dx, y - dy));
    this.move(dx / 2, dy / 2, {
      x: (p.x + other.x) / 2,
      y: (p.y + other.y) / 2,
      factor: Math.max(MIN_SPAN, Math.hypot(x, y)) / previous,
      first: !this.pinching,
    });
    this.pinching = true;
  };

  private up = (e: PointerEvent) => {
    const i = this.contacts.findIndex((p) => p.id === e.pointerId);
    if (i < 0) return;
    this.contacts.splice(i, 1);
    if (i < 2) this.pinching = false;
    if (this.canvas.hasPointerCapture(e.pointerId)) this.canvas.releasePointerCapture(e.pointerId);
  };

  reset = () => {
    this.pinching = false;
    for (const { id } of this.contacts.splice(0)) {
      if (this.canvas.hasPointerCapture(id)) this.canvas.releasePointerCapture(id);
    }
  };

  setEnabled(enabled: boolean) {
    if (enabled) {
      this.canvas.addEventListener('pointerdown', this.down);
      this.canvas.addEventListener('pointermove', this.drag);
      this.canvas.addEventListener('pointerup', this.up);
      this.canvas.addEventListener('pointercancel', this.up);
      this.canvas.addEventListener('lostpointercapture', this.up);
    } else {
      this.reset();
      this.canvas.removeEventListener('pointerdown', this.down);
      this.canvas.removeEventListener('pointermove', this.drag);
      this.canvas.removeEventListener('pointerup', this.up);
      this.canvas.removeEventListener('pointercancel', this.up);
      this.canvas.removeEventListener('lostpointercapture', this.up);
    }
  }
}
