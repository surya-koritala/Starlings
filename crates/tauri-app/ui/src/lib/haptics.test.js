import assert from 'node:assert/strict';
import test from 'node:test';
import { buzz } from './haptics.js';

test('a vibration happens only when chosen, known and supported', () => {
  const calls = [];
  Object.defineProperty(globalThis, 'navigator', { value: { vibrate: pattern => { calls.push(pattern); return true; } }, configurable: true });
  assert.equal(buzz('approval', false), false);
  assert.equal(buzz('nonsense', true), false);
  assert.equal(buzz('approval', true), true);
  assert.deepEqual(calls, [[40, 60, 40]]);
  delete globalThis.navigator;
  assert.equal(buzz('finished', true), false);
});
