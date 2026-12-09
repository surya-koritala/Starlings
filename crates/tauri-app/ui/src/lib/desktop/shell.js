// The desktop shell from the UI's side: preferences, notifications, shell
// events (tray menu, updates, turn status), the quick-entry and status
// windows, and key combinations. On the web dashboard only notifications
// exist; their settings live in localStorage.

import { Channel, invoke } from '@tauri-apps/api/core';

const desktop = () => typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);

export const NOTIFICATION_KINDS = ['turn_finished', 'approval_needed', 'question_asked', 'job_finished', 'update_available'];

export const DEFAULT_NOTIFICATIONS = {
  enabled: true,
  only_unfocused: true,
  turn_finished: true,
  approval_needed: true,
  question_asked: true,
  job_finished: true,
  update_available: true,
};

const WEB_KEY = 'starlings-notification-prefs';

// Whether an event of `kind` is shown, as the desktop decides it.
export function notificationAllowed(prefs, kind, focused) {
  if (!prefs.enabled || (prefs.only_unfocused && focused)) return false;
  return NOTIFICATION_KINDS.includes(kind) ? Boolean(prefs[kind]) : true;
}

function webNotifications() {
  try {
    return { ...DEFAULT_NOTIFICATIONS, ...JSON.parse(localStorage.getItem(WEB_KEY) ?? '{}') };
  } catch {
    return { ...DEFAULT_NOTIFICATIONS };
  }
}

// `{ prefs, path, load_error, hotkey_error, platform, preview_endpoint }` on
// the desktop; `{ prefs: { notifications }, web: true }` on the dashboard.
export async function loadPrefs() {
  if (desktop()) return invoke('desktop_prefs_get');
  return { prefs: { notifications: webNotifications() }, web: true };
}

export async function savePrefs(prefs) {
  if (desktop()) return invoke('desktop_prefs_set', { prefs });
  localStorage.setItem(WEB_KEY, JSON.stringify(prefs.notifications));
  return { prefs: { notifications: webNotifications() }, web: true };
}

async function webNotify(kind, title, body) {
  if (typeof Notification === 'undefined') return false;
  if (!notificationAllowed(webNotifications(), kind, document.hasFocus())) return false;
  let permission = Notification.permission;
  if (permission === 'default') permission = await Notification.requestPermission();
  if (permission !== 'granted') return false;
  new Notification(title, { body });
  return true;
}

// Show a notification when the settings allow `kind`; resolves to whether
// it was shown and never throws.
export async function notifyEvent(kind, { title, body = '' }) {
  try {
    if (desktop()) return await invoke('desktop_notify', { kind, title, body });
    return await webNotify(kind, title, body);
  } catch {
    return false;
  }
}

// A notification outside the per-event settings.
export const notify = (title, body = '') => notifyEvent('manual', { title, body });

// Shell events for this window: `{kind: 'new_conversation'}`,
// `{kind: 'open_thread', thread}`, `{kind: 'update_available', update}`,
// `{kind: 'update_none' | 'update_error', manual, error?}`,
// `{kind: 'status', status}`, `{kind: 'prefs', view}`, `{kind: 'focus'}`.
// Resolves to `{ window, status }`; nothing happens on the web.
export async function onShellEvent(handler) {
  if (!desktop()) return { window: null, status: { running: false } };
  const channel = new Channel();
  channel.onmessage = handler;
  return invoke('desktop_subscribe', { onEvent: channel });
}

// Tell the status window and the tray whether a turn runs:
// `{ running, label }`.
export function setTurnStatus(status) {
  if (desktop()) invoke('desktop_status_set', { status }).catch(() => {});
}

// Which shell window this page is: 'quick-entry', 'hud' or null (the main
// window, or the web dashboard).
export function shellWindow() {
  if (typeof window === 'undefined' || !desktop()) return null;
  const name = window.location.hash.replace(/^#/, '');
  return name === 'quick-entry' || name === 'hud' ? name : null;
}

export const openQuickEntry = () => (desktop() ? invoke('desktop_quick_entry') : Promise.resolve());
export const showMain = (thread = null) => (desktop() ? invoke('desktop_show_main', { thread }) : Promise.resolve());
export const hideWindow = () => (desktop() ? invoke('desktop_hide_window') : Promise.resolve());
export const checkUpdateNow = () => (desktop() ? invoke('desktop_check_update_now') : Promise.resolve());
// `{ 'tray.show': text, 'tray.new_conversation': …, 'tray.quick_entry': …,
// 'tray.check_for_updates': …, 'tray.quit': … }` in the interface language.
export const setTrayLabels = labels => (desktop() ? invoke('desktop_tray_labels', { labels }) : Promise.resolve());

const isMac = () => typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform ?? '');

const KEY_NAMES = { ' ': 'Space', ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right', Escape: 'Esc' };

const keyName = key => KEY_NAMES[key] ?? (key.length === 1 ? key.toUpperCase() : key);

// The key combination of a keydown event, such as `CmdOrCtrl+Shift+K`, or
// '' while only modifier keys are held.
export function acceleratorFromEvent(event, mac = isMac()) {
  if (['Control', 'Shift', 'Alt', 'Meta', 'OS'].includes(event.key)) return '';
  const parts = [];
  const primary = mac ? event.metaKey : event.ctrlKey;
  if (primary) parts.push('CmdOrCtrl');
  if (mac && event.ctrlKey) parts.push('Ctrl');
  if (!mac && event.metaKey) parts.push('Super');
  if (event.altKey) parts.push('Alt');
  if (event.shiftKey) parts.push('Shift');
  parts.push(keyName(event.key));
  return parts.join('+');
}

const ALIASES = { commandorcontrol: 'cmdorctrl', cmdorcontrol: 'cmdorctrl', control: 'ctrl', option: 'alt', command: 'cmd', meta: 'super', escape: 'esc', return: 'enter' };

function normalize(accelerator, mac) {
  return accelerator
    .split('+')
    .map(part => part.trim().toLowerCase())
    .filter(Boolean)
    .map(part => ALIASES[part] ?? part)
    .map(part => (part === 'cmd' && mac) || (part === 'ctrl' && !mac) ? 'cmdorctrl' : part)
    .sort()
    .join('+');
}

// Whether a keydown event is the configured combination.
export function acceleratorMatches(event, accelerator, mac = isMac()) {
  if (!accelerator) return false;
  const pressed = acceleratorFromEvent(event, mac);
  return Boolean(pressed) && normalize(pressed, mac) === normalize(accelerator, mac);
}
