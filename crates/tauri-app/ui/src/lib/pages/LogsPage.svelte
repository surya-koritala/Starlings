<script>
  // Log files of this profile, tailed and filtered.
  import { onDestroy, onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { bytes } from './util.js';

  let data = null;
  let error = '';
  let file = '';
  let filter = '';
  let level = '';
  let lines = 300;
  let follow = false;
  let timer = null;

  async function load() {
    try {
      data = await call('logs', { file: file || null, filter: filter || null, level: level || null, lines: Number(lines) });
      file = data.file ?? '';
      error = '';
    } catch (failure) { error = String(failure); }
  }

  function toggleFollow() {
    clearInterval(timer);
    timer = follow ? setInterval(load, 3000) : null;
  }

  onMount(load);
  onDestroy(() => clearInterval(timer));
</script>

<section class="pg" aria-labelledby="logs-heading">
  <header class="pg-head"><h1 id="logs-heading">{$t('Logs')}</h1></header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if !data}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <form class="pg-toolbar" on:submit|preventDefault={load}>
      <label class="visually-hidden" for="logs-file">{$t('Log file')}</label>
      <select id="logs-file" class="pg-input" bind:value={file} on:change={load}>
        {#each data.files as entry}<option value={entry.name}>{entry.name} ({bytes(entry.size)})</option>{/each}
      </select>
      <label class="visually-hidden" for="logs-level">{$t('Level')}</label>
      <select id="logs-level" class="pg-input" bind:value={level} on:change={load}>
        <option value="">{$t('All levels')}</option>
        <option value="info">{$t('Info and above')}</option>
        <option value="warn">{$t('Warnings and errors')}</option>
        <option value="error">{$t('Errors')}</option>
      </select>
      <label class="visually-hidden" for="logs-filter">{$t('Filter')}</label>
      <input id="logs-filter" class="pg-input" type="search" placeholder={$t('Contains…')} bind:value={filter} />
      <label class="visually-hidden" for="logs-lines">{$t('Lines')}</label>
      <select id="logs-lines" class="pg-input" bind:value={lines} on:change={load}>
        {#each [100, 300, 1000, 5000] as count}<option value={count}>{$t('{count} lines', { count })}</option>{/each}
      </select>
      <button class="pg-btn">{$t('Refresh')}</button>
      <label class="pg-check"><input type="checkbox" bind:checked={follow} on:change={toggleFollow} /> {$t('Follow')}</label>
    </form>
    {#if data.note}<p class="pg-muted">{$t(data.note)}</p>{/if}
    {#if data.file}
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <pre class="log" tabindex="0" aria-label={$t('Lines of {file}', { file: data.file })}>{data.lines.join('\n') || $t('No line matches.')}</pre>
    {/if}
  {/if}
</section>

<style>
  .log { flex: 1; min-height: 12rem; max-height: 70vh; overflow: auto; margin: 0; padding: 0.75rem; background: var(--bg-deep); border: 1px solid var(--border-soft); border-radius: 6px; font-size: 0.78rem; white-space: pre-wrap; overflow-wrap: anywhere; }
</style>
