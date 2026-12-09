// Translations for the desktop app and the web dashboard. A message is
// looked up by its key in the chosen language, then in English, and is the
// key itself when neither has it, so English text can be its own key.
// `{name}` in a message is replaced by the parameter of that name.

import { derived, get, writable } from 'svelte/store';
import en from '../locales/en.json' with { type: 'json' };

export const LANGUAGES = [
  ['en', 'English'], ['af', 'Afrikaans'], ['ar', 'العربية'], ['de', 'Deutsch'], ['es', 'Español'],
  ['fr', 'Français'], ['ga', 'Gaeilge'], ['hu', 'Magyar'], ['it', 'Italiano'], ['ja', '日本語'],
  ['ko', '한국어'], ['pt', 'Português'], ['ru', 'Русский'], ['tr', 'Türkçe'], ['uk', 'Українська'],
  ['zh', '简体中文'], ['zh-hant', '繁體中文'],
];
const RTL = new Set(['ar']);
const STORE_KEY = 'starlings-language';
const loaders = import.meta.glob?.('../locales/*.json') ?? {};

// `pt_BR.UTF-8`, `zh-TW`, `DE` → a language we ship, or null.
export function normalize(code) {
  if (!code) return null;
  const parts = String(code).toLowerCase().split('.')[0].replace(/_/g, '-').split('-');
  if (parts[0] === 'zh') {
    return parts.some(part => ['tw', 'hk', 'mo', 'hant'].includes(part)) ? 'zh-hant' : 'zh';
  }
  return LANGUAGES.some(([known]) => known === parts[0]) ? parts[0] : null;
}

export function format(message, params) {
  if (!params) return message;
  return message.replace(/\{(\w+)\}/g, (whole, name) => (name in params ? String(params[name]) : whole));
}

export function translate(catalog, key, params) {
  return format(catalog?.[key] ?? en[key] ?? key, params);
}

export const locale = writable('en');
const catalog = writable(en);

export const t = derived(catalog, $catalog => (key, params) => translate($catalog, key, params));

function stored() {
  try { return globalThis.localStorage?.getItem(STORE_KEY) ?? null; } catch { return null; }
}

// Switch language; `remember` keeps it for this browser or app.
export async function setLocale(code, remember = true) {
  const next = normalize(code) ?? 'en';
  let messages = en;
  if (next !== 'en') {
    const load = loaders[`../locales/${next}.json`];
    try { messages = load ? (await load()).default : en; } catch { messages = en; }
  }
  catalog.set(messages);
  locale.set(next);
  if (typeof document !== 'undefined') {
    document.documentElement.lang = next === 'zh-hant' ? 'zh-Hant' : next;
    document.documentElement.dir = RTL.has(next) ? 'rtl' : 'ltr';
  }
  if (remember) { try { globalThis.localStorage?.setItem(STORE_KEY, next); } catch {} }
  return next;
}

// The language to start in: the one chosen here before, the configured
// `language` key, then the browser's.
export function initLocale(configured) {
  const choice = normalize(stored()) ?? normalize(configured)
    ?? (globalThis.navigator?.languages ?? []).map(normalize).find(Boolean) ?? 'en';
  return setLocale(choice, false);
}

export const currentLocale = () => get(locale);
