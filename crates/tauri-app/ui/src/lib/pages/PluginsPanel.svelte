<script>
  // Plugins (`starlings plugin`): the installed ones, turned on or off,
  // updated or removed, and the indexes searched for more. An install
  // shows what the plugin asks for; granting it is a second, explicit click.
  import { onMount } from 'svelte';
  import { call } from '../backend.js';
  import { t } from '../i18n.js';

  let installed = null;
  let found = null;
  let query = '';
  let error = '';
  let notice = '';
  let lines = [];
  let pending = null;
  let busy = false;

  const plugin = args => call('plugins', { args });

  async function load() {
    try { installed = (await plugin(['list'])).value; error = ''; } catch (failure) { error = String(failure); }
  }

  async function search() {
    busy = true;
    try { found = (await plugin(['search', ...query.trim().split(/\s+/).filter(Boolean)])).value; error = ''; } catch (failure) { error = String(failure); } finally { busy = false; }
  }

  async function act(args, done) {
    busy = true;
    lines = [];
    try {
      const result = await plugin(args);
      lines = result.lines ?? [];
      notice = done;
      error = '';
      pending = null;
      await load();
      if (found) await search();
    } catch (failure) {
      error = String(failure.message ?? failure);
      // Guarded mode: the plugin asks for more than it may take silently.
      if (args[0] === 'install' && /--yes/.test(error)) pending = args[1];
    } finally { busy = false; }
  }

  onMount(load);
</script>

<section aria-labelledby="plugins-heading">
  <h2 id="plugins-heading">{$t('Installed plugins')}</h2>
  {#if error}<p class="pg-error" role="alert">{error}</p>{/if}
  {#if notice}<p class="pg-notice" role="status">{notice}</p>{/if}
  {#if pending}
    <div class="pg-toolbar">
      <span>{$t('Grant {name} what it asks for and install it?', { name: pending })}</span>
      <button class="pg-btn primary" disabled={busy} on:click={() => act(['install', pending, '--yes'], $t('Installed {name}.', { name: pending }))}>{$t('Grant and install')}</button>
      <button class="pg-btn" on:click={() => (pending = null)}>{$t('Cancel')}</button>
    </div>
  {/if}
  {#if lines.length}<pre class="pg-pre">{lines.join('\n')}</pre>{/if}
  {#if installed}
    <ul class="pg-list">
      {#each installed.plugins as item (item.name)}
        <li>
          <strong>{item.name}</strong> <span class="pg-muted">{item.version} · {(item.kinds ?? []).join(', ')}</span>
          <span class="pg-tag" class:on={item.enabled}>{item.enabled ? $t('on') : $t('off')}</span>
          {#if item.intact === false}<span class="pg-tag off">{$t('changed on disk')}</span>{/if}
          <div class="pg-muted">{item.description}</div>
          <div class="pg-toolbar">
            <button class="pg-btn" disabled={busy} on:click={() => act([item.enabled ? 'disable' : 'enable', item.name], item.enabled ? $t('{name} is off from the next start.', { name: item.name }) : $t('{name} is on from the next start.', { name: item.name }))}>{item.enabled ? $t('Turn off') : $t('Turn on')} <span class="visually-hidden">{item.name}</span></button>
            <button class="pg-btn" disabled={busy} on:click={() => act(['update', item.name, '--yes'], $t('Updated {name}.', { name: item.name }))}>{$t('Update')} <span class="visually-hidden">{item.name}</span></button>
            <button class="pg-btn danger" disabled={busy} on:click={() => confirm($t('Remove {name}?', { name: item.name })) && act(['remove', item.name], $t('Removed {name}.', { name: item.name }))}>{$t('Remove')} <span class="visually-hidden">{item.name}</span></button>
          </div>
        </li>
      {:else}
        <li class="pg-muted">{$t('No plugins installed.')}</li>
      {/each}
    </ul>
  {:else if !error}
    <p>{$t('Loading…')}</p>
  {/if}
  <h2 id="plugin-search-heading">{$t('Find plugins')}</h2>
  <form class="pg-toolbar" aria-labelledby="plugin-search-heading" on:submit|preventDefault={search}>
    <label class="visually-hidden" for="plugin-query">{$t('Search the plugin indexes')}</label>
    <input id="plugin-query" class="pg-input" type="search" placeholder={$t('Search the plugin indexes')} bind:value={query} />
    <button class="pg-btn" disabled={busy}>{$t('Search')}</button>
  </form>
  {#if found}
    {#each found.problems ?? [] as problem}<p class="pg-muted">{problem}</p>{/each}
    <ul class="pg-list">
      {#each found.plugins as item (item.name + item.index)}
        <li>
          <strong>{item.name}</strong> <span class="pg-muted">{item.version} · {(item.kinds ?? []).join(', ')} · {item.index}</span>
          <div class="pg-muted">{item.description}</div>
          {#if item.installed}<span class="pg-tag on">{$t('installed')}</span>{:else}
            <button class="pg-btn" disabled={busy} on:click={() => act(['install', item.name, '--index', item.index], $t('Installed {name}.', { name: item.name }))}>{$t('Install')} <span class="visually-hidden">{item.name}</span></button>
          {/if}
        </li>
      {:else}
        <li class="pg-muted">{$t('No plugins found.')}</li>
      {/each}
    </ul>
  {/if}
</section>
