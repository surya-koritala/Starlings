// Interface text: `$t('key', { name: value })`. This placeholder serves the
// English text of the desktop shell's components until the shared catalog
// replaces it.
import { readable } from 'svelte/store';
import desktop from './desktop/strings.en.json';

const format = (text, params = {}) =>
  text.replace(/\{(\w+)\}/g, (match, name) => (name in params ? String(params[name]) : match));

export const t = readable((key, params) => format(desktop[key] ?? key, params));
