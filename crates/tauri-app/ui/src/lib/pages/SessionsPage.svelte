<script>
  // Conversations: the list, full-text search, rename, pin, archive,
  // export, import and delete.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';
  import { currentThread, openInChat } from '../shared.js';
  import { download } from './util.js';

  let sessions = [];
  let hits = null;
  let query = '';
  let archived = false;
  let error = '';
  let notice = '';
  let renaming = null;
  let title = '';
  let confirming = null;
  let importer;

  async function load() {
    try { sessions = await call('sessions', { current: $currentThread, archived }); error = ''; } catch (failure) { error = String(failure); }
  }

  async function search() {
    if (!query.trim()) { hits = null; return; }
    try { hits = await call('session_search', { query }); error = ''; } catch (failure) { error = String(failure); }
  }

  async function act(command, args, done) {
    try {
      const result = await call(command, args);
      notice = done ?? '';
      error = '';
      await load();
      return result;
    } catch (failure) { error = String(failure); return null; }
  }

  async function rename(session) {
    await act('session_rename', { thread: session.thread, title }, $t('Renamed.'));
    renaming = null;
  }

  async function exportAs(session, format) {
    try {
      const file = await call('session_export', { thread: session.thread, format });
      download(file.filename, file.mime, file.content);
    } catch (failure) { error = String(failure); }
  }

  async function remove(session) {
    await act('session_delete', { thread: session.thread }, $t('Deleted.'));
    confirming = null;
  }

  async function importFile(event) {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = '';
    if (!file) return;
    const result = await act('session_import', { json: await file.text() }, $t('Imported.'));
    if (result) openInChat(result.thread);
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="sessions-page-heading">
  <header class="pg-head">
    <h1 id="sessions-page-heading">{$t('Conversations')}</h1>
    <div class="pg-toolbar">
      <button class="pg-btn primary" on:click={() => openInChat(null)}>{$t('New conversation')}</button>
      <button class="pg-btn" on:click={() => importer.click()}>{$t('Import…')}</button>
      <input class="visually-hidden" type="file" accept="application/json,.json" bind:this={importer} on:change={importFile} aria-label={$t('Import a conversation file')} tabindex="-1" />
    </div>
  </header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  <form class="pg-toolbar" role="search" on:submit|preventDefault={search}>
    <label class="visually-hidden" for="sessions-search">{$t('Search conversations')}</label>
    <input id="sessions-search" class="pg-input" type="search" placeholder={$t('Search every conversation')} bind:value={query} on:input={() => { if (!query.trim()) hits = null; }} />
    <button class="pg-btn">{$t('Search')}</button>
    <label class="pg-check"><input type="checkbox" bind:checked={archived} on:change={load} /> {$t('Archived')}</label>
  </form>

  {#if hits}
    <h2>{$t('{count} matching conversations', { count: hits.length })}</h2>
    <ul class="pg-list">
      {#each hits as hit (hit.thread)}
        <li>
          <div><strong>{hit.title}</strong><span class="pg-muted">{hit.when} · {hit.excerpt.replaceAll('**', '')}</span></div>
          <button class="pg-btn" on:click={() => openInChat(hit.thread)} aria-label={$t('Open {title}', { title: hit.title })}>{$t('Open')}</button>
        </li>
      {:else}
        <li class="pg-muted">{$t('Nothing matches.')}</li>
      {/each}
    </ul>
  {:else}
    <ul class="pg-list">
      {#each sessions as session (session.thread)}
        <li>
          {#if renaming === session.thread}
            <form class="pg-toolbar" on:submit|preventDefault={() => rename(session)}>
              <label class="visually-hidden" for="session-title">{$t('Title')}</label>
              <input id="session-title" class="pg-input" bind:value={title} />
              <button class="pg-btn primary">{$t('Save')}</button>
              <button type="button" class="pg-btn" on:click={() => { renaming = null; }}>{$t('Cancel')}</button>
            </form>
          {:else}
            <div>
              <strong>{#if session.pinned}<span aria-hidden="true">📌 </span>{/if}{session.title}</strong>
              <span class="pg-muted">{session.when}{session.pinned ? ` · ${$t('pinned')}` : ''}{session.thread === $currentThread ? ` · ${$t('open in the chat')}` : ''}</span>
            </div>
            <div class="pg-toolbar">
              <button class="pg-btn" on:click={() => openInChat(session.thread)} aria-label={$t('Open {title}', { title: session.title })}>{$t('Open')}</button>
              <button class="pg-btn" on:click={() => { renaming = session.thread; title = session.title; }} aria-label={$t('Rename {title}', { title: session.title })}>{$t('Rename')}</button>
              <button class="pg-btn" on:click={() => act('session_pin', { thread: session.thread, pinned: !session.pinned })} aria-label={session.pinned ? $t('Unpin {title}', { title: session.title }) : $t('Pin {title}', { title: session.title })}>{session.pinned ? $t('Unpin') : $t('Pin')}</button>
              <button class="pg-btn" on:click={() => act('session_archive', { thread: session.thread, archived: !session.archived })} aria-label={session.archived ? $t('Restore {title}', { title: session.title }) : $t('Archive {title}', { title: session.title })}>{session.archived ? $t('Restore') : $t('Archive')}</button>
              <button class="pg-btn" on:click={() => exportAs(session, 'markdown')} aria-label={$t('Export {title} as Markdown', { title: session.title })}>{$t('Markdown')}</button>
              <button class="pg-btn" on:click={() => exportAs(session, 'json')} aria-label={$t('Export {title} as JSON', { title: session.title })}>{$t('JSON')}</button>
              {#if confirming === session.thread}
                <button class="pg-btn danger" on:click={() => remove(session)} aria-label={$t('Really delete {title}', { title: session.title })}>{$t('Really delete')}</button>
                <button class="pg-btn" on:click={() => { confirming = null; }}>{$t('Keep')}</button>
              {:else}
                <button class="pg-btn danger" disabled={session.thread === $currentThread} on:click={() => { confirming = session.thread; }} aria-label={$t('Delete {title}', { title: session.title })}>{$t('Delete')}</button>
              {/if}
            </div>
          {/if}
        </li>
      {:else}
        <li class="pg-muted">{archived ? $t('No archived conversations.') : $t('No conversations yet.')}</li>
      {/each}
    </ul>
  {/if}
</section>
