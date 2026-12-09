// State the chat window shares with its terminal and preview panes: the
// terminals (the agent's commands, and any pane that opens one) and the
// page in the preview pane.
import { writable } from 'svelte/store';

export const terminals = writable([]);
// {kind: 'url' | 'html', target, content?, label} or null.
export const preview = writable(null);

let frame = null;
// The preview pane registers the frame showing the page.
export const setPreviewFrame = element => { frame = element; };
export const previewFrame = () => frame;

// A tip bubble {text, title, selector, side} or null.
export const tip = writable(null);
// The tour {steps, at}; `at` null when no step is shown.
export const tourState = writable({ steps: [], at: null });
