<script>
  // The slash commands of the terminal chat, searchable (Ctrl+K or ⌘K).
  import { createEventDispatcher, onMount, tick } from 'svelte';
  import { filterCommands } from './chatLogic.js';
  import { t } from './i18n.js';

  export let commands = [];

  const dispatch = createEventDispatcher();
  let query = '';
  let selected = 0;
  let search;
  $: matches = filterCommands(commands, query);
  $: if (selected >= matches.length) selected = Math.max(0, matches.length - 1);

  onMount(async () => { await tick(); search?.focus(); });

  function choose(command) {
    if (command) dispatch('choose', command);
  }

  function keydown(event) {
    if (event.key === 'Escape') { event.preventDefault(); dispatch('close'); }
    else if (event.key === 'ArrowDown') { event.preventDefault(); selected = (selected + 1) % Math.max(1, matches.length); }
    else if (event.key === 'ArrowUp') { event.preventDefault(); selected = (selected - 1 + matches.length) % Math.max(1, matches.length); }
    else if (event.key === 'Enter') { event.preventDefault(); choose(matches[selected]); }
  }
</script>

<div class="backdrop" role="presentation" on:click|self={() => dispatch('close')}>
  <div class="palette" role="dialog" aria-modal="true" aria-labelledby="palette-title">
    <h2 id="palette-title">{$t('Commands')}</h2>
    <label class="visually-hidden" for="palette-search">{$t('Search commands')}</label>
    <input
      id="palette-search"
      bind:this={search}
      bind:value={query}
      on:keydown={keydown}
      placeholder={$t('Type to search commands')}
      role="combobox"
      aria-expanded="true"
      aria-controls="palette-list"
      aria-activedescendant={matches.length ? `palette-option-${selected}` : undefined}
      autocomplete="off"
    />
    <ul id="palette-list" role="listbox" aria-label={$t('Commands')}>
      {#each matches as command, index (command.usage)}
        <li
          id={`palette-option-${index}`}
          role="option"
          aria-selected={index === selected}
          class:selected={index === selected}
          on:click={() => choose(command)}
          on:keydown={() => {}}
          on:mousemove={() => (selected = index)}
        >
          <code>{command.usage}</code>
          <span>{command.description}</span>
        </li>
      {:else}
        <li class="none">{$t('No command matches.')}</li>
      {/each}
    </ul>
  </div>
</div>

<style>
  .backdrop { position: fixed; inset: 0; background: rgba(5, 5, 12, 0.6); display: flex; align-items: flex-start; justify-content: center; padding-top: 12vh; z-index: 50; }
  .palette { width: min(640px, 94vw); background: #15152a; border: 1px solid #3a3a5a; border-radius: 12px; padding: 0.75rem; box-shadow: 0 20px 60px rgba(0, 0, 0, 0.5); }
  h2 { margin: 0 0 0.5rem; font-size: 0.85rem; color: #b9b9c8; }
  input { width: 100%; min-height: 44px; padding: 0.5rem 0.75rem; border-radius: 8px; border: 1px solid #66667a; background: #0f0f1a; color: #eee; }
  ul { list-style: none; margin: 0.5rem 0 0; padding: 0; max-height: 50vh; overflow-y: auto; }
  li { display: flex; flex-direction: column; gap: 0.15rem; padding: 0.45rem 0.6rem; border-radius: 6px; cursor: pointer; }
  li.selected { background: #1e2a44; }
  li code { color: #9dccff; font-size: 0.8rem; }
  li span { color: #c7c7d2; font-size: 0.78rem; }
  li.none { color: #b9b9c8; cursor: default; }
</style>
