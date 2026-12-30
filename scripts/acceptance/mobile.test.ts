import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { test } from 'node:test';
import { serve } from '@hono/node-server';
import type { Page } from 'playwright';
import { createApp } from '../../packages/server/src/app.js';
import { loadServerConfig } from '../../packages/server/src/configuration.js';
import { createServices } from '../../packages/server/src/services.js';
import { launchTestBrowser } from '../helpers/browser.mjs';
import { closeServer, project, serverOrigin, startStaticSite } from './helpers/frontend.js';
import { resourceFixture } from './helpers/resources.js';

type View = Record<'x' | 'y' | 'z' | 'yaw' | 'pitch', number>;

type Point = [number, number];

// Observe the viewer's own camera persistence. This works even when all HUD
// elements are hidden and avoids assuming how many frames a gesture took.
async function camera(page: Page, key: keyof View, sign: 1 | -1, value: number): Promise<View> {
  const result = await page.waitForFunction(
    ({ key, sign, value }) => {
      const view: View | null = JSON.parse(localStorage.getItem('violet-map:view') ?? 'null');
      return view && (view[key] - value) * sign > 0 ? view : null;
    },
    { key, sign, value },
  );
  const view = await result.jsonValue();
  assert.ok(view);
  return view;
}

async function touchInput(page: Page) {
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Emulation.setTouchEmulationEnabled', { enabled: true, maxTouchPoints: 5 });
  // Real Chromium touch events exercise hit testing, pointer capture, native
  // scrolling and compatibility clicks that dispatchEvent would bypass.
  return (type: 'touchStart' | 'touchMove' | 'touchCancel' | 'touchEnd', ...points: Point[]) =>
    cdp.send('Input.dispatchTouchEvent', {
      type,
      touchPoints: points.map(([x, y], id) => ({ id, x, y })),
    });
}

async function button(page: Page, code: string): Promise<Point> {
  const target = page.locator(`button[data-touch-key="${code}"]`);
  await target.waitFor();
  return target.evaluate((element) => {
    const box = element.getBoundingClientRect();
    const x = box.x + box.width / 2;
    const y = box.y + box.height / 2;
    if (!element.contains(document.elementFromPoint(x, y))) throw new Error('Unreachable flight control');
    return [x, y] as Point;
  });
}

