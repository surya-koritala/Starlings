import assert from 'node:assert/strict';
import test from 'node:test';
import { canListen, canSpeak, listen, speakable } from './voice.js';

test('markup is taken out before reading aloud', () => {
  assert.equal(speakable('**Done.** See [the log](http://x) and `make`.\n```\ncode\n```\n# End'), 'Done. See the log and make. End');
});

test('without an engine nothing listens or speaks', () => {
  assert.equal(canListen(), false);
  assert.equal(canSpeak(), false);
  assert.equal(listen('en', () => {}), null);
});
