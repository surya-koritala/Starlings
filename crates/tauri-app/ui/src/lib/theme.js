// Appearance: colour theme, font and text size, kept in this browser or app
// and applied as attributes and CSS variables on the document.

import { writable } from 'svelte/store';

export const THEMES = ['dark', 'light', 'midnight', 'contrast', 'system'];
export const FONTS = {
  system: "-apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif",
  serif: "Georgia, 'Times New Roman', serif",
  mono: "ui-monospace, 'SF Mono', Menlo, Consolas, monospace",
  rounded: "ui-rounded, 'Nunito', 'Trebuchet MS', sans-serif",
  readable: "'Atkinson Hyperlegible', Verdana, Tahoma, sans-serif",
};
export const SIZES = { small: '13px', medium: '14px', large: '16px', larger: '18px' };
const KEY = 'starlings-appearance';
const DEFAULTS = { theme: 'dark', font: 'system', size: 'medium', particles: false };

function load() {
  try { return { ...DEFAULTS, ...JSON.parse(globalThis.localStorage?.getItem(KEY) ?? '{}') }; } catch { return { ...DEFAULTS }; }
}

export function resolved(theme, prefersLight) {
  if (theme === 'system') return prefersLight ? 'light' : 'dark';
  return THEMES.includes(theme) ? theme : 'dark';
}

export function apply(value) {
  if (typeof document === 'undefined') return;
  const root = document.documentElement;
  const prefersLight = globalThis.matchMedia?.('(prefers-color-scheme: light)').matches ?? false;
  root.dataset.theme = resolved(value.theme, prefersLight);
  root.style.setProperty('--font', FONTS[value.font] ?? FONTS.system);
  root.style.setProperty('--font-size', SIZES[value.size] ?? SIZES.medium);
}

export const appearance = writable(load());
appearance.subscribe(value => {
  apply(value);
  try { globalThis.localStorage?.setItem(KEY, JSON.stringify(value)); } catch {}
});
globalThis.matchMedia?.('(prefers-color-scheme: light)').addEventListener?.('change', () => apply(load()));