async function mobile(page: Page) {
  const touch = await touchInput(page);
  const canvas = page.locator('#viewport canvas');
  const waitForScale = (scale: number) =>
    page.waitForFunction((scale) => {
      const element = document.querySelector<HTMLCanvasElement>('#viewport canvas');
      return element && Math.abs(element.width - window.innerWidth * scale) < 1;
    }, scale);
  const menu = page.locator('[data-panel="left"] button[aria-expanded]');
  const diagnostics = page.locator('[data-panel="right"] button[aria-expanded]');
  const mode = page.locator('#touch-view-mode');
  await mode.waitFor();
  assert.equal(await menu.getAttribute('aria-expanded'), 'false');
  assert.equal(await diagnostics.getAttribute('aria-expanded'), 'false');
  assert.equal(await canvas.evaluate((c) => getComputedStyle(c).touchAction), 'none');
  await waitForScale(1);
  await menu.tap();
  assert.equal(await page.locator('#view-distance').inputValue(), '4');
  assert.equal(await page.locator('#online-radius').inputValue(), '12');
  assert.equal(await page.locator('#distant-terrain').isChecked(), false);
  assert.equal(await page.locator('#fog-mode').inputValue(), 'vanilla');
  assert.equal(await page.locator('[data-touch-key]:visible').count(), 0);
  await page.locator('#panel-tab-settings').tap();
  assert.equal(await page.locator('#scheduler-preset').inputValue(), 'low');
  assert.equal(await page.locator('#frame-rate').inputValue(), '30');
  assert.equal(await page.locator('#idle-throttle').isChecked(), true);
  await page.locator('#render-scale').selectOption('0.75');
  await waitForScale(0.75);
  await diagnostics.tap();
  assert.equal(await menu.getAttribute('aria-expanded'), 'false');
  assert.equal(await diagnostics.getAttribute('aria-expanded'), 'true');
  await page.getByText(/Idle \d+ FPS/).waitFor();
  await menu.tap();
  const pending = page.waitForEvent('download');
  await page.getByRole('button', { name: 'Download snapshot' }).tap();
  const snapshot = JSON.parse(await fs.readFile(await (await pending).path(), 'utf8'));
  assert.equal(snapshot.frames.mobile, true);
  assert.equal(snapshot.frames.settings.renderScale, '0.75');
  assert.equal(snapshot.frames.budget.meshWorkers, 1);
  assert.ok(snapshot.frames.resting.samples > 0);
  assert.ok(snapshot.frames.active.samples > 0);
  assert.ok(snapshot.frames.active.p95Ms >= snapshot.frames.active.p50Ms);
  await menu.tap();
  for (const code of ['KeyW', 'KeyA', 'KeyS', 'KeyD', 'Space', 'ShiftLeft']) await button(page, code);
  await page.touchscreen.tap(200, 340);
  assert.equal(await page.evaluate(() => document.pointerLockElement === null), true);

  // Pinch along the line of sight, then walk and turn with independent fingers.
  await touch('touchStart', [150, 380], [240, 380]);
  await touch('touchMove', [100, 380], [290, 380]);
  await touch('touchEnd');
  const forward = await camera(page, 'z', -1, 8);
  const w = await button(page, 'KeyW');
  await touch('touchStart', w, [200, 330]);
  await touch('touchMove', w, [260, 365]);
  const turned = await camera(page, 'yaw', -1, -0.01);
  assert.ok(turned.pitch < 0);
  await camera(page, 'z', -1, forward.z - 1);
  await touch('touchCancel');
  await touch('touchStart', await button(page, 'Space'));
  const climb = await camera(page, 'y', 1, turned.y + 1);
  const higher = await camera(page, 'y', 1, climb.y + 1);
  await touch('touchEnd');
  assert.deepEqual([higher.x, higher.z], [climb.x, climb.z], 'cancelled forward motion must stop');

  await page.setViewportSize({ width: 844, height: 390 });
  await waitForScale(0.75);
  await button(page, 'KeyW');
  await button(page, 'ShiftLeft');
  await mode.selectOption('topPerspective');
  const overhead = await camera(page, 'y', 1, 900);
  assert.equal(await page.locator('[data-touch-key]:visible').count(), 0);
  await touch('touchStart', [340, 200], [500, 200]);
  await touch('touchMove', [280, 200], [560, 200]);
  await touch('touchEnd');
  await camera(page, 'y', -1, overhead.y - 5);
  await mode.selectOption('topOrthographic');
  const map = await camera(page, 'y', 1, 900);
  const pan = async (from: number) => {
    await touch('touchStart', [390, 180]);
    await touch('touchMove', [450, 180]);
    await touch('touchEnd');
    return camera(page, 'x', -1, from - 1);
  };
  const moved = await pan(map.x);
  // A right-of-centre pinch should pull the camera right. Equal pixel
  // movement then covers less ground, even though zoom itself is not saved.
  await touch('touchStart', [500, 180], [600, 180]);
  await touch('touchMove', [450, 180], [650, 180]);
  await touch('touchEnd');
  const zoomed = await camera(page, 'x', 1, moved.x + 1);
  const close = await pan(zoomed.x);
  assert.ok(zoomed.x - close.x < (map.x - moved.x) * 0.75);
  assert.equal(await page.evaluate(() => window.visualViewport?.scale), 1);
  // Input can arrive in the gap before the next capped frame. Space is
  // consumed only by the flight camera, never by the two map cameras.
  const flying = await mode.evaluate((select: HTMLSelectElement) => {
    select.value = 'perspective';
    select.dispatchEvent(new Event('change', { bubbles: true }));
    const key = { code: 'Space', bubbles: true, cancelable: true };
    const consumed = !document.body.dispatchEvent(new KeyboardEvent('keydown', key));
    document.body.dispatchEvent(new KeyboardEvent('keyup', key));
    return consumed;
  });
  assert.ok(flying, 'flight controls must take ownership before the next draw');
  await button(page, 'KeyW');

  // URL overrides win for one session without overwriting the phone profile.
  await page.goto(new URL('?world=fixture&renderScale=1.25&frameRate=60&viewDistance=6', page.url()).href);
  await waitForScale(1.25);
  assert.equal(await page.locator('#frame-rate').inputValue(), '60');
  assert.equal(await page.locator('#view-distance').inputValue(), '6');
  const saved = await page.evaluate(() => JSON.parse(localStorage.getItem('violet-map:settings')!).mobile);
  assert.equal(saved.renderScale, '0.75');
  assert.equal(saved.frameRate, '30');
  assert.equal(saved.viewDistance, 4);
}

