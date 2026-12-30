/** Each finger owns its original key. Crossing a gap must not start a camera drag
 * or press another key, even when a second finger is still steering the camera. */
export function bindFlightButtons(root: HTMLElement, change: (code: string, down: boolean) => void) {
  const doc = root.ownerDocument;
  const controller = new AbortController();
  const options = { signal: controller.signal };
  const held = new Map<number | string, HTMLButtonElement>();
  function press(id: number | string, button: HTMLButtonElement) {
    held.set(id, button);
    if (button.hasAttribute('data-held')) return;
    button.toggleAttribute('data-held', true);
    change(button.dataset.touchKey!, true);
  }
  function release(id: number | string) {
    const button = held.get(id);
    if (!button) return;
    held.delete(id);
    for (const other of held.values()) if (other === button) return;
    button.toggleAttribute('data-held', false);
    change(button.dataset.touchKey!, false);
  }
  function clear() {
    for (const id of held.keys()) release(id);
  }
  root.querySelectorAll<HTMLButtonElement>('button[data-touch-key]').forEach((button) => {
    button.addEventListener(
      'pointerdown',
      (e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        button.setPointerCapture(e.pointerId);
        press(e.pointerId, button);
      },
      options,
    );
    button.addEventListener('contextmenu', (e) => e.preventDefault(), options);
    button.addEventListener(
      'keydown',
      (e) => {
        if (e.code !== 'Space' && e.code !== 'Enter') return;
        e.preventDefault();
        if (!e.repeat) press(e.code, button);
      },
      options,
    );
    button.addEventListener('keyup', (e) => release(e.code), options);
    button.addEventListener(
      'blur',
      () => {
        release('Space');
        release('Enter');
      },
      options,
    );
  });
  root.addEventListener(
    'pointermove',
    (e) => {
      const button = held.get(e.pointerId);
      if (!button) return;
      const rect = button.getBoundingClientRect();
      if (e.clientX < rect.left || e.clientX >= rect.right || e.clientY < rect.top || e.clientY >= rect.bottom)
        release(e.pointerId);
    },
    options,
  );
  const end = (e: PointerEvent) => release(e.pointerId);
  root.addEventListener('pointerup', end, options);
  root.addEventListener('pointercancel', end, options);
  root.addEventListener('lostpointercapture', end, options);
  doc.addEventListener('visibilitychange', clear, options);
  doc.defaultView?.addEventListener('blur', clear, options);
  return () => {
    controller.abort();
    clear();
  };
}
