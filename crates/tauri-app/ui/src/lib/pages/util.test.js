import assert from 'node:assert/strict';
import test from 'node:test';
import { achievements, bytes, cost, parseSetting, settingText, toToml, tokens } from './util.js';

test('sizes, token counts and costs are short', () => {
  assert.equal(bytes(512), '512 B');
  assert.equal(bytes(2048), '2.0 KB');
  assert.equal(bytes(50 * 1024 * 1024), '50 MB');
  assert.equal(tokens(950), '950');
  assert.equal(tokens(1500), '1.5k');
  assert.equal(tokens(2_500_000), '2.5M');
  assert.equal(cost(0.004), '<$0.01');
  assert.equal(cost(1.239, true), '~$1.24');
  assert.equal(cost(null), '');
});

test('a setting is parsed as its kind and refuses the wrong one', () => {
  assert.deepEqual(parseSetting('boolean', 'true'), { value: true });
  assert.deepEqual(parseSetting('integer', ' 42 '), { value: 42 });
  assert.throws(() => parseSetting('integer', '4.2'));
  assert.deepEqual(parseSetting('number', '0.5'), { value: 0.5 });
  assert.throws(() => parseSetting('number', ''));
  assert.deepEqual(parseSetting('string', 'a b'), { value: 'a b' });
  assert.deepEqual(parseSetting('list', '["a"]'), { toml: '["a"]' });
});

test('lists and tables are shown as TOML', () => {
  assert.equal(toToml(['a', 1, true]), '["a", 1, true]');
  assert.equal(toToml({ name: 'x', 'a b': 2, gone: null }), '{ name = "x", "a b" = 2 }');
  assert.equal(settingText('list', ['a']), '["a"]');
  assert.equal(settingText('string', 'plain'), 'plain');
  assert.equal(settingText('integer', null), '');
});

test('achievements come from recorded usage only', () => {
  const none = achievements(null, 0);
  assert.ok(none.every(goal => !goal.earned));
  const some = achievements({ turns: 150, tokens: 10, tool_calls: 60, active_days: 8, by_model: [1, 2, 3] }, 3);
  const earned = some.filter(goal => goal.earned).map(goal => goal.id);
  assert.deepEqual(earned, ['first-turn', 'hundred-turns', 'tools-50', 'week', 'models-3']);
  assert.equal(some.find(goal => goal.id === 'thousand-turns').value, 150);
});
