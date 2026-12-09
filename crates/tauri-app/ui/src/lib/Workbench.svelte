<script>
  // The terminal and preview panes beside the chat. Terminals mirror the
  // commands the agent runs; the preview shows a page served on this
  // computer or a file the agent opened, in a sandboxed frame.
  import { tick } from 'svelte';
  import { closeTerminal } from './uiActions.js';
  import { withAgent } from './previewAgent.js';
  import { preview, setPreviewFrame, terminals } from './workbench.js';

  export let tab = 'terminal';

  let selected = null;
  let frame;
  let log;

  $: shown = $terminals.find(terminal => terminal.id === selected) ?? $terminals.at(-1);
  $: setPreviewFrame(frame);
  $: if (shown && log) tick().then(() => { log.scrollTop = log.scrollHeight; });
</script>

{#if tab === 'terminal'}
  {#if !$terminals.length}
    <p class="muted">No terminals yet. Commands the agent runs in this window appear here.</p>
  {:else}
    <div class="row" role="group" aria-label="Terminals">
      {#each $terminals as terminal (terminal.id)}
        <span class="chip" class:current={terminal === shown}>
          <button on:click={() => (selected = terminal.id)} aria-pressed={terminal === shown}>{terminal.title}{terminal.running ? ' …' : ''}</button>
          <button aria-label={`Close terminal ${terminal.title}`} on:click={() => terminals.set(closeTerminal($terminals, terminal.id))}><span aria-hidden="true">×</span></button>
        </span>
      {/each}
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <pre class="log" bind:this={log} tabindex="0" aria-label={`Terminal ${shown?.title ?? ''}`}>{shown?.lines.join('\n')}</pre>
  {/if}
{:else if !$preview}
  <p class="muted">Nothing to preview. The agent can open a page served on this computer or an HTML file here.</p>
{:else}
  <div class="row spread">
    <strong>{$preview.label || $preview.target}</strong>
    <button on:click={() => preview.set(null)}>Close</button>
  </div>
  {#key $preview}
    {#if $preview.kind === 'url'}
      <iframe bind:this={frame} title={`Preview of ${$preview.target}`} src={$preview.target} sandbox="allow-scripts allow-forms allow-same-origin"></iframe>
    {:else}
      <iframe bind:this={frame} title={`Preview of ${$preview.target}`} srcdoc={withAgent($preview.content)} sandbox="allow-scripts allow-forms"></iframe>
    {/if}
  {/key}
{/if}

<style>
  .muted { color: #a7a7b8; }
  .row { display: flex; flex-wrap: wrap; gap: 0.35rem; align-items: center; margin-bottom: 0.5rem; }
  .spread { justify-content: space-between; }
  .chip { display: inline-flex; border: 1px solid #3a3a5c; border-radius: 6px; overflow: hidden; }
  .chip.current { border-color: #4a90d9; }
  .chip button, .row > button { min-height: 32px; min-width: 32px; border: 0; background: #262640; color: inherit; cursor: pointer; padding: 0.2rem 0.5rem; max-width: 14rem; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .log { margin: 0; max-height: 60vh; overflow: auto; padding: 0.6rem; border-radius: 6px; background: #0b0b14; color: #e8e8f0; font: 0.8rem ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; white-space: pre-wrap; overflow-wrap: anywhere; }
  iframe { width: 100%; height: 60vh; border: 1px solid #3a3a5c; border-radius: 6px; background: white; }
</style>
