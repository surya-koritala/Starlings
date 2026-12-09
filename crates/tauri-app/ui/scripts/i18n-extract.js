// Collect the translation keys the interface uses: every literal
// `$t('…')` / `t('…')` in src, plus the labels other modules translate by
// name. `node scripts/i18n-extract.js --write` adds missing keys to
// src/locales/en.json (an English key is its own text) and drops unused ones.

import { readFileSync, readdirSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../src/', import.meta.url));

function files(dir) {
  return readdirSync(dir).flatMap(name => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return files(path);
    return /\.(svelte|js)$/.test(name) && !name.endsWith('.test.js') ? [path] : [];
  });
}

const unquote = (quote, body) => (quote === '`' ? body : JSON.parse(`"${body.replace(/\\'/g, "'").replace(/"/g, '\\"')}"`));

export function keysIn(source) {
  const keys = new Set();
  for (const match of source.matchAll(/\$?\bt\((['"])((?:\\.|(?!\1).)*)\1/g)) keys.add(unquote(match[1], match[2]));
  // Labels translated by name: nav.js pages, util.js achievements, the
  // documentation list and doctor statuses.
  for (const match of source.matchAll(/\[\s*'[\w-]+',\s*'[^']*',\s*'([^']+)'\s*\]/g)) keys.add(match[1]);
  for (const match of source.matchAll(/goal\('[\w-]+',\s*'([^']+)',\s*'([^']+)'/g)) { keys.add(match[1]); keys.add(match[2]); }
  for (const match of source.matchAll(/\['[\w.]+\.md',\s*'([^']+)'\]/g)) keys.add(match[1]);
  return keys;
}

// Keys built at run time: theme.*, font.*, size.*, doctor statuses.
// Titles of the built-in guides (crates/cli/src/app/docs.rs).
const GUIDE_TITLES = ['Quick start', 'Install', 'Providers and models', 'Sign-in and keys', 'Approvals', 'Tools', 'Skills',
  'Memory', 'MCP servers', 'Plugins', 'Hooks', 'Messaging gateway and jobs', 'Sandbox', 'Desktop app',
  'Server and web dashboard', 'Configuration reference', 'Security model'];

export const DYNAMIC = [...GUIDE_TITLES, 'ok', 'info', 'warn', 'fail',
  ...['dark', 'light', 'midnight', 'contrast', 'system'].map(name => `theme.${name}`),
  ...['system', 'serif', 'mono', 'rounded', 'readable'].map(name => `font.${name}`),
  ...['small', 'medium', 'large', 'larger'].map(name => `size.${name}`),
  ...['show', 'new_conversation', 'quick_entry', 'check_for_updates', 'quit', 'enabled', 'close_to_tray', 'minimize_to_tray', 'start_minimized'].map(name => `desktop.tray.${name}`),
  ...['turn_finished', 'approval_needed', 'question_asked', 'job_finished', 'update_available', 'test_shown', 'test_blocked'].map(name => `desktop.notifications.${name}`),
  ...['quick_entry', 'command_palette', 'new_conversation'].map(name => `desktop.shortcuts.${name}`)];

export function usedKeys() {
  const keys = new Set(DYNAMIC);
  for (const path of files(root)) for (const key of keysIn(readFileSync(path, 'utf8'))) keys.add(key);
  return keys;
}

if (process.argv.includes('--write')) {
  const path = join(root, 'locales/en.json');
  const en = JSON.parse(readFileSync(path, 'utf8'));
  const used = usedKeys();
  const next = {};
  for (const key of [...used].sort()) next[key] = en[key] ?? key;
  writeFileSync(path, `${JSON.stringify(next, null, 2)}\n`);
  console.log(`${Object.keys(next).length} keys (${Object.keys(next).filter(key => !(key in en)).length} new, ${Object.keys(en).filter(key => !used.has(key)).length} dropped)`);
}
