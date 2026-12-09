<script>
  // Tips, the tour and the theme the agent sets (`show_tip`, `gui_tour`,
  // `set_theme`). The theme is kept for this browser or app window.
  import { onMount } from 'svelte';
  import { ACCENT_COLOURS, DEFAULT_THEME, resolveSelector, shownMode } from './uiActions.js';
  import { tip, tourState } from './workbench.js';

  export let theme = DEFAULT_THEME;

  let box = null;
  let prefersLight = false;
  let timer;

  $: step = $tourState.at == null ? null : $tourState.steps[$tourState.at];
  $: bubble = step ?? $tip;
  $: place(bubble);
  $: apply(theme, prefersLight);

  function apply(current, light) {
    if (typeof document === 'undefined') return;
    const root = document.documentElement;
    root.dataset.theme = shownMode(current, light);
    root.dataset.density = current.density;
    root.style.setProperty('--accent', ACCENT_COLOURS[current.accent] ?? ACCENT_COLOURS.default);
  }

  function place(shown) {
    clearTimeout(timer);
    if (!shown) { box = null; return; }
    const selector = resolveSelector(shown.selector);
    let target = null;
    try { target = selector ? document.querySelector(selector) : null; } catch {}
    const rect = target?.getBoundingClientRect();
    const side = shown.side ?? 'bottom';
    if (!rect) box = { left: '50%', top: '40%', transform: 'translate(-50%, -50%)' };
    else if (side === 'top') box = { left: `${rect.left}px`, top: `${rect.top - 8}px`, transform: 'translateY(-100%)' };
    else if (side === 'left') box = { left: `${rect.left - 8}px`, top: `${rect.top}px`, transform: 'translateX(-100%)' };
    else if (side === 'right') box = { left: `${rect.right + 8}px`, top: `${rect.top}px`, transform: 'none' };
    else box = { left: `${rect.left}px`, top: `${rect.bottom + 8}px`, transform: 'none' };
    target?.scrollIntoView?.({ block: 'nearest' });
    if (!step) timer = setTimeout(() => tip.set(null), 10_000);
  }

  function move(by) {
    tourState.update(state => {
      const at = (state.at ?? 0) + by;
      return { ...state, at: at >= 0 && at < state.steps.length ? at : null };
    });
  }

  onMount(() => {
    const query = window.matchMedia?.('(prefers-color-scheme: light)');
    prefersLight = Boolean(query?.matches);
    const changed = event => { prefersLight = event.matches; };
    query?.addEventListener?.('change', changed);
    return () => { query?.removeEventListener?.('change', changed); clearTimeout(timer); };
  });
</script>

{#if bubble && box}
  <div class="bubble" role="dialog" aria-live="polite" aria-label={bubble.title || 'Tip'} style:left={box.left} style:top={box.top} style:transform={box.transform}>
    {#if bubble.title}<strong>{bubble.title}</strong>{/if}
    <p>{bubble.text}</p>
    <div class="actions">
      {#if step}
        <span class="muted">{$tourState.at + 1} / {$tourState.steps.length}</span>
        <button on:click={() => move(-1)} disabled={$tourState.at === 0}>Back</button>
        <button on:click={() => move(1)}>{$tourState.at + 1 === $tourState.steps.length ? 'Done' : 'Next'}</button>
        <button on:click={() => tourState.set({ steps: [], at: null })}>Close</button>
      {:else}
        <button on:click={() => tip.set(null)}>Got it</button>
      {/if}
    </div>
  </div>
{/if}

<style>
  :global(html[data-theme='light'] body) { filter: invert(1) hue-rotate(180deg); background: #f0f0e5; }
  :global(html[data-theme='light'] img), :global(html[data-theme='light'] iframe), :global(html[data-theme='light'] video) { filter: invert(1) hue-rotate(180deg); }
  :global(html[data-density='compact'] body) { font-size: 13px; }
  :global(html[data-density='compact'] .messages) { gap: 0.4rem; }
  :global(:root) { --accent: #4a90d9; }
  :global(::selection) { background: var(--accent) !important; }
  :global(button.primary), :global(button.send) { background: var(--accent) !important; }
  .bubble { position: fixed; z-index: 900; max-width: 22rem; padding: 0.75rem 0.9rem; border-radius: 10px; background: #1f2440; border: 2px solid var(--accent); color: #f1f1f8; box-shadow: 0 8px 30px rgba(0, 0, 0, 0.45); }
  .bubble p { margin: 0.35rem 0 0.6rem; }
  .actions { display: flex; gap: 0.4rem; align-items: center; justify-content: flex-end; }
  .actions button { min-height: 36px; min-width: 44px; border-radius: 6px; border: 1px solid #3a3a5c; background: #262640; color: inherit; cursor: pointer; }
  .actions button:disabled { opacity: 0.5; }
  .muted { color: #a7a7b8; margin-right: auto; }
</style>
