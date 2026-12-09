import assert from 'node:assert/strict';
import test from 'node:test';
import {
  applyBatch,
  checkImages,
  contextText,
  dollars,
  filterCommands,
  frameBatcher,
  historyTurns,
  isCommand,
  paletteInsert,
} from './chatLogic.js';
import { splitLines } from './backend.js';

const commands = [
  { usage: '/help', description: 'commands and keys' },
  { usage: '/model [PROVIDER:]MODEL [--save]', description: 'show the models, or switch' },
  { usage: '/memory [list] | show ID', description: 'what Starlings remembers' },
  { usage: '/cost', description: 'tokens and cost of this conversation' },
];

test('the palette ranks commands that start with the query first', () => {
  assert.deepEqual(filterCommands(commands, '/m').map(c => c.usage.split(' ')[0]), ['/model', '/memory']);
  assert.deepEqual(filterCommands(commands, 'cost').map(c => c.usage), ['/cost']);
  assert.equal(filterCommands(commands, 'remembers')[0].usage.split(' ')[0], '/memory');
  assert.equal(filterCommands(commands, '').length, commands.length);
});

test('a command with arguments is inserted, one without runs', () => {
  assert.deepEqual(paletteInsert(commands[1]), { text: '/model ', runNow: false });
  assert.deepEqual(paletteInsert(commands[3]), { text: '/cost', runNow: true });
  assert.equal(isCommand('/help'), true);
  assert.equal(isCommand('/ not a command'), false);
  assert.equal(isCommand('hello /help'), false);
});

test('images are checked against the kernel limits', () => {
  const limits = { image_types: ['image/png'], max_images: 2, max_image_bytes: 10 };
  const files = [
    { name: 'a.png', type: 'image/png', size: 5 },
    { name: 'b.gif', type: 'image/gif', size: 5 },
    { name: 'c.png', type: 'image/png', size: 50 },
    { name: 'd.png', type: 'image/png', size: 5 },
  ];
  const { accepted, refused } = checkImages(files, limits, 1);
  assert.deepEqual(accepted.map(f => f.name), ['a.png']);
  assert.equal(refused.length, 3);
  assert.match(refused[2], /at most 2/);
});

test('cost and context read like the terminal', () => {
  assert.equal(dollars(null), '');
  assert.equal(dollars(0.00123, true), '≈$0.0012');
  assert.equal(dollars(2.5, false), '$2.50');
  assert.equal(contextText(null), 'no request yet');
  assert.equal(contextText({ prompt_tokens: 50000, context_window: 200000 }), '25% of 200k');
  assert.equal(contextText({ prompt_tokens: 1500, context_window: null }), '2k tokens');
});

test('history becomes finished turns', () => {
  const turns = historyTurns([
    { role: 'user', content: 'hi' },
    { role: 'assistant', content: 'hello' },
    { role: 'user', content: 'again' },
  ]);
  assert.equal(turns.length, 2);
  assert.deepEqual(turns[0].entries, [{ kind: 'agent', text: 'hello' }]);
  assert.equal(turns[1].running, false);
});

test('a streamed response splits into whole lines', () => {
  assert.deepEqual(splitLines('{"a":1}\n{"b"'), [['{"a":1}'], '{"b"']);
  assert.deepEqual(splitLines('{"a":1}\n\n{"b":2}\n'), [['{"a":1}', '{"b":2}'], '']);
  assert.deepEqual(splitLines('partial'), [[], 'partial']);
});

test('items between two frames are applied once, in order', () => {
  const frames = [];
  const applied = [];
  const batcher = frameBatcher(batch => applied.push(batch), callback => frames.push(callback), () => {});
  batcher.push(['t', 1]);
  batcher.push(['t', 2]);
  assert.equal(frames.length, 1, 'one frame is asked for');
  frames[0]();
  batcher.push(['t', 3]);
  batcher.flush();
  assert.deepEqual(applied, [[['t', 1], ['t', 2]], [['t', 3]]]);

  const turns = [{ turnId: 'a', text: '' }, { turnId: 'b', text: '' }];
  const add = (turn, item) => ({ ...turn, text: turn.text + item });
  const next = applyBatch(turns, [['a', 'x'], ['b', 'y'], ['a', 'z']], add);
  assert.deepEqual(next.map(turn => turn.text), ['xz', 'y']);
  assert.equal(applyBatch(turns, [['b', 'q']], add)[0], turns[0], 'untouched turns are kept');
});
