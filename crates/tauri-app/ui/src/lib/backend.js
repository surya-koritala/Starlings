// One way to reach the chat backend (`starlings_cli::app`) from either
// shell: the desktop's `app_call` Tauri command, or the web dashboard's
// `POST /api/call`, whose response is newline-delimited JSON.

import { Channel, invoke } from '@tauri-apps/api/core';

export const isDesktop = () => typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);

const TOKEN_KEY = 'starlings-web-token';
const REMOTE_KEY = 'starlings-remote-backend';

// A remote `starlings-server` (its web dashboard address and token) that
// the desktop app or this page uses instead of its own backend; null for
// the local one. The server must list this page's origin in
// `[dashboard] allowed_origins`.
export function remoteBackend() {
  try {
    const remote = JSON.parse(globalThis.localStorage?.getItem(REMOTE_KEY) ?? 'null');
    return remote?.url ? remote : null;
  } catch { return null; }
}

export function setRemoteBackend(remote) {
  if (remote?.url) {
    const url = new URL(remote.url);
    if (!['http:', 'https:'].includes(url.protocol)) throw new Error('the address must start with http:// or https://');
    localStorage.setItem(REMOTE_KEY, JSON.stringify({ url: url.origin, token: remote.token ?? '', ssh: remote.ssh ?? null }));
  } else {
    localStorage.removeItem(REMOTE_KEY);
  }
}

export const isRemote = () => Boolean(remoteBackend());

// The token arrives once in the URL fragment; keep it for this tab only and
// take it out of the address bar.
export function webToken() {
  if (typeof window === 'undefined') return '';
  const match = /(?:^#|&)token=([^&]+)/.exec(window.location.hash);
  if (match) {
    sessionStorage.setItem(TOKEN_KEY, decodeURIComponent(match[1]));
    history.replaceState(null, '', window.location.pathname + window.location.search);
  }
  return sessionStorage.getItem(TOKEN_KEY) ?? '';
}

// Split a growing NDJSON buffer into complete lines and the rest.
export function splitLines(buffer) {
  const at = buffer.lastIndexOf('\n');
  if (at < 0) return [[], buffer];
  return [buffer.slice(0, at).split('\n').filter(Boolean), buffer.slice(at + 1)];
}

// The token when there is one; on its own server a page signed in with
// OpenID Connect sends its session cookie and the CSRF header instead.
async function webCall(command, args, onEvent, remote = null) {
  const token = remote ? remote.token : webToken();
  const headers = { 'Content-Type': 'application/json' };
  if (token) headers.Authorization = `Bearer ${token}`;
  if (!remote) headers['X-Starlings-CSRF'] = '1';
  const response = await fetch(`${remote?.url ?? ''}/api/call`, {
    method: 'POST',
    credentials: 'same-origin',
    headers,
    body: JSON.stringify({ command, args }),
  });
  if (!response.ok) {
    let message = `${response.status} ${response.statusText}`;
    try { message = (await response.json()).error ?? message; } catch {}
    throw new Error(message);
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  let last = null;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    let lines;
    [lines, buffer] = splitLines(buffer + decoder.decode(value, { stream: true }));
    for (const line of lines) {
      const message = JSON.parse(line);
      if ('event' in message) onEvent(message.event);
      else last = message;
    }
  }
  if (buffer.trim()) last = JSON.parse(buffer);
  if (!last) throw new Error('the server closed the call without an answer');
  if ('error' in last) throw new Error(last.error);
  return last.result;
}

// A command of the desktop app's own backend, even while another server is
// in use (the SSH tunnel to that server is opened here).
export function localCall(command, args = {}) {
  const channel = new Channel();
  return invoke('app_call', { command, args, onEvent: channel });
}

// Before the first call: reopen the SSH tunnel of a remote backend reached
// through one (its local port may change).
export async function reopenTunnel() {
  const remote = remoteBackend();
  if (!remote?.ssh || !isDesktop()) return;
  const opened = await localCall('ssh_tunnel_start', remote.ssh);
  setRemoteBackend({ ...remote, url: opened.url });
}

// Run one backend command; `onEvent` receives a turn's items as they come.
export async function call(command, args = {}, onEvent = () => {}) {
  const remote = remoteBackend();
  if (remote || !isDesktop()) return webCall(command, args, onEvent, remote);
  const channel = new Channel();
  channel.onmessage = onEvent;
  return invoke('app_call', { command, args, onEvent: channel });
}
