<script>
  // The guides built into this version of Starlings: browse, search, and
  // follow links between them, offline.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import Markdown from '../Markdown.svelte';

  let guides = [];
  let guide = null;
  let query = '';
  let hits = null;
  let error = '';

  async function open(file) {
    try { guide = await call('doc', { file }); hits = null; error = ''; } catch (failure) { error = String(failure); }
  }

  async function search() {
    if (!query.trim()) { hits = null; return; }
    try { hits = await call('docs_search', { query }); error = ''; } catch (failure) { error = String(failure); }
  }

  onMount(async () => {
    try { guides = await call('docs'); if (guides.length) await open(guides[0].file); } catch (failure) { error = String(failure); }
  });
</script>

<section class="pg" aria-labelledby="docs-heading">
  <header class="pg-head">
    <h1 id="docs-heading">{$t('Docs')}</h1>
    <form class="pg-toolbar" role="search" on:submit|preventDefault={search}>
      <label class="visually-hidden" for="docs-query">{$t('Search the guides')}</label>
      <input id="docs-query" class="pg-input" type="search" placeholder={$t('Search the guides')} bind:value={query} />
      <button class="pg-btn">{$t('Search')}</button>
    </form>
  </header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  <div class="layout">
    <nav aria-label={$t('Guides')}>
      <ul>
        {#each guides as item (item.file)}
          <li><button class="link" aria-current={guide?.file === item.file ? 'page' : undefined} on:click={() => open(item.file)}>{$t(item.title)}</button></li>
        {/each}
      </ul>
    </nav>
    <article aria-label={guide ? $t(guide.title) : $t('Guide')}>
      {#if hits}
        <h2>{$t('{count} matches', { count: hits.length })}</h2>
        <ul class="pg-list">
          {#each hits as hit}
            <li><button class="link" on:click={() => open(hit.file)}>{$t(hit.title)}</button> <span class="pg-muted">{hit.text}</span></li>
          {:else}
            <li class="pg-muted">{$t('No guide mentions that.')}</li>
          {/each}
        </ul>
      {:else if guide}
        <Markdown text={guide.text} on:guide={event => open(event.detail)} />
      {:else if !error}
        <p>{$t('Loading…')}</p>
      {/if}
    </article>
  </div>
</section>

<style>
  .layout { display: flex; gap: 1.5rem; align-items: flex-start; }
  nav { flex: 0 0 13rem; position: sticky; top: 0; }
  nav ul { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 0.15rem; }
  .link { background: none; border: 0; color: inherit; cursor: pointer; text-align: start; padding: 0.3rem 0.4rem; border-radius: 6px; font: inherit; }
  .link[aria-current='page'] { background: var(--accent-bg); }
  article { flex: 1; min-width: 0; }
  @media (max-width: 700px) { .layout { flex-direction: column; } nav { position: static; flex-basis: auto; } }
</style>
