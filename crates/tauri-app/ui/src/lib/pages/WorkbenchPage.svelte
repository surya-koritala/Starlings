<script>
  // A terminal (desktop) and a preview pane side by side, for running a
  // project and looking at what it serves while the chat works on it.
  import { isDesktop } from '../backend.js';
  import { t } from '../i18n.js';
  import PreviewPane from '../desktop/PreviewPane.svelte';
  import TerminalPane from '../desktop/TerminalPane.svelte';
</script>

<section class="pg" aria-labelledby="workbench-heading">
  <header class="pg-head"><h1 id="workbench-heading">{$t('Terminal and preview')}</h1></header>
  <div class="panes">
    {#if isDesktop()}<div class="pane"><TerminalPane /></div>{/if}
    <div class="pane"><PreviewPane /></div>
  </div>
</section>

<style>
  .panes { display: flex; gap: 0.75rem; flex: 1; min-height: 24rem; flex-wrap: wrap; }
  .pane { flex: 1 1 22rem; display: flex; flex-direction: column; min-height: 20rem; border: 1px solid var(--border-soft); border-radius: 8px; overflow: hidden; }
</style>
