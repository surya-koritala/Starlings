import './app.css';
import { mount } from 'svelte';
import App from './App.svelte';
import Hud from './lib/desktop/Hud.svelte';
import QuickEntry from './lib/desktop/QuickEntry.svelte';
import { shellWindow } from './lib/desktop/shell.js';
import { initLocale } from './lib/i18n.js';
import './lib/theme.js';

// The desktop's quick-entry and status windows load this page with their
// name in the address; everything else is the app.
const windows = { 'quick-entry': QuickEntry, hud: Hud };
const shell = shellWindow();
if (shell) initLocale();
const app = mount(windows[shell] ?? App, { target: document.getElementById('app') });

export default app;