async function desktop(page: Page) {
  assert.equal(await page.locator('[data-touch-key]:visible, #touch-view-mode:visible').count(), 0);
  assert.equal(await page.locator('#view-distance').inputValue(), '8');
  assert.equal(await page.locator('#online-radius').inputValue(), '20');
  assert.equal(await page.locator('#scheduler-preset').inputValue(), 'medium');
  assert.equal(await page.locator('#frame-rate').inputValue(), 'native');
  assert.equal(await page.locator('#idle-throttle').isChecked(), false);
  await page.mouse.click(500, 300);
  await page.keyboard.down('w');
  await camera(page, 'z', -1, 7);
  await page.keyboard.up('w');
  await page.evaluate(() => document.exitPointerLock());
  await page.locator('#view-mode').selectOption('topPerspective');
  const top = await camera(page, 'y', 1, 900);
  await page.mouse.move(470, 290);
  await page.mouse.down();
  await page.mouse.move(550, 290);
  await page.mouse.up();
  await camera(page, 'x', -1, top.x - 1);
  await page.mouse.wheel(0, -120);
  await camera(page, 'y', -1, top.y - 1);
}

test('touch flight and map gestures coexist with desktop camera controls', { timeout: 120_000 }, async (t) => {
  const root = await fs.mkdtemp(path.join(os.tmpdir(), 'violet-touch-'));
  t.after(() => fs.rm(root, { recursive: true, force: true }));
  const { assets, worlds } = await resourceFixture(root);
  const config = loadServerConfig({
    env: {
      DEPLOYMENT_PROFILE: 'sync',
      STATIC_API_TOKEN: 'fixture',
      DATA_DIR: root,
      WORLDS_DIR: worlds,
      ASSETS_DIRS: assets,
    },
    cwd: root,
  });
  const services = await createServices(config);
  t.after(() => services.close());
  const api = serve({ fetch: createApp(config, services).fetch, hostname: '127.0.0.1', port: 0 });
  t.after(() => closeServer(api));
  const html = await fs.readFile(path.join(project, 'packages/web/dist/index.html'), 'utf8');
  const web = await startStaticSite(
    root,
    'web',
    html.includes('/map/assets/') ? '/map/' : '/',
    await serverOrigin(api),
  );
  t.after(() => web.close());
  const browser = await launchTestBrowser({ webgpu: true });
  t.after(() => browser.close());
  for (const isMobile of [false, true]) {
    const page = await browser.newPage({
      isMobile,
      locale: 'en-US',
      hasTouch: isMobile,
      deviceScaleFactor: isMobile ? 2.75 : 1,
      viewport: isMobile ? { width: 390, height: 844 } : { width: 1000, height: 600 },
    });
    const errors: string[] = [];
    page.on('pageerror', (error) => errors.push(error.message));
    await page.goto(web.url + '?world=fixture&yaw=0&pitch=0&x=8&y=120&z=8');
    await page.locator('#viewport canvas').waitFor();
    page.setDefaultTimeout(12_000);
    await (isMobile ? mobile : desktop)(page);
    assert.deepEqual(await page.getByRole('alert').allTextContents(), []);
    assert.deepEqual(errors, []);
    await page.close();
  }
});
