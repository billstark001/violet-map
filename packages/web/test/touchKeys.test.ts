import assert from 'node:assert/strict';
import { test } from 'node:test';
import { bindFlightButtons } from '../src/ui/touchKeys.js';

function pad() {
  function button(touchKey: string) {
    let active = false;
    return Object.assign(new EventTarget(), {
      dataset: { touchKey },
      setPointerCapture() {},
      getBoundingClientRect: () => ({ left: 0, top: 0, right: 48, bottom: 48 }),
      hasAttribute: () => active,
      toggleAttribute: (_name: string, value: boolean) => (active = value),
    });
  }
  const forward = button('KeyW');
  const up = button('Space');
  const doc = Object.assign(new EventTarget(), { defaultView: new EventTarget() });
  const root = Object.assign(new EventTarget(), {
    ownerDocument: doc,
    querySelectorAll: () => [forward, up],
  });
  const changes: [string, boolean][] = [];
  const dispose = bindFlightButtons(root as unknown as HTMLElement, (code, down) => changes.push([code, down]));
  function send(target: EventTarget, type: string, pointerId: number, x = 24) {
    target.dispatchEvent(Object.assign(new Event(type), { pointerId, button: 0, clientX: x, clientY: 24 }));
  }
  return { forward, up, root, changes, send, doc, dispose };
}

test('flight buttons support simultaneous fingers and release on exit, cancellation or lost capture', () => {
  const { forward, up, root, changes, send, dispose } = pad();
  send(forward, 'pointerdown', 1);
  send(forward, 'pointerdown', 2);
  send(up, 'pointerdown', 3);
  send(root, 'pointerup', 1);
  send(root, 'pointermove', 2);
  assert.deepEqual(changes, [
    ['KeyW', true],
    ['Space', true],
  ]);
  send(root, 'pointermove', 2, 49);
  send(root, 'lostpointercapture', 2);
  send(root, 'pointercancel', 3);
  send(up, 'pointerdown', 4);
  send(root, 'lostpointercapture', 4);
  assert.deepEqual(changes.slice(2), [
    ['KeyW', false],
    ['Space', false],
    ['Space', true],
    ['Space', false],
  ]);
  dispose();
});

test('flight button state cannot outlive focus, visibility, mode switches or unmount', () => {
  const { forward, up, changes, send, doc, dispose } = pad();
  send(forward, 'pointerdown', 1);
  doc.defaultView.dispatchEvent(new Event('blur'));
  send(up, 'pointerdown', 2);
  doc.dispatchEvent(new Event('visibilitychange'));
  send(forward, 'pointerdown', 3);
  dispose();
  send(forward, 'pointerdown', 4);
  assert.deepEqual(changes, [
    ['KeyW', true],
    ['KeyW', false],
    ['Space', true],
    ['Space', false],
    ['KeyW', true],
    ['KeyW', false],
  ]);
});
