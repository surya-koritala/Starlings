// State the chat and the pages share.

import { writable } from 'svelte/store';

// The conversation open in the chat.
export const currentThread = writable(null);
// A page asking the chat to open a conversation (`{ thread }`) or start one
// (`{ fresh: true }`); the shell switches to the chat.
export const openRequest = writable(null);

export function openInChat(thread) {
  openRequest.set(thread ? { thread } : { fresh: true });
}

// Whether a turn runs in the chat (the pet looks busy).
export const turnRunning = writable(false);
// The desktop pet chosen in Preferences (`chat.pet`): `{ name, resting, working }` or null.
export const pet = writable(null);
