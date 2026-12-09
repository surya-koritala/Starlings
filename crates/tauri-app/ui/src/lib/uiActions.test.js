import assert from 'node:assert/strict';
import test from 'node:test';
import {
  BUILT_IN_TOUR,
  changeTheme,
  closeTerminal,
  mirrorTerminal,
  react,
  readTerminal,
  resolveSelector,
  runUiAction,
  shownMode,
  tour,
} from './uiActions.js';

test('agent commands become terminals that can be read and closed', () => {
  let terminals = [];
  terminals = mirrorTerminal(terminals, { item: 'tool_call_started', call_id: 'c1', name: 'run_command', arguments: { command: 'ls', args: ['-l'] } });
  terminals = mirrorTerminal(terminals, { item: 'tool_call_started', call_id: 'c2', name: 'read_file', arguments: {} });
  terminals = mirrorTerminal(terminals, { item: 'tool_call_completed', call_id: 'c1', decision: 'allowed', result_preview: 'a\nb\nc' });
  assert.equal(terminals.length, 1);
  const whole = readTerminal(terminals);
  assert.deepEqual([whole.terminal, whole.total_lines, whole.text, whole.running], ['c1', 4, '$ ls -l\na\nb\nc', false]);
  const page = readTerminal(terminals, { terminal: 'c1', start_line: 1, count: 2 });
  assert.deepEqual([page.start, page.end, page.text], [1, 3, 'a\nb']);
  assert.equal(readTerminal(terminals, { count: 1 }).text, 'c');
  assert.throws(() => readTerminal(terminals, { terminal: 'nope' }), /no terminal 'nope'/);
  assert.deepEqual(closeTerminal(terminals, 'c1'), []);
  assert.throws(() => readTerminal([]), /no terminal is open/);
});

test('reactions count back over the user messages', () => {
  const turns = [{ input: 'first' }, { input: '' }, { input: 'second' }];
  const latest = react(turns, { emoji: '👍' });
  assert.deepEqual(latest.turns[2].reactions, ['👍']);
  const earlier = react(latest.turns, { emoji: '🎉', messages_back: 1 });
  assert.deepEqual(earlier.turns[0].reactions, ['🎉']);
  assert.deepEqual(react(earlier.turns, { emoji: '👍', remove: true }).turns[2].reactions, []);
  assert.throws(() => react(turns, { emoji: '👍', messages_back: 5 }), /only 2 message/);
});

test('theme changes keep what is not named; system follows the computer', () => {
  const theme = changeTheme({ mode: 'dark', accent: 'blue', density: 'comfortable' }, { mode: 'system' });
  assert.deepEqual(theme, { mode: 'system', accent: 'blue', density: 'comfortable' });
  assert.equal(shownMode(theme, true), 'light');
  assert.equal(shownMode(changeTheme(theme, { mode: 'dark' }), true), 'dark');
});

test('the tour steps forward and back and ends', () => {
  let state = tour(null, { action: 'start' });
  assert.equal(state.steps, BUILT_IN_TOUR);
  state = tour(state, { action: 'next' });
  assert.equal(state.at, 1);
  state = tour(state, { action: 'prev' });
  assert.equal(state.at, 0);
  state = tour({ steps: [{ text: 'a' }], at: 0 }, { action: 'next' });
  assert.equal(state.at, null);
  assert.throws(() => tour(state, { action: 'next' }), /no tour/);
  assert.equal(resolveSelector('composer'), '.composer');
  assert.equal(resolveSelector('#x'), '#x');
});

test('an action is answered with its result or its error', async () => {
  const handlers = { focus_pane: ({ pane }) => ({ focused: pane }), show_tip: () => { throw new Error('nowhere'); } };
  assert.deepEqual(await runUiAction('focus_pane', { pane: 'chat' }, handlers), { result: { focused: 'chat' } });
  assert.deepEqual(await runUiAction('show_tip', {}, handlers), { error: 'nowhere' });
  assert.match((await runUiAction('set_theme', {}, handlers)).error, /does not offer set_theme/);
});
