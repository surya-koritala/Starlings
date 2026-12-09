import assert from 'node:assert/strict';
import test from 'node:test';

import { DEFAULT_NOTIFICATIONS, acceleratorFromEvent, acceleratorMatches, notificationAllowed } from './desktop/shell.js';

const key = (key, modifiers = {}) => ({ key, ctrlKey: false, metaKey: false, altKey: false, shiftKey: false, ...modifiers });

test('notification settings decide per event and focus', () => {
  assert.equal(notificationAllowed(DEFAULT_NOTIFICATIONS, 'turn_finished', false), true);
  assert.equal(notificationAllowed(DEFAULT_NOTIFICATIONS, 'turn_finished', true), false);
  assert.equal(notificationAllowed({ ...DEFAULT_NOTIFICATIONS, only_unfocused: false }, 'turn_finished', true), true);
  assert.equal(notificationAllowed({ ...DEFAULT_NOTIFICATIONS, approval_needed: false }, 'approval_needed', false), false);
  assert.equal(notificationAllowed({ ...DEFAULT_NOTIFICATIONS, enabled: false }, 'manual', false), false);
  assert.equal(notificationAllowed(DEFAULT_NOTIFICATIONS, 'manual', false), true);
});

test('a keydown event becomes a key combination', () => {
  assert.equal(acceleratorFromEvent(key('k', { ctrlKey: true }), false), 'CmdOrCtrl+K');
  assert.equal(acceleratorFromEvent(key('k', { metaKey: true }), true), 'CmdOrCtrl+K');
  assert.equal(acceleratorFromEvent(key(' ', { ctrlKey: true, shiftKey: true }), false), 'CmdOrCtrl+Shift+Space');
  assert.equal(acceleratorFromEvent(key('Shift', { shiftKey: true }), false), '');
});

test('configured combinations match whatever their spelling and order', () => {
  assert.equal(acceleratorMatches(key('k', { ctrlKey: true }), 'CmdOrCtrl+K', false), true);
  assert.equal(acceleratorMatches(key('k', { ctrlKey: true }), 'Ctrl+K', false), true);
  assert.equal(acceleratorMatches(key('k', { metaKey: true }), 'CommandOrControl+K', true), true);
  assert.equal(acceleratorMatches(key('N', { ctrlKey: true, shiftKey: true }), 'Shift+CmdOrCtrl+N', false), true);
  assert.equal(acceleratorMatches(key('k'), 'CmdOrCtrl+K', false), false);
  assert.equal(acceleratorMatches(key('k', { ctrlKey: true }), '', false), false);
});

import { previewTarget } from './desktop/preview.js';

test('the preview takes local addresses and page files only', () => {
  assert.deepEqual(previewTarget('http://localhost:3000/a'), { kind: 'url', value: 'http://localhost:3000/a' });
  assert.deepEqual(previewTarget('127.0.0.1:8080'), { kind: 'url', value: 'http://127.0.0.1:8080/' });
  assert.deepEqual(previewTarget(' /tmp/page.html '), { kind: 'file', value: '/tmp/page.html' });
  assert.equal(previewTarget('https://example.com'), null);
  assert.equal(previewTarget('http://localhost.evil.example'), null);
  assert.equal(previewTarget('/etc/passwd'), null);
  assert.equal(previewTarget(''), null);
});
