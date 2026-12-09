import assert from 'node:assert/strict';
import test from 'node:test';
import { blocks, inline } from './markdown.js';

test('inline code, strong text and links become spans, never markup', () => {
  assert.deepEqual(inline('Run `starlings setup`, **then** see [MCP](MCP.md).'), [
    { kind: 'text', text: 'Run ' }, { kind: 'code', text: 'starlings setup' }, { kind: 'text', text: ', ' },
    { kind: 'strong', text: 'then' }, { kind: 'text', text: ' see ' }, { kind: 'link', text: 'MCP', href: 'MCP.md' },
    { kind: 'text', text: '.' },
  ]);
  assert.deepEqual(inline('<script>x</script>'), [{ kind: 'text', text: '<script>x</script>' }]);
});

test('a guide becomes headings, paragraphs, lists, code and tables', () => {
  const parsed = blocks('# Title\n\nOne\nline.\n\n- a\n- b\n\n```toml\nx = 1\n```\n\n| k | v |\n|---|---|\n| a | 1 |\n> note');
  assert.deepEqual(parsed.map(block => block.kind), ['heading', 'paragraph', 'list', 'code', 'table', 'quote']);
  assert.equal(parsed[0].id, 'title');
  assert.equal(parsed[1].spans[0].text, 'One line.');
  assert.equal(parsed[2].items.length, 2);
  assert.equal(parsed[3].text, 'x = 1');
  assert.equal(parsed[4].rows.length, 1);
});
