// A short vibration for events that want attention (an approval request,
// a finished answer) where the device can vibrate: the web dashboard on a
// phone or tablet. Off unless chosen in Preferences.

import { get, writable } from 'svelte/store';

const KEY = 'starlings-haptics';
export const PATTERNS = { approval: [40, 60, 40], finished: [25] };

function load() {
  try { return globalThis.localStorage?.getItem(KEY) === 'on'; } catch { return false; }
}

export const hapticsOn = writable(load());
hapticsOn.subscribe(on => { try { globalThis.localStorage?.setItem(KEY, on ? 'on' : 'off'); } catch {} });

export const canVibrate = () => typeof globalThis.navigator?.vibrate === 'function';

// Whether a vibration was asked for.
export function buzz(kind, enabled = get(hapticsOn)) {
  if (!enabled || !canVibrate() || !PATTERNS[kind]) return false;
  return globalThis.navigator.vibrate(PATTERNS[kind]);
}
