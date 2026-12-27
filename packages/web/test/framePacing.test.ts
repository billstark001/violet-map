import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FramePacer, scenePixelRatio, type FrameSettings } from '../src/render/framePacing.js';

const mobile: FrameSettings = { frameRate: '30', renderScale: 'auto', idleThrottle: true };

test('frame deadlines preserve fractional display intervals without an idle transition while busy', () => {
  for (const hz of [60, 75, 90, 120, 144, 165]) {
    for (const rate of ['30', '60', 'native'] as const) {
      const pacing = new FramePacer();
      let count = 0;
      for (let frame = 0; frame < 10 * hz; frame++) {
        if (pacing.shouldDraw((1000 * frame) / hz, { ...mobile, frameRate: rate }, true)) count++;
      }
      assert.equal(count, 10 * (rate === 'native' ? hz : Number(rate)), hz + ' Hz at ' + rate);
      assert.equal(pacing.snapshot().idle, false);
    }
  }
});

test('idle frames pause at 15 Hz, input wakes immediately and stalls do not queue catch-up frames', () => {
  const pacing = new FramePacer();
  pacing.reset(100);
  assert.equal(pacing.shouldDraw(100, mobile, false), true);
  assert.equal(pacing.shouldDraw(125, mobile, false), false);
  assert.equal(pacing.shouldDraw(1300, mobile, false), true);
  assert.equal(pacing.snapshot().idle, true);
  assert.equal(pacing.shouldDraw(1350, mobile, false), false);
  assert.equal(pacing.shouldDraw(1367, mobile, false), true);
  assert.equal(pacing.shouldDraw(1375, mobile, true), true);
  assert.equal(pacing.snapshot().idle, false);
  assert.equal(pacing.shouldDraw(3000, mobile, true), true);
  assert.equal(pacing.shouldDraw(3008, mobile, true), false);
});

test('diagnostics count only drawn intervals and exclude background time and idle transitions', () => {
  const pacing = new FramePacer();
  for (const start of [10, 44, 78, 160, 1500, 1567, 1634]) {
    assert.ok(pacing.shouldDraw(start, mobile, start < 1000));
    pacing.record(start, start + 2);
  }
  const { active, resting } = pacing.snapshot();
  assert.equal(active.samples, 3);
  assert.equal(active.cpuSubmitMsAvg, 2);
  assert.equal(active.p50Ms, 34);
  assert.equal(active.p95Ms, 82);
  assert.equal(active.p99Ms, 82);
  assert.equal(active.over50Ms, 1);
  assert.equal(resting.samples, 2);
  assert.equal(resting.p50Ms, 67);
  pacing.reset(50000);
  pacing.record(50000, 50002);
  assert.equal(pacing.snapshot().idle, false);
  assert.deepEqual(pacing.snapshot().active, active);
  for (let i = 1; i <= 180; i++) pacing.record(50000 + i * 20, 50001 + i * 20);
  const recent = pacing.snapshot().active;
  assert.equal(recent.samples, 180);
  assert.equal(recent.fps, 50);
  assert.equal(recent.cpuSubmitMsAvg, 1);
  assert.equal(recent.over50Ms, 0);
});

test('automatic scene resolution preserves desktop caps and manual caps respect native DPR', () => {
  assert.equal(scenePixelRatio('auto', 2.75, true, 8), 1);
  assert.equal(scenePixelRatio('auto', 2.75, false, 8), 1.5);
  assert.equal(scenePixelRatio('auto', 2.75, false, 4), 1);
  assert.equal(scenePixelRatio('auto', 1.25, false), 1.25);
  assert.equal(scenePixelRatio('0.75', 2.75, true), 0.75);
  assert.equal(scenePixelRatio('1.5', 1, true), 1);
});

test('resuming from sleep never applies pre-input time to camera movement', () => {
  const pacing = new FramePacer();
  pacing.reset(10);
  pacing.shouldDraw(1500, mobile, false);
  pacing.wake(1555);
  assert.equal(pacing.motionSeconds(1560, 1500), 0.005);
  assert.equal(pacing.motionSeconds(1594, 1560), 0.034);
  pacing.reset(40000);
  assert.equal(pacing.motionSeconds(40012, 1594), 0.012);
  assert.equal(pacing.motionSeconds(40400, 40012), 0.1);
});
