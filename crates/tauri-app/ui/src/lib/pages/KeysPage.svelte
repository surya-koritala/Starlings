<script>
  // Provider keys: which providers have one, where it comes from, and a
  // field to store, replace or remove one.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';

  let data = null;
  let error = '';
  let notice = '';
  let drafts = {};
  let busy = false;

  async function load() {
    try { data = await call('keys'); error = ''; } catch (failure) { error = String(failure); }
  }

  async function store(provider) {
    const key = (drafts[provider.id] ?? '').trim();
    if (!key) return;
    busy = true;
    try {
      const result = await call('key_set', { provider: provider.id, key });
      drafts = { ...drafts, [provider.id]: '' };
      notice = $t('The {name} key is kept in {where}.', { name: provider.name, where: result.stored });
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  async function remove(provider) {
    busy = true;
    try {
      await call('key_remove', { provider: provider.id });
      notice = $t('The stored {name} key is removed.', { name: provider.name });
      await load();
    } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  onMount(load);
</script>

<section class="pg" aria-labelledby="keys-heading">
  <header class="pg-head"><h1 id="keys-heading">{$t('Provider keys')}</h1></header>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if !data}
    {#if !error}<p>{$t('Loading…')}</p>{/if}
  {:else}
    <p class="pg-muted">{$t('Keys are stored in {store}. A key is never shown again after it is saved.', { store: data.store })}</p>
    <table class="pg-table">
      <thead><tr><th scope="col">{$t('Provider')}</th><th scope="col">{$t('Key')}</th><th scope="col">{$t('Store or replace')}</th></tr></thead>
      <tbody>
        {#each data.providers as provider (provider.id)}
          <tr>
            <th scope="row">{provider.name}{#if provider.current} <span class="pg-tag on">{$t('in use')}</span>{/if}<br /><span class="pg-muted">{provider.variables.join(', ')}</span></th>
            <td>{provider.has_key ? $t('from {source}', { source: provider.source }) : (provider.optional ? $t('none (optional)') : $t('none'))}</td>
            <td>
              <div class="pg-toolbar">
                <label class="visually-hidden" for={`key-${provider.id}`}>{$t('Key for {name}', { name: provider.name })}</label>
                <input id={`key-${provider.id}`} class="pg-input" type="password" autocomplete="off" bind:value={drafts[provider.id]} on:keydown={event => event.key === 'Enter' && store(provider)} />
                <button class="pg-btn" disabled={busy || !(drafts[provider.id] ?? '').trim()} on:click={() => store(provider)} aria-label={$t('Store the key for {name}', { name: provider.name })}>{$t('Store')}</button>
                {#if provider.stored}<button class="pg-btn danger" disabled={busy} on:click={() => remove(provider)} aria-label={$t('Remove the key for {name}', { name: provider.name })}>{$t('Remove')}</button>{/if}
              </div>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  {/if}
</section>
