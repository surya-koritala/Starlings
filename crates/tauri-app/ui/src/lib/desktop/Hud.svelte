<script>
  // The always-on-top status window: whether a turn runs, and a click back
  // to the main window.
  import { onMount } from 'svelte';
  import { t } from '../i18n.js';
  import { onShellEvent, showMain } from './shell.js';

  let status = { running: false };

  onMount(() => {
    onShellEvent(event => { if (event.kind === 'status') status = event.status; })
      .then(start => { status = start.status ?? status; })
      .catch(() => {});
  });
</script>

<button class="hud" class:running={status.running} on:click={() => showMain(status.thread ?? null)} aria-label={$t('desktop.hud.open')}>
  <span class="dot" aria-hidden="true"></span>
  <span class="text" role="status" aria-live="polite">
    {status.running ? (status.label || $t('desktop.hud.working')) : $t('desktop.hud.idle')}
  </span>
</button>

<style>
  .hud { width: 100vw; height: 100vh; display: flex; align-items: center; gap: 0.7rem; padding: 0 1rem; border: 1px solid var(--border, #3a3a5c); background: var(--surface, #12121f); color: var(--text, #e8e8f0); cursor: pointer; text-align: left; }
  .dot { width: 12px; height: 12px; border-radius: 50%; background: #66667a; flex-shrink: 0; }
  .running .dot { background: #4ade80; animation: pulse 1.2s ease-in-out infinite; }
  .text { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  @keyframes pulse { 50% { opacity: 0.35; } }
  @media (prefers-reduced-motion: reduce) { .running .dot { animation: none; } }
</style>
