import assert from 'node:assert/strict';
import test from 'node:test';
import { pageFromHash } from './nav.js';

test('a page is named in the address, desktop pages only on the desktop', () => {
  assert.equal(pageFromHash('#/files', false), 'files');
  assert.equal(pageFromHash('#/status', false), null);
  assert.equal(pageFromHash('#/status', true), 'status');
  assert.equal(pageFromHash('#token=abc', false), null);
  assert.equal(pageFromHash('#/nothing', true), null);
});
