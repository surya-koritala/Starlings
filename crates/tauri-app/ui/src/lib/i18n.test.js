import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import test from 'node:test';
import { LANGUAGES, format, normalize, translate } from './i18n.js';

const dir = new URL('../locales/', import.meta.url);
const read = code => JSON.parse(readFileSync(new URL(`${code}.json`, dir), 'utf8'));
const placeholders = text => [...text.matchAll(/\{(\w+)\}/g)].map(match => match[1]).sort().join(',');

test('locale names are normalised to a shipped language', () => {
  assert.equal(normalize('pt_BR.UTF-8'), 'pt');
  assert.equal(normalize('zh-TW'), 'zh-hant');
  assert.equal(normalize('zh_CN'), 'zh');
  assert.equal(normalize('DE'), 'de');
  assert.equal(normalize('xx'), null);
  assert.equal(normalize(''), null);
});

test('a message falls back to English, then to its key, and takes parameters', () => {
  assert.equal(format('Hello {name}, {count} new', { name: 'Ada', count: 2 }), 'Hello Ada, 2 new');
  assert.equal(format('{missing} stays', {}), '{missing} stays');
  assert.equal(translate({ Save: 'Speichern' }, 'Save'), 'Speichern');
  assert.equal(translate({}, 'A text that is its own key'), 'A text that is its own key');
});

test('every shipped language has a complete catalog with the same placeholders', () => {
  const en = read('en');
  const files = readdirSync(dir).filter(name => name.endsWith('.json')).map(name => name.replace('.json', '')).sort();
  assert.deepEqual(files, LANGUAGES.map(([code]) => code).sort());
  for (const [code] of LANGUAGES) {
    const catalog = read(code);
    assert.deepEqual(Object.keys(catalog).sort(), Object.keys(en).sort(), `${code}: keys differ from en`);
    for (const [key, text] of Object.entries(catalog)) {
      assert.equal(typeof text, 'string', `${code}: ${key}`);
      assert.ok(text.trim() !== '', `${code}: ${key} is empty`);
      assert.equal(placeholders(text), placeholders(en[key]), `${code}: placeholders of ${key}`);
    }
  }
});
