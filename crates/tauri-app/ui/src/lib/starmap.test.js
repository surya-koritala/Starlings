import assert from 'node:assert/strict';
import test from 'node:test';
import { starPoint } from './starmap.js';

test('a name always lands on the same point inside the sky', () => {
  assert.deepEqual(starPoint('skill:triage'), starPoint('skill:triage'));
  assert.notDeepEqual(starPoint('skill:triage'), starPoint('skill:release-notes'));
  for (const name of ['a', 'b', 'memory:Prefers short answers.', '']) {
    const { x, y } = starPoint(name);
    assert.ok(x >= 2 && x <= 98 && y >= 2 && y <= 48, `${name}: ${x},${y}`);
  }
});
