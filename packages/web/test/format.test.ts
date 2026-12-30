import assert from 'node:assert/strict';
import { test } from 'node:test';
import { formatTimeOfDay } from '../src/format.js';

test('daylight slider keeps the fraction and wraps the clock at midnight', () => {
  assert.equal(formatTimeOfDay(0), '0.00 (12:00)');
  assert.equal(formatTimeOfDay(0.01), '0.01 (12:14)');
  assert.equal(formatTimeOfDay(0.25), '0.25 (18:00)');
  assert.equal(formatTimeOfDay(0.49), '0.49 (23:46)');
  assert.equal(formatTimeOfDay(0.5), '0.50 (00:00)');
  assert.equal(formatTimeOfDay(0.75), '0.75 (06:00)');
  assert.equal(formatTimeOfDay(1), '1.00 (12:00)');
});
